//! Local product diagnostics: privacy-safe, aggregated usage counters and a
//! one-click manual export bundle for development feedback.
//!
//! Cortex never sends telemetry. This module keeps **content-free** aggregate
//! counters in the local SQLite database so a developer can ask a user to
//! export a single JSON file and then see where the product saves tokens,
//! where it spends them, which errors occur and where latency bottlenecks
//! are.
//!
//! Hard privacy rules (enforced by the shape of the data, not by convention):
//! - No memory titles/content, no queries, no prompts, no file paths, no
//!   project names, no error message text, no session ids, no hostnames.
//! - Only finite categorical labels, counts, integer millisecond sums and
//!   fixed latency-bucket counters. Unknown/attacker-controlled labels are
//!   either whitelisted or reduced to `other`.
//! - One random `installId` (128 bits from the local OS RNG; not derived from
//!   hardware, account or filesystem) lets a developer correlate repeated
//!   exports from the same machine without identifying the machine.
//! - Export is manual only: a local JSON file (0600 where supported) written
//!   on explicit user action. There is no upload code and no network access.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::{CortexError, Result};
use crate::savings::{LABEL_MEASURED, LABEL_OBSERVED, LABEL_POTENTIAL, savings_bucket};
use crate::settings::{SETTINGS, SettingKind};
use crate::store::Store;
use crate::util::{iso_from_ms, now_ms};

/// Version of the exported JSON bundle shape (independent of the DB schema).
pub const DIAG_BUNDLE_SCHEMA: u32 = 1;
/// Counters older than this many days are pruned on the next write.
pub const DIAG_RETENTION_DAYS: i64 = 90;
/// Default window for the activity counters in an export.
pub const DIAG_ACTIVITY_DAYS: i64 = 30;
/// Upper bound on activity counter rows included in one export.
const MAX_EXPORT_ROWS: usize = 5000;

type ActivityLabels = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

/// Options for building/exporting the diagnostics bundle.
#[derive(Debug, Clone, Copy)]
pub struct ExportOptions {
    /// Also include installation-wide token and message totals from OpenCode.
    pub include_host_usage: bool,
    /// How many days of activity counters to include.
    pub activity_days: i64,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            include_host_usage: false,
            activity_days: DIAG_ACTIVITY_DAYS,
        }
    }
}

/// Result of writing one diagnostics bundle to a local file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagExportOutcome {
    pub path: String,
    pub file_name: String,
    pub bytes: u64,
    pub generated_at: String,
    pub counters: u64,
    pub error_events: u64,
}

/// 0-based index into the fixed latency buckets.
pub fn latency_bucket(ms: u64) -> usize {
    if ms < 10 {
        0
    } else if ms < 50 {
        1
    } else if ms < 250 {
        2
    } else if ms < 1000 {
        3
    } else if ms < 5000 {
        4
    } else {
        5
    }
}

fn category(raw: &str, allowed: &'static str) -> &'static str {
    allowed
        .split_ascii_whitespace()
        .find(|value| *value == raw)
        .unwrap_or("other")
}

pub(crate) fn host_category(raw: &str) -> &'static str {
    category(
        raw,
        "claude-code claude opencode cursor codex gemini-cli vscode windsurf cline roo-code zed unknown",
    )
}

fn activity_labels(
    surface: &str,
    name: &str,
    action: &str,
    outcome: &str,
    error: &str,
) -> ActivityLabels {
    let surface = category(surface, "cli gui mcp hook");
    let names = match surface {
        "cli" => "init hook integrate mcp status remember update forget search pack check-quote checkpoint
            verify task workspace evidence undo lint code hygiene skill doctor eval demo settings skills code savings usage ext optimize backup roll diagnostics review export",
        "gui" => include_str!("../../gui/commands.txt"),
        "mcp" => "initialize context_pack remember search link checkpoint verify task workspace hygiene code skill settings ext roll",
        "hook" => "user-prompt-submit pre-tool-use post-tool-use post-tool-use-failure session-start pre-compact unknown-event",
        _ => "",
    };
    let name = category(name, names);
    let action = if surface == "mcp" && name == "initialize" {
        // v12/v13 counters may still contain the free-form client version.
        host_category(action.split('/').next().unwrap_or(""))
    } else if action.is_empty() {
        ""
    } else {
        category(action, "ab add adopt append apply apply-plugin approve batch brief build category cards cards+shortlist clean compact
            create decide describe disable disabled edit enable expand export finish frozen get index install integrate
            learned list load names none note outline plan preview read rebase refs reject remove render reset restore revoke
            revoke-plugin rollback route route-eval saved scan search session-start set shortlist show skip start stats status suggested
            sync tree grep uninstall unintegrate user-prompt-submit post-tool-use pre-compact recovery resume-cost")
    };
    let outcome = category(
        if outcome.is_empty() { "ok" } else { outcome },
        "ok error none empty abstain_nothing_known abstain_budget_exhausted abstain_other",
    );
    let error = if error.is_empty() {
        ""
    } else {
        category(error, "database io serialization invalid_input validation unavailable not_found security path_escape config
            conflict rollback_incomplete rollback_failed")
    };
    (surface, name, action, outcome, error)
}

#[cfg(test)]
mod label_tests {
    use super::activity_labels;

    /// A tool counted as "other" cannot be told from any other one.
    #[test]
    fn every_tool_and_hook_is_counted_under_its_own_name() {
        for tool in crate::mcp::tool_definitions() {
            let name = tool["name"].as_str().unwrap();
            assert_eq!(activity_labels("mcp", name, "", "", "").1, name);
        }
        for hook in ["pre-tool-use", "post-tool-use-failure"] {
            assert_eq!(activity_labels("hook", hook, "", "", "").1, hook);
        }
        for action in [
            "cards",
            "cards+shortlist",
            "shortlist",
            "names",
            "saved",
            "note",
        ] {
            assert_eq!(
                activity_labels("hook", "post-tool-use", action, "", "").2,
                action
            );
        }
        for action in ["start", "finish", "tree", "grep", "apply"] {
            assert_eq!(activity_labels("mcp", "task", action, "", "").2, action);
        }
        assert_eq!(activity_labels("mcp", "/home/x", "", "", "").1, "other");
        assert_eq!(
            activity_labels("mcp", "code", "", "error", "unavailable").4,
            "unavailable"
        );
    }
}

/// Map a core error to a stable category (never includes the message).
pub fn error_kind(err: &CortexError) -> &'static str {
    match err {
        CortexError::Database(_) => "database",
        CortexError::Io(_) => "io",
        CortexError::Serialization(_) => "serialization",
        CortexError::InvalidInput(_) => "invalid_input",
        CortexError::Validation(_) => "validation",
        CortexError::Unavailable(_) => "unavailable",
        CortexError::NotFound(_) => "not_found",
        CortexError::Security(_) => "security",
        CortexError::PathEscape(_) => "path_escape",
        CortexError::Config(_) => "config",
        CortexError::Conflict(_) => "conflict",
        CortexError::InvalidStatus { .. } | CortexError::InvalidRelation { .. } => "validation",
    }
}

/// Map a stringified core error (GUI command boundary) to a category.
pub fn error_kind_text(msg: &str) -> &'static str {
    let m = msg.trim().to_ascii_lowercase();
    if m.starts_with("database error") {
        "database"
    } else if m.starts_with("i/o error") {
        "io"
    } else if m.starts_with("serialization error") {
        "serialization"
    } else if m.starts_with("invalid input") {
        "invalid_input"
    } else if m.starts_with("validation failed") {
        "validation"
    } else if m.starts_with("not available") {
        "unavailable"
    } else if m.starts_with("not found") {
        "not_found"
    } else if m.starts_with("security check failed") {
        "security"
    } else if m.starts_with("path escapes") {
        "path_escape"
    } else if m.starts_with("config error") {
        "config"
    } else if m.starts_with("rolling conflict")
        || m.starts_with("roll conflict")
        || m.starts_with("conflict")
    {
        "conflict"
    } else {
        "other"
    }
}

/// UTC day key `YYYY-MM-DD` for aggregation and retention.
pub fn utc_day(ms: i64) -> String {
    iso_from_ms(ms).chars().take(10).collect()
}

/// Best-effort counter write: diagnostics must never break a user operation.
pub fn record(
    store: &Store,
    surface: &str,
    name: &str,
    action: &str,
    outcome: &str,
    error_kind: &str,
    duration_ms: u64,
) {
    let _ = try_record(
        store,
        surface,
        name,
        action,
        outcome,
        error_kind,
        duration_ms,
    );
}

#[allow(clippy::too_many_arguments)]
fn try_record(
    store: &Store,
    surface: &str,
    name: &str,
    action: &str,
    outcome: &str,
    error_kind: &str,
    duration_ms: u64,
) -> Result<()> {
    let now = now_ms();
    let day = utc_day(now);
    let (surface, name, action, outcome, error_kind) =
        activity_labels(surface, name, action, outcome, error_kind);
    let dur = duration_ms.min(i64::MAX as u64) as i64;
    let (lt10, lt50, lt250, lt1000, lt5000, ge5000) = match latency_bucket(duration_ms) {
        0 => (1, 0, 0, 0, 0, 0),
        1 => (0, 1, 0, 0, 0, 0),
        2 => (0, 0, 1, 0, 0, 0),
        3 => (0, 0, 0, 1, 0, 0),
        4 => (0, 0, 0, 0, 1, 0),
        _ => (0, 0, 0, 0, 0, 1),
    };
    store.conn().execute(
        "INSERT INTO diag_counters
            (day, surface, name, action, outcome, error_kind, count, total_ms, max_ms,
             lt10, lt50, lt250, lt1000, lt5000, ge5000)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
         ON CONFLICT(day, surface, name, action, outcome, error_kind) DO UPDATE SET
            count = count + 1,
            total_ms = total_ms + excluded.total_ms,
            max_ms = MAX(max_ms, excluded.max_ms),
            lt10 = lt10 + excluded.lt10,
            lt50 = lt50 + excluded.lt50,
            lt250 = lt250 + excluded.lt250,
            lt1000 = lt1000 + excluded.lt1000,
            lt5000 = lt5000 + excluded.lt5000,
            ge5000 = ge5000 + excluded.ge5000",
        params![
            day, surface, name, action, outcome, error_kind, dur, lt10, lt50, lt250, lt1000,
            lt5000, ge5000
        ],
    )?;
    // Retention: prune once per UTC day.
    let last: Option<String> = store
        .conn()
        .query_row(
            "SELECT value FROM diag_meta WHERE key = 'diag.last_prune_day'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if last.as_deref() != Some(day.as_str()) {
        let cutoff = utc_day(now - DIAG_RETENTION_DAYS * 86_400_000);
        let _ = store
            .conn()
            .execute("DELETE FROM diag_counters WHERE day < ?1", params![cutoff]);
        let _ = store.conn().execute(
            "INSERT INTO diag_meta(key, value) VALUES('diag.last_prune_day', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![day],
        );
    }
    Ok(())
}

/// Stable random install identifier (128 bits, generated locally once).
pub fn install_id(store: &Store) -> Result<String> {
    if let Some(existing) = store
        .conn()
        .query_row(
            "SELECT value FROM diag_meta WHERE key = 'install_id'",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .filter(|v| !v.is_empty())
    {
        return Ok(existing);
    }
    let a = crate::ids::new_id("i")?;
    let b = crate::ids::new_id("i")?;
    let id = format!("{a}_{}", &b[2..]);
    store.conn().execute(
        "INSERT INTO diag_meta(key, value) VALUES('install_id', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value WHERE value = ''",
        params![id],
    )?;
    Ok(store.conn().query_row(
        "SELECT value FROM diag_meta WHERE key = 'install_id'",
        [],
        |r| r.get(0),
    )?)
}

fn count(store: &Store, sql: &str) -> Result<i64> {
    Ok(store.conn().query_row(sql, [], |r| r.get(0))?)
}

fn grouped_counts(
    store: &Store,
    sql: &str,
    allowed: &'static str,
) -> Result<BTreeMap<&'static str, i64>> {
    let mut stmt = store.conn().prepare(sql)?;
    let rows = stmt.query_map([], |r| {
        Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?))
    })?;
    let mut map = BTreeMap::new();
    for row in rows {
        let (key, value) = row?;
        *map.entry(category(key.as_deref().unwrap_or(""), allowed))
            .or_default() += value;
    }
    Ok(map)
}

#[derive(Default)]
struct SavingsAgg {
    events: i64,
    baseline_tokens: i64,
    used_tokens: i64,
    overhead_tokens: i64,
    saved_tokens: i64,
    net_saved_tokens: i64,
}

impl SavingsAgg {
    fn add(&mut self, events: i64, baseline: i64, used: i64, overhead: i64, saved: i64, net: i64) {
        self.events += events;
        self.baseline_tokens += baseline;
        self.used_tokens += used;
        self.overhead_tokens += overhead;
        self.saved_tokens += saved;
        self.net_saved_tokens += net;
    }

    fn to_json(&self, label: &str) -> Value {
        json!({
            "label": label,
            "events": self.events,
            "baselineTokens": self.baseline_tokens,
            "usedTokens": self.used_tokens,
            "overheadTokens": self.overhead_tokens,
            "savedTokens": self.saved_tokens,
            "netSavedTokens": self.net_saved_tokens,
        })
    }
}

fn savings_section(store: &Store) -> Result<Value> {
    let mut buckets: BTreeMap<&str, SavingsAgg> = BTreeMap::new();
    for label in [LABEL_MEASURED, LABEL_POTENTIAL, LABEL_OBSERVED] {
        buckets.insert(label, SavingsAgg::default());
    }
    let mut categories = BTreeMap::<_, SavingsAgg>::new();
    let mut stmt = store.conn().prepare(
        "SELECT category, label, COUNT(*),
                COALESCE(SUM(baseline_tokens), 0), COALESCE(SUM(used_tokens), 0),
                COALESCE(SUM(overhead_tokens), 0), COALESCE(SUM(saved_tokens), 0),
                COALESCE(SUM(net_saved_tokens), 0)
         FROM savings_events
         GROUP BY category, label
         ORDER BY category, label",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, i64>(5)?,
            r.get::<_, i64>(6)?,
            r.get::<_, i64>(7)?,
        ))
    })?;
    for row in rows {
        let (category, label, events, baseline, used, overhead, saved, net) = row?;
        let category = self::category(
            &category,
            "context_pack code_read code_search skill_route remember_batch tool_hide context_roll",
        );
        let bucket = savings_bucket(category, &label);
        buckets
            .entry(bucket)
            .or_default()
            .add(events, baseline, used, overhead, saved, net);
        categories
            .entry((category, bucket))
            .or_default()
            .add(events, baseline, used, overhead, saved, net);
    }
    let by_category = categories
        .into_iter()
        .map(|((category, label), totals)| {
            let mut row = totals.to_json(label);
            row["category"] = json!(category);
            row
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "estimatorId": crate::savings::ESTIMATOR_ID,
        "measured": buckets[LABEL_MEASURED].to_json(LABEL_MEASURED),
        "potential": buckets[LABEL_POTENTIAL].to_json(LABEL_POTENTIAL),
        "observedBilled": buckets[LABEL_OBSERVED].to_json(LABEL_OBSERVED),
        "byCategory": by_category,
        "note": "Three buckets are reported separately and never summed; measured is in-process selected-item savings, potential is host-dependent, observedBilled only comes from host usage exports.",
    }))
}

fn host_usage_section() -> Value {
    let Some(db) = crate::usage::default_opencode_db_path().filter(|p| p.is_file()) else {
        return json!({ "available": false, "reason": "no_host_usage_db" });
    };
    match crate::usage::read_opencode_totals(&db) {
        Ok(totals) => {
            json!({
                "available": true,
                "scope": "all_host_projects",
                "totals": {
                    "messages": totals.messages,
                    "inputTokens": totals.input_tokens,
                    "outputTokens": totals.output_tokens,
                    "reasoningTokens": totals.reasoning_tokens,
                    "cacheReadTokens": totals.cache_read_tokens,
                    "cacheWriteTokens": totals.cache_write_tokens,
                    "totalTokens": totals.total_tokens,
                },
            })
        }
        Err(_) => json!({ "available": false, "reason": "read_failed" }),
    }
}

fn activity_section(store: &Store, days: i64) -> Result<Value> {
    let days = days.clamp(1, DIAG_RETENTION_DAYS);
    let since = utc_day(now_ms() - days * 86_400_000);
    let mut stmt = store.conn().prepare(
        "SELECT day, surface, name, action, outcome, error_kind, count, total_ms, max_ms,
                lt10, lt50, lt250, lt1000, lt5000, ge5000
         FROM diag_counters
         WHERE day >= ?1
         ORDER BY day ASC, surface ASC, name ASC, action ASC, outcome ASC, error_kind ASC
         LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![since, (MAX_EXPORT_ROWS + 1) as i64], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, i64>(6)?,
            r.get::<_, i64>(7)?,
            r.get::<_, i64>(8)?,
            r.get::<_, i64>(9)?,
            r.get::<_, i64>(10)?,
            r.get::<_, i64>(11)?,
            r.get::<_, i64>(12)?,
            r.get::<_, i64>(13)?,
            r.get::<_, i64>(14)?,
        ))
    })?;
    let mut counters = BTreeMap::<_, (i64, i64, i64, [i64; 6])>::new();
    let mut truncated = false;
    for (index, row) in rows.enumerate() {
        if index >= MAX_EXPORT_ROWS {
            truncated = true;
            break;
        }
        let (
            day,
            surface,
            name,
            action,
            outcome,
            error_kind,
            count,
            total_ms,
            max_ms,
            lt10,
            lt50,
            lt250,
            lt1000,
            lt5000,
            ge5000,
        ) = row?;
        let labels = activity_labels(&surface, &name, &action, &outcome, &error_kind);
        let Some(day) = date_label(day) else { continue };
        let entry = counters.entry((day, labels)).or_default();
        entry.0 += count;
        entry.1 += total_ms;
        entry.2 = entry.2.max(max_ms);
        for (total, count) in entry
            .3
            .iter_mut()
            .zip([lt10, lt50, lt250, lt1000, lt5000, ge5000])
        {
            *total += count;
        }
    }
    let mut totals = BTreeMap::<_, (i64, i64, i64)>::new();
    let counters = counters.into_iter().map(|((day, (surface, name, action, outcome, error_kind)), (count, total_ms, max_ms, buckets))| {
        let entry = totals.entry((surface, name, action, outcome)).or_default();
        entry.0 += count;
        entry.1 += total_ms;
        entry.2 = entry.2.max(max_ms);
        let mut item = json!({
            "day": day,
            "surface": surface,
            "name": name,
            "action": action,
            "outcome": outcome,
            "count": count,
            "totalMs": total_ms,
            "maxMs": max_ms,
            "avgMs": if count > 0 { (total_ms as f64 / count as f64 * 10.0).round() / 10.0 } else { 0.0 },
            "latencyBuckets": {
                "lt10ms": buckets[0],
                "lt50ms": buckets[1],
                "lt250ms": buckets[2],
                "lt1000ms": buckets[3],
                "lt5000ms": buckets[4],
                "ge5000ms": buckets[5],
            },
        });
        if !error_kind.is_empty() {
            item["errorKind"] = json!(error_kind);
        }
        item
    }).collect::<Vec<_>>();
    let totals: Vec<Value> = totals
        .into_iter()
        .map(|((surface, name, action, outcome), (count, total_ms, max_ms))| {
            json!({
                "surface": surface,
                "name": name,
                "action": action,
                "outcome": outcome,
                "count": count,
                "totalMs": total_ms,
                "maxMs": max_ms,
                "avgMs": if count > 0 { (total_ms as f64 / count as f64 * 10.0).round() / 10.0 } else { 0.0 },
            })
        })
        .collect();
    Ok(json!({
        "days": days,
        "since": since,
        "truncated": truncated,
        "counters": counters,
        "totals": totals,
    }))
}

fn date_label(day: String) -> Option<String> {
    (day.len() == 10
        && day.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 4 | 7) {
                byte == b'-'
            } else {
                byte.is_ascii_digit()
            }
        }))
    .then_some(day)
}

fn errors_section(store: &Store, days: i64) -> Result<Value> {
    let days = days.clamp(1, DIAG_RETENTION_DAYS);
    let since = utc_day(now_ms() - days * 86_400_000);
    let mut stmt = store.conn().prepare(
        "SELECT surface, name, action, error_kind, SUM(count), MAX(day)
         FROM diag_counters
         WHERE day >= ?1 AND (outcome = 'error' OR error_kind <> '')
         GROUP BY surface, name, action, error_kind
         ORDER BY SUM(count) DESC, surface, name, action, error_kind",
    )?;
    let rows = stmt.query_map(params![since], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, String>(5)?,
        ))
    })?;
    let mut groups = BTreeMap::<_, (i64, String)>::new();
    let mut total = 0i64;
    for row in rows {
        let (surface, name, action, kind, count, last_day) = row?;
        let (surface, name, action, _, kind) =
            activity_labels(&surface, &name, &action, "error", &kind);
        total += count;
        let kind = if kind.is_empty() { "unknown" } else { kind };
        let entry = groups.entry((surface, name, action, kind)).or_default();
        entry.0 += count;
        if let Some(last_day) = date_label(last_day)
            && last_day > entry.1
        {
            entry.1 = last_day;
        }
    }
    let mut groups: Vec<_> = groups.into_iter().collect();
    groups.sort_by_key(|(_, (count, _))| std::cmp::Reverse(*count));
    let by_kind = groups
        .into_iter()
        .map(|((surface, name, action, kind), (count, last_day))| {
            json!({
                "surface": surface,
                "name": name,
                "action": action,
                "errorKind": kind,
                "count": count,
                "lastDay": last_day,
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "total": total,
        "byKind": by_kind,
        "note": "Only categorical error kinds are stored; error messages, paths and payloads are never recorded.",
    }))
}

fn data_profile(store: &Store) -> Result<Value> {
    let now = now_ms();
    let active: i64 = store.conn().query_row(
        "SELECT COUNT(*) FROM nodes WHERE (valid_to IS NULL OR valid_to > ?1)
           AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = nodes.id AND ri.state <> 'approved')",
        params![now],
        |r| r.get(0),
    )?;
    let mut models = Vec::new();
    {
        let mut stmt = store.conn().prepare(
            "SELECT e.model, e.dim, COUNT(*) FROM embeddings e
             JOIN nodes n ON n.id = e.node_id
             WHERE NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = n.id AND ri.state <> 'approved')
             GROUP BY e.model, e.dim ORDER BY e.model, e.dim",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(json!({
                "model": if r.get::<_, String>(0)? == crate::embed::EMBEDDING_MODEL {
                    crate::embed::EMBEDDING_MODEL
                } else {
                    "other"
                },
                "dim": r.get::<_, i64>(1)?,
                "count": r.get::<_, i64>(2)?,
            }))
        })?;
        for row in rows {
            models.push(row?);
        }
    }
    let packs = {
        let (count, tokens, naive, items): (i64, i64, i64, i64) = store.conn().query_row(
            "SELECT COUNT(*), COALESCE(SUM(tokens_est), 0), COALESCE(SUM(naive_tokens_est), 0),
                    COALESCE(SUM(items_count), 0)
             FROM context_packs",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        json!({
            "total": count,
            "tokensEstTotal": tokens,
            "naiveTokensEstTotal": naive,
            "itemsTotal": items,
        })
    };
    let db_bytes = fs::metadata(&store.paths().db_path)
        .map(|m| m.len())
        .unwrap_or(0);
    Ok(json!({
        "projects": count(store, "SELECT COUNT(*) FROM projects")?,
        "nodes": {
            "total": count(store, "SELECT COUNT(*) FROM nodes WHERE NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = nodes.id AND ri.state <> 'approved')")?,
            "active": active,
            "byKind": grouped_counts(store, "SELECT kind, COUNT(*) FROM nodes WHERE NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = nodes.id AND ri.state <> 'approved') GROUP BY kind ORDER BY kind",
                "fact decision dead_end file symbol source claim idea task note")?,
            "byStatus": grouped_counts(store, "SELECT status, COUNT(*) FROM nodes WHERE NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = nodes.id AND ri.state <> 'approved') GROUP BY status ORDER BY status",
                "verified unverified derived refuted proposed accepted superseded confirmed suspected current stale missing retrieved unreachable paywalled suspicious hypothesis exploring validated parked rejected open in_progress done blocked")?,
        },
        "reviewQueue": {
            "pending": count(store, "SELECT COUNT(*) FROM review_items WHERE state = 'pending'")?,
            "approved": count(store, "SELECT COUNT(*) FROM review_items WHERE state = 'approved'")?,
            "rejected": count(store, "SELECT COUNT(*) FROM review_items WHERE state = 'rejected'")?,
        },
        "edges": count(store, "SELECT COUNT(*) FROM edges e WHERE NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = e.from_id AND ri.state <> 'approved') AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = e.to_id AND ri.state <> 'approved')")?,
        "embeddings": {
            "total": count(store, "SELECT COUNT(*) FROM embeddings e JOIN nodes n ON n.id = e.node_id WHERE NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = n.id AND ri.state <> 'approved')")?,
            "models": models,
        },
        "skills": {
            "total": count(store, "SELECT COUNT(*) FROM skills")?,
            "enabled": count(store, "SELECT COUNT(*) FROM skills WHERE enabled = 1")?,
            "managed": count(store, "SELECT COUNT(*) FROM skills WHERE managed = 1")?,
            "learnedTerms": count(store, "SELECT COUNT(*) FROM skill_learned_terms")?,
        },
        "contextPacks": packs,
        "checkpoints": {
            "total": count(store, "SELECT COUNT(*) FROM checkpoints")?,
            "files": count(store, "SELECT COUNT(*) FROM checkpoint_files")?,
        },
        "verifications": {
            "total": count(store, "SELECT COUNT(*) FROM verifications")?,
            "byResult": grouped_counts(store, "SELECT result, COUNT(*) FROM verifications GROUP BY result ORDER BY result",
                "pass fail error skip")?,
            "autoReverted": count(store, "SELECT COUNT(*) FROM verifications WHERE auto_reverted = 1")?,
        },
        "rolling": {
            "streams": count(store, "SELECT COUNT(*) FROM roll_streams")?,
            "blocks": count(store, "SELECT COUNT(*) FROM roll_blocks")?,
            "decisions": count(store, "SELECT COUNT(*) FROM roll_decisions")?,
        },
        "code": {
            "files": count(store, "SELECT COUNT(*) FROM code_files")?,
            "symbols": count(store, "SELECT COUNT(*) FROM code_symbols")?,
            "edges": count(store, "SELECT COUNT(*) FROM code_edges")?,
        },
        "extensions": count(store, "SELECT COUNT(*) FROM extensions")?,
        "dbBytes": db_bytes,
    }))
}

fn settings_section(store: &Store) -> Value {
    let mut map = serde_json::Map::new();
    for def in SETTINGS {
        match def.kind {
            SettingKind::Bool => {
                map.insert(def.key.to_string(), json!(store.setting_bool(def.key)));
            }
            SettingKind::Int => {
                map.insert(def.key.to_string(), json!(store.setting_int(def.key)));
            }
            SettingKind::String => {}
        }
    }
    Value::Object(map)
}

/// Build the diagnostics bundle as JSON. Never includes user content, paths,
/// queries, project names or error message text.
pub fn build_bundle(store: &Store, version: &str, opts: ExportOptions) -> Result<Value> {
    let now = now_ms();
    let schema_version: i64 = store
        .conn()
        .query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let days = opts.activity_days.clamp(1, DIAG_RETENTION_DAYS);
    Ok(json!({
        "kind": "cortex-diagnostics",
        "schemaVersion": DIAG_BUNDLE_SCHEMA,
        "generatedAt": iso_from_ms(now),
        "app": {
            "name": "cortex",
            "version": version,
            "schemaVersion": schema_version,
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "installId": install_id(store)?,
        },
        "privacy": {
            "localOnly": true,
            "automatedUpload": false,
            "containsUserContent": false,
            "containsFilePaths": false,
            "containsQueries": false,
            "containsProjectNames": false,
            "containsErrorMessages": false,
            "cortexScope": "all_cortex_projects",
            "installIdNote": "random local identifier; not derived from hardware, account or filesystem",
        },
        "dataProfile": data_profile(store)?,
        "savings": savings_section(store)?,
        "hostUsage": if opts.include_host_usage { host_usage_section() } else { json!({ "available": false, "reason": "excluded" }) },
        "settings": settings_section(store),
        "activity": activity_section(store, days)?,
        "errors": errors_section(store, days)?,
    }))
}

fn compact_stamp(generated_at: &str) -> String {
    generated_at
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect::<String>()
}

fn avoid_collision(path: PathBuf) -> Result<PathBuf> {
    if !path.exists() {
        return Ok(path);
    }
    let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("cortex-diagnostics")
        .to_string();
    for n in 2..1000 {
        let candidate = parent.join(format!("{stem}-{n}.json"));
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(CortexError::validation(
        "too many diagnostics exports with the same timestamp; remove old files or pass a different --out path",
    ))
}

/// Write the diagnostics bundle to a local file. `out` may be a directory or a
/// `.json` file path; when omitted the file goes to `~/Downloads` if present,
/// otherwise `<data>/exports/`. Returns the written path and small stats.
pub fn write_export(
    store: &Store,
    version: &str,
    out: Option<&Path>,
    opts: ExportOptions,
) -> Result<DiagExportOutcome> {
    if let Some(p) = out {
        crate::integrations::refuse_symlink_target(p, "write")?;
    }
    let bundle = build_bundle(store, version, opts)?;
    let generated_at = bundle
        .get("generatedAt")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let file_name_default = format!("cortex-diagnostics-{}.json", compact_stamp(&generated_at));
    let target_dir: PathBuf;
    let target_path = match out {
        Some(p)
            if p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("json")) =>
        {
            if let Some(parent) = p.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent)?;
            }
            avoid_collision(p.to_path_buf())?
        }
        Some(p) => {
            let dir = if p.is_file() {
                p.parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| p.to_path_buf())
            } else {
                p.to_path_buf()
            };
            fs::create_dir_all(&dir)?;
            avoid_collision(dir.join(&file_name_default))?
        }
        None => {
            let downloads = crate::config::home_dir().join("Downloads");
            if downloads.is_dir() {
                target_dir = downloads;
            } else {
                target_dir = store.paths().root.join("exports");
                fs::create_dir_all(&target_dir)?;
                let _ = crate::config::restrict_dir(&target_dir);
            }
            avoid_collision(target_dir.join(&file_name_default))?
        }
    };
    let bytes = serde_json::to_vec_pretty(&bundle)?;
    crate::config::atomic_replace(&target_path, &bytes, Some(0o600))?;
    #[cfg(unix)]
    {
        let _ = crate::config::restrict_file(&target_path);
    }
    let counters = bundle
        .pointer("/activity/counters")
        .and_then(Value::as_array)
        .map(|a| a.len() as u64)
        .unwrap_or(0);
    let error_events = bundle
        .pointer("/errors/total")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .max(0) as u64;
    let file_name = target_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    Ok(DiagExportOutcome {
        path: target_path.display().to_string(),
        file_name,
        bytes: bytes.len() as u64,
        generated_at,
        counters,
        error_events,
    })
}
