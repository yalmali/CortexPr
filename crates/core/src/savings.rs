//! Token savings ledger.
//!
//! Three buckets are kept strictly separate and never summed:
//! - `measured-in-process`: tokens Cortex returned vs the full content of the
//!   selected items (same `chars/4-tr-script@v3` estimator on both sides:
//!   chars/4 English/ASCII, chars/3 detected Turkish, script-aware weights for
//!   CJK/Indic/Arabic/Cyrillic). For context packs this is truncation only:
//!   withheld candidates are not counted;
//! - `potential`: host-dependent avoided loads (rolling context, hidden tools,
//!   unused skill cards) — not realised savings until the host proves it;
//! - `observed-billed`: only from a host hook or a user-supplied export;
//!   absent means unknown, never zero.
//!
//! Signed accounting is preserved (`saved = baseline - used`,
//! `net = saved - overhead`): negatives stay visible instead of being clamped.

use std::collections::BTreeMap;

use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::store::Store;
use crate::util::{estimate_tokens, now_ms, truncate_chars};

pub const ESTIMATOR_ID: &str = "chars/4-tr-script@v3";
pub const LABEL_MEASURED: &str = "measured-in-process";
pub const LABEL_POTENTIAL: &str = "potential";
pub const LABEL_OBSERVED: &str = "observed-billed";

/// Normalize persisted/legacy labels into the three honest buckets.
pub fn normalize_savings_label(label: &str) -> &'static str {
    match label.to_ascii_lowercase().replace('_', "-").as_str() {
        "measured-in-process" | "measured" => LABEL_MEASURED,
        "observed-billed" | "observed" => LABEL_OBSERVED,
        _ => LABEL_POTENTIAL,
    }
}

/// Bucket of one ledger row. What an agent would have read without the code
/// index is a guess, so its rows are never measured, whatever their label.
pub(crate) fn savings_bucket(category: &str, label: &str) -> &'static str {
    match category {
        "code_search" | "code_read" => LABEL_POTENTIAL,
        _ => normalize_savings_label(label),
    }
}

/// Most a host returns for one file read; a larger file is read in parts.
pub(crate) const MAX_FILE_READ_TOKENS: usize = 25_000;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SavingsBucket {
    pub label: String,
    pub events: i64,
    pub baseline_tokens: i64,
    pub used_tokens: i64,
    pub overhead_tokens: i64,
    pub saved_tokens: i64,
    pub net_saved_tokens: i64,
}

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
    /// Top-level totals are the measured-in-process bucket only; potential and
    /// observed-billed buckets are reported separately and never summed in.
    pub events: i64,
    pub baseline_tokens: i64,
    pub used_tokens: i64,
    pub overhead_tokens: i64,
    pub saved_tokens: i64,
    pub net_saved_tokens: i64,
    pub measured: SavingsBucket,
    pub potential: SavingsBucket,
    pub observed_billed: SavingsBucket,
    pub by_category: Vec<SavingsCategory>,
    pub recent: Vec<SavingsEvent>,
    pub computed: Vec<ComputedSavings>,
    pub estimator_id: String,
    pub token_estimator: String,
    pub disclaimer: String,
}

fn empty_bucket(label: &str) -> SavingsBucket {
    SavingsBucket {
        label: label.to_string(),
        ..Default::default()
    }
}

fn counterfactual_for(category: &str) -> &'static str {
    match category {
        "context_pack" => "selected_items_full_content",
        "code_search" => "matched_definitions",
        "code_read" => "full_file",
        "skill_route" => "full_skill_bodies",
        "remember_batch" => "per_item_calls",
        "tool_hide" => "all_tools_catalog",
        "context_roll" => "uncompacted_tail_tokens",
        _ => "naive_baseline",
    }
}

impl Store {
    /// Record an enabled event. Surface invalid counts and failed inserts so
    /// the caller can decide whether this is a best-effort operation.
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
            LABEL_MEASURED,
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
        let label = savings_bucket(&category, label);
        let count = |n| {
            i64::try_from(n).map_err(|_| {
                crate::error::CortexError::validation("token count exceeds storage range")
            })
        };
        let baseline = count(baseline_tokens)?;
        let used = count(used_tokens)?;
        let overhead = count(overhead_tokens)?;
        let saved = baseline - used;
        let net = saved.checked_sub(overhead).ok_or_else(|| {
            crate::error::CortexError::validation("net savings exceed storage range")
        })?;
        // Potential events have no host evidence yet: never mark as delivered.
        let delivered = if label != LABEL_POTENTIAL && net > 0 {
            1
        } else {
            0
        };
        let (clean_detail, _) = crate::redact::redact_secrets(detail);
        let detail = truncate_chars(&format!("[est:{ESTIMATOR_ID}] {clean_detail}"), 240);
        self.conn.execute(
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
        )?;
        Ok(())
    }

    /// Estimate tokens of a rendered text block with the shared estimator.
    pub fn tokens_of(text: &str) -> usize {
        estimate_tokens(text)
    }

    pub fn savings_summary(&self, project_id: &str, recent_limit: usize) -> Result<SavingsSummary> {
        self.require_project(project_id)?;
        let enabled = self.setting_bool("savings.enabled");
        let mut stmt = self.conn.prepare(
            "SELECT category, label, COUNT(*), COALESCE(SUM(baseline_tokens),0), COALESCE(SUM(used_tokens),0),
                    COALESCE(SUM(overhead_tokens),0),
                    COALESCE(SUM(baseline_tokens - used_tokens),0),
                    COALESCE(SUM(baseline_tokens - used_tokens - overhead_tokens),0)
             FROM savings_events WHERE project_id = ?1
             GROUP BY category, label",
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
        // Fold legacy labels into the three buckets in Rust (also protects
        // against rows written by an older process).
        let mut merged: BTreeMap<(String, &'static str), SavingsCategory> = BTreeMap::new();
        for r in rows {
            let row = r?;
            let label = savings_bucket(&row.category, &row.label);
            let entry = merged
                .entry((row.category.clone(), label))
                .or_insert_with(|| SavingsCategory {
                    category: row.category.clone(),
                    label: label.to_string(),
                    events: 0,
                    baseline_tokens: 0,
                    used_tokens: 0,
                    overhead_tokens: 0,
                    saved_tokens: 0,
                    net_saved_tokens: 0,
                });
            entry.events += row.events;
            entry.baseline_tokens += row.baseline_tokens;
            entry.used_tokens += row.used_tokens;
            entry.overhead_tokens += row.overhead_tokens;
            entry.saved_tokens += row.saved_tokens;
            entry.net_saved_tokens += row.net_saved_tokens;
        }
        let mut by_category: Vec<SavingsCategory> = merged.into_values().collect();
        by_category.sort_by(|a, b| {
            b.net_saved_tokens
                .cmp(&a.net_saved_tokens)
                .then_with(|| a.category.cmp(&b.category))
                .then_with(|| a.label.cmp(&b.label))
        });
        let mut measured = empty_bucket(LABEL_MEASURED);
        let mut potential = empty_bucket(LABEL_POTENTIAL);
        let mut observed_billed = empty_bucket(LABEL_OBSERVED);
        for c in &by_category {
            let bucket = match normalize_savings_label(&c.label) {
                LABEL_MEASURED => &mut measured,
                LABEL_OBSERVED => &mut observed_billed,
                _ => &mut potential,
            };
            bucket.events += c.events;
            bucket.baseline_tokens += c.baseline_tokens;
            bucket.used_tokens += c.used_tokens;
            bucket.overhead_tokens += c.overhead_tokens;
            bucket.saved_tokens += c.saved_tokens;
            bucket.net_saved_tokens += c.net_saved_tokens;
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
            let label: String = r.get(3)?;
            let positive: bool = r.get::<_, i64>(10)? != 0;
            Ok(SavingsEvent {
                id: r.get(0)?,
                project_id: r.get(1)?,
                category: r.get(2)?,
                value_delivered: positive && normalize_savings_label(&label) != LABEL_POTENTIAL,
                label,
                counterfactual: r.get(4)?,
                baseline_tokens: r.get(5)?,
                used_tokens: r.get(6)?,
                saved_tokens: r.get(7)?,
                overhead_tokens: r.get(8)?,
                net_saved_tokens: r.get(9)?,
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
                    label: LABEL_POTENTIAL.into(),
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
                label: LABEL_POTENTIAL.into(),
                baseline_tokens: all_tokens as i64,
                active_tokens: active_tokens as i64,
                saved_tokens: (all_tokens - active_tokens) as i64,
                detail: format!("{active_count}/{all_count} tools advertised (chars/4 estimate)"),
            });
        }

        Ok(SavingsSummary {
            project_id: project_id.to_string(),
            enabled,
            events: measured.events,
            baseline_tokens: measured.baseline_tokens,
            used_tokens: measured.used_tokens,
            overhead_tokens: measured.overhead_tokens,
            saved_tokens: measured.saved_tokens,
            net_saved_tokens: measured.net_saved_tokens,
            measured,
            potential,
            observed_billed,
            by_category,
            recent,
            computed,
            estimator_id: ESTIMATOR_ID.into(),
            token_estimator: format!("{ESTIMATOR_ID} (estimate; not a model tokenizer)"),
            disclaimer: "Three separate buckets, never summed: measured-in-process (Cortex returned vs withheld items, same chars/4-tr-script@v3 estimator: chars/4 English/ASCII, chars/3 detected Turkish, script-aware weights for dense scripts), potential (rolling context, hidden tools/skills - host-dependent), observed-billed (only from a host hook or user-supplied export; absent = unknown, never 0). Signed: saved = baseline - used; net = saved - overhead; negative net stays visible. Cache effects and provider billing are not included.".into(),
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
    fn invalid_savings_return_errors_instead_of_silent_loss() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
        store.conn.execute_batch("CREATE TRIGGER reject_savings BEFORE INSERT ON savings_events BEGIN SELECT RAISE(FAIL, 'test failure'); END;").unwrap();
        assert!(
            store
                .record_savings(None, "code_read", 12, 8, "failed")
                .is_err()
        );
        store
            .conn
            .execute_batch("DROP TRIGGER reject_savings;")
            .unwrap();
        #[cfg(target_pointer_width = "64")]
        assert!(
            store
                .record_savings(None, "code_read", usize::MAX, 0, "overflow")
                .is_err()
        );
    }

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
                "measured-in-process",
                "overhead",
            )
            .unwrap();
        let s = store.savings_summary(&p.id, 10).unwrap();
        assert_eq!(s.events, 3);
        // Signed accounting reconciles: baseline 2400 - used 1000 = 1400 saved
        // (negative event -100 included), minus overhead 100 = 1300 net.
        assert_eq!(s.baseline_tokens, 2400);
        assert_eq!(s.used_tokens, 1000);
        assert_eq!(s.saved_tokens, 1400);
        assert_eq!(s.overhead_tokens, 100);
        assert_eq!(s.net_saved_tokens, 1300);
        // What the code index spares is a guess, whatever label the row has.
        store
            .conn
            .execute(
                "UPDATE savings_events SET label = 'measured-in-process' WHERE category = 'code_search'",
                [],
            )
            .unwrap();
        let s = store.savings_summary(&p.id, 10).unwrap();
        assert_eq!((s.measured.events, s.potential.events), (3, 1));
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
        assert_eq!(store.savings_summary(&p.id, 10).unwrap().events, 3);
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
        assert_eq!(item.label, "potential");
    }
}
