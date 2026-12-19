//! Token savings ledger.
//!
//! Every event compares a documented counterfactual baseline (what the agent
//! would naively have loaded) with what Cortex actually returned. Numbers use
//! the local `chars/4` estimator unless explicitly labelled
//! `measured_counterfactual` (deterministic schema/byte counts) or `observed`
//! (provider usage, not collected in v0.1). The UI/report always keeps that
//! label visible so estimates are never presented as invoice savings.

use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::store::Store;
use crate::util::{estimate_tokens, now_ms, truncate_chars};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavingsEvent {
    pub id: i64,
    pub project_id: Option<String>,
    pub category: String,
    pub label: String,
    pub counterfactual: String,
    pub baseline_tokens: i64,
    pub used_tokens: i64,
    pub saved_tokens: i64,
    pub overhead_tokens: i64,
    pub net_saved_tokens: i64,
    pub value_delivered: bool,
    pub detail: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavingsCategory {
    pub category: String,
    pub label: String,
    pub events: i64,
    pub baseline_tokens: i64,
    pub used_tokens: i64,
    pub overhead_tokens: i64,
    pub saved_tokens: i64,
    pub net_saved_tokens: i64,
}

/// Static, current-state savings that are not per-request ledger events
/// (e.g. adopted skills hidden in the vault, disabled tool schemas).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputedSavings {
    pub item: String,
    pub label: String,
    pub baseline_tokens: i64,
    pub active_tokens: i64,
    pub saved_tokens: i64,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavingsSummary {
    pub project_id: String,
    pub enabled: bool,
    pub events: i64,
    pub baseline_tokens: i64,
    pub used_tokens: i64,
    pub overhead_tokens: i64,
    pub saved_tokens: i64,
    pub net_saved_tokens: i64,
    pub by_category: Vec<SavingsCategory>,
    pub recent: Vec<SavingsEvent>,
    pub computed: Vec<ComputedSavings>,
    pub token_estimator: String,
    pub disclaimer: String,
}

fn counterfactual_for(category: &str) -> &'static str {
    match category {
        "context_pack" => "naive_all_memory_plus_used_files",
        "code_search" => "full_matched_files",
        "code_read" => "full_file",
        "skill_route" => "full_skill_bodies",
        "remember_batch" => "per_item_calls",
        "tool_hide" => "all_tools_catalog",
        "context_roll" => "uncompacted_tail_tokens",
        _ => "naive_baseline",
    }
}

impl Store {
    /// Record a savings event if `savings.enabled` is on. Ledger failures must
    /// never break the caller's work.
    pub fn record_savings(
        &self,
        project_id: Option<&str>,
        category: &str,
        baseline_tokens: usize,
        used_tokens: usize,
        detail: &str,
    ) -> Result<()> {
        self.record_savings_ex(
            project_id,
            category,
            baseline_tokens,
            used_tokens,
            0,
            "estimated",
            detail,
        )
    }

    /// Record an event with explicit overhead and evidence label.
    #[allow(clippy::too_many_arguments)]
    pub fn record_savings_ex(
        &self,
        project_id: Option<&str>,
        category: &str,
        baseline_tokens: usize,
        used_tokens: usize,
        overhead_tokens: usize,
        label: &str,
        detail: &str,
    ) -> Result<()> {
        if !self.setting_bool("savings.enabled") {
            return Ok(());
        }
        let category = truncate_chars(category.trim(), 40);
        if category.is_empty() {
            return Ok(());
        }
        let label = match label {
            "observed" | "measured_counterfactual" | "estimated" => label,
            _ => "estimated",
        };
        let baseline = baseline_tokens as i64;
        let used = used_tokens as i64;
        let overhead = overhead_tokens as i64;
        // Signed accounting so baseline - used == saved and saved - overhead == net;
        // negative-value events stay visible instead of being clamped to zero.
        let gross = baseline - used;
        let saved = gross;
        let net = gross - overhead;
        let delivered = if net > 0 { 1 } else { 0 };
        let detail = truncate_chars(&crate::redact::redact_secrets(detail).0, 240);
        let _ = self.conn.execute(
            "INSERT INTO savings_events(project_id, category, label, counterfactual, baseline_tokens, used_tokens, saved_tokens, overhead_tokens, net_saved_tokens, value_delivered, detail, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                project_id,
                category,
                label,
                counterfactual_for(&category),
                baseline,
                used,
                saved,
                overhead,
                net,
                delivered,
                detail,
                now_ms()
            ],
        );
        Ok(())
    }

    /// Estimate tokens of a rendered text block with the shared estimator.
    pub fn tokens_of(text: &str) -> usize {
        estimate_tokens(text)
    }

    pub fn savings_summary(&self, project_id: &str, recent_limit: usize) -> Result<SavingsSummary> {
        self.require_project(project_id)?;
        let enabled = self.setting_bool("savings.enabled");
        let (events, baseline, used, saved, net, overhead): (i64, i64, i64, i64, i64, i64) =
            self.conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(baseline_tokens),0), COALESCE(SUM(used_tokens),0),
                        COALESCE(SUM(baseline_tokens - used_tokens),0),
                        COALESCE(SUM(baseline_tokens - used_tokens - overhead_tokens),0),
                        COALESCE(SUM(overhead_tokens),0)
                 FROM savings_events WHERE project_id = ?1",
                params![project_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )?;
        let mut stmt = self.conn.prepare(
            "SELECT category, label, COUNT(*), COALESCE(SUM(baseline_tokens),0), COALESCE(SUM(used_tokens),0),
                    COALESCE(SUM(overhead_tokens),0),
                    COALESCE(SUM(baseline_tokens - used_tokens),0),
                    COALESCE(SUM(baseline_tokens - used_tokens - overhead_tokens),0)
             FROM savings_events WHERE project_id = ?1
             GROUP BY category, label ORDER BY SUM(baseline_tokens - used_tokens - overhead_tokens) DESC, category",
        )?;
        let rows = stmt.query_map(params![project_id], |r| {
            Ok(SavingsCategory {
                category: r.get(0)?,
                label: r.get(1)?,
                events: r.get(2)?,
                baseline_tokens: r.get(3)?,
                used_tokens: r.get(4)?,
                overhead_tokens: r.get(5)?,
                saved_tokens: r.get(6)?,
                net_saved_tokens: r.get(7)?,
            })
        })?;
        let mut by_category = Vec::new();
        for r in rows {
            by_category.push(r?);
        }

        let mut stmt = self.conn.prepare(
            "SELECT id, project_id, category, label, counterfactual, baseline_tokens, used_tokens,
                    baseline_tokens - used_tokens,
                    overhead_tokens,
                    baseline_tokens - used_tokens - overhead_tokens,
                    (baseline_tokens - used_tokens - overhead_tokens) > 0,
                    detail, created_at
             FROM savings_events WHERE project_id = ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![project_id, recent_limit.clamp(1, 50) as i64], |r| {
            Ok(SavingsEvent {
                id: r.get(0)?,
                project_id: r.get(1)?,
                category: r.get(2)?,
                label: r.get(3)?,
                counterfactual: r.get(4)?,
                baseline_tokens: r.get(5)?,
                used_tokens: r.get(6)?,
                saved_tokens: r.get(7)?,
                overhead_tokens: r.get(8)?,
                net_saved_tokens: r.get(9)?,
                value_delivered: r.get::<_, i64>(10)? != 0,
                detail: r.get(11)?,
                created_at: r.get(12)?,
            })
        })?;
        let mut recent = Vec::new();
        for r in rows {
            recent.push(r?);
        }

        let mut computed = Vec::new();
        // Adopted skills are no longer advertised by the host prefix.
        if let Ok(rows) = self.list_skills(true) {
            let managed: Vec<_> = rows.into_iter().filter(|s| s.managed).collect();
            if !managed.is_empty() {
                let hidden: usize = managed
                    .iter()
                    .map(|s| estimate_tokens(&format!("{}: {}", s.name, s.description)))
                    .sum();
                computed.push(ComputedSavings {
                    item: "skills_hidden_in_vault".into(),
                    label: "estimated".into(),
                    baseline_tokens: hidden as i64,
                    active_tokens: 0,
                    saved_tokens: hidden as i64,
                    detail: format!(
                        "{} adopted skill(s) hidden from the host prefix; loaded on demand via skill tool",
                        managed.len()
                    ),
                });
            }
        }
        // Dynamic tool catalog: deterministic byte/token count of the real payload.
        let all_tokens = crate::mcp::all_tool_list_tokens();
        let active_tokens = crate::mcp::tool_list_tokens_for(self);
        let active_count = crate::mcp::tool_definitions_for(self).len();
        let all_count = crate::mcp::all_tool_count();
        if active_tokens < all_tokens {
            computed.push(ComputedSavings {
                item: "tools_hidden_by_settings".into(),
                label: "measured_counterfactual".into(),
                baseline_tokens: all_tokens as i64,
                active_tokens: active_tokens as i64,
                saved_tokens: (all_tokens - active_tokens) as i64,
                detail: format!("{active_count}/{all_count} tools advertised (chars/4 estimate)"),
            });
        }

        Ok(SavingsSummary {
            project_id: project_id.to_string(),
            enabled,
            events,
            baseline_tokens: baseline,
            used_tokens: used,
            overhead_tokens: overhead,
            saved_tokens: saved,
            net_saved_tokens: net,
            by_category,
            recent,
            computed,
            token_estimator: "chars/4 (estimate; not a model tokenizer)".into(),
            disclaimer: "Estimated from local text sizes (signed: saved = baseline - used; net = saved - overhead); cache effects and real provider billing are not included. context_roll values are potential savings that require a host to prune/reuse the stable prefix.".into(),
        })
    }

    /// Clear the project's savings history (does not touch memories).
    pub fn reset_savings(&self, project_id: &str) -> Result<usize> {
        self.require_project(project_id)?;
        let n = self.conn.execute(
            "DELETE FROM savings_events WHERE project_id = ?1",
            params![project_id],
        )?;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::CorePaths;

    #[test]
    fn records_and_summarises_savings() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let p = store.ensure_project_at(&ws).unwrap();
        store
            .record_savings(Some(&p.id), "context_pack", 1000, 250, "test")
            .unwrap();
        store
            .record_savings(Some(&p.id), "code_search", 600, 100, "blocks")
            .unwrap();
        store
            .record_savings(Some(&p.id), "context_pack", 400, 500, "no gain")
            .unwrap();
        store
            .record_savings_ex(
                Some(&p.id),
                "context_pack",
                1000,
                250,
                100,
                "estimated",
                "overhead",
            )
            .unwrap();
        let s = store.savings_summary(&p.id, 10).unwrap();
        assert_eq!(s.events, 4);
        // Signed accounting reconciles: baseline 3000 - used 1100 = 1900 saved
        // (negative event -100 included), minus overhead 100 = 1800 net.
        assert_eq!(s.baseline_tokens, 3000);
        assert_eq!(s.used_tokens, 1100);
        assert_eq!(s.saved_tokens, 1900);
        assert_eq!(s.overhead_tokens, 100);
        assert_eq!(s.net_saved_tokens, 1800);
        let cp = s
            .by_category
            .iter()
            .find(|c| c.category == "context_pack")
            .unwrap();
        assert_eq!(cp.baseline_tokens - cp.used_tokens, cp.saved_tokens);
        assert_eq!(cp.saved_tokens - cp.overhead_tokens, cp.net_saved_tokens);
        assert!(
            s.by_category
                .iter()
                .any(|c| c.category == "context_pack" && c.events == 3)
        );
        assert!(s.recent[0].value_delivered);
        store.set_setting_str("savings.enabled", "false").unwrap();
        store
            .record_savings(Some(&p.id), "context_pack", 100, 10, "off")
            .unwrap();
        assert_eq!(store.savings_summary(&p.id, 10).unwrap().events, 4);
    }

    #[test]
    fn computed_tool_savings_appear_when_tools_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let p = store.ensure_project_at(&ws).unwrap();
        store.set_setting_str("code.enabled", "false").unwrap();
        store.set_setting_str("skills.enabled", "false").unwrap();
        store
            .set_setting_str("extensions.enabled", "false")
            .unwrap();
        let s = store.savings_summary(&p.id, 5).unwrap();
        let item = s
            .computed
            .iter()
            .find(|c| c.item == "tools_hidden_by_settings")
            .expect("computed tool savings");
        assert!(item.saved_tokens > 0);
        assert_eq!(item.label, "measured_counterfactual");
    }
}
