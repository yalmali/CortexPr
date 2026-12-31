//! P2 `usage.v2`: read-only normalizer for host-provided billed usage exports.
//!
//! Trigger: a real OpenCode local SQLite usage database exists. This module
//! reads the two OpenCode storage surfaces (`session_message` v2 and legacy
//! `message`), deduplicates overlapping message ids, normalizes tokens/cost
//! per provider+model, reconciles against session aggregate columns and
//! against a local price table, and reports all of it as **observed billed
//! usage**. It never writes to the host database, never calls the network, and
//! never sums observed billed usage with Cortex's measured/potential buckets.
//!
//! Claude Code has no usage database; `read_claude_usage` builds the same report
//! from its local session transcripts.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{CortexError, Result};

pub const DEFAULT_PRICES_JSON: &str = include_str!("../fixtures/prices-v1.json");

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PriceEntry {
    pub provider: String,
    pub model: String,
    pub input_per_million: f64,
    pub output_per_million: f64,
    #[serde(default)]
    pub cache_read_per_million: f64,
    #[serde(default)]
    pub cache_write_per_million: f64,
    /// Rate for cache writes kept for one hour; defaults to
    /// `cache_write_per_million`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_1h_per_million: Option<f64>,
    /// Higher rates for a whole request with a long prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long_prompt: Option<LongPromptRate>,
    /// Defaults to `output_per_million` when omitted (reasoning tokens are
    /// commonly billed at the output rate).
    #[serde(default)]
    pub reasoning_per_million: Option<f64>,
}

/// Requests whose prompt (cached parts included) is longer than `over_tokens`
/// pay `multiplier` times every rate.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LongPromptRate {
    pub over_tokens: u64,
    pub multiplier: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PriceTable {
    pub version: u32,
    #[serde(default)]
    pub as_of: String,
    #[serde(default)]
    pub source: String,
    pub entries: Vec<PriceEntry>,
}

impl PriceTable {
    pub fn builtin() -> Result<Self> {
        Self::from_json_str(DEFAULT_PRICES_JSON)
    }

    pub fn from_path(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path).map_err(|e| {
            CortexError::validation(format!("cannot read price table {}: {e}", path.display()))
        })?;
        Self::from_json_str(&text)
    }

    pub fn from_json_str(text: &str) -> Result<Self> {
        let table: PriceTable = serde_json::from_str(text)
            .map_err(|e| CortexError::validation(format!("invalid price table: {e}")))?;
        table.validate()?;
        Ok(table)
    }

    fn validate(&self) -> Result<()> {
        if self.version == 0 {
            return Err(CortexError::validation("price table version must be >= 1"));
        }
        let mut seen = BTreeSet::new();
        for e in &self.entries {
            if e.provider.trim().is_empty() || e.model.trim().is_empty() {
                return Err(CortexError::validation(
                    "price table entry requires non-empty provider and model",
                ));
            }
            let rates = [
                e.input_per_million,
                e.output_per_million,
                e.cache_read_per_million,
                e.cache_write_per_million,
                e.reasoning_per_million.unwrap_or(0.0),
                e.cache_write_1h_per_million.unwrap_or(0.0),
                e.long_prompt.as_ref().map_or(0.0, |l| l.multiplier),
            ];
            if rates.iter().any(|r| !r.is_finite() || *r < 0.0) {
                return Err(CortexError::validation(format!(
                    "price table entry {}/{} has invalid rate",
                    e.provider, e.model
                )));
            }
            if !seen.insert((e.provider.clone(), e.model.clone())) {
                return Err(CortexError::validation(format!(
                    "duplicate price table entry {}/{}",
                    e.provider, e.model
                )));
            }
        }
        Ok(())
    }

    pub fn find(&self, provider: &str, model: &str) -> Option<&PriceEntry> {
        self.entries
            .iter()
            .find(|e| e.provider == provider && e.model == model)
    }
}

impl PriceEntry {
    pub fn compute_cost_usd(&self, tokens: &TokenCounts) -> f64 {
        let reasoning_rate = self
            .reasoning_per_million
            .unwrap_or(self.output_per_million);
        let hour_rate = self
            .cache_write_1h_per_million
            .unwrap_or(self.cache_write_per_million);
        let hour_writes = tokens.cache_write_1h.min(tokens.cache_write);
        let prompt = tokens
            .input
            .saturating_add(tokens.cache_read)
            .saturating_add(tokens.cache_write);
        let multiplier = match &self.long_prompt {
            Some(long) if prompt > long.over_tokens => long.multiplier,
            _ => 1.0,
        };
        multiplier
            * (tokens.input as f64 * self.input_per_million
                + tokens.output as f64 * self.output_per_million
                + tokens.reasoning as f64 * reasoning_rate
                + tokens.cache_read as f64 * self.cache_read_per_million
                + (tokens.cache_write - hour_writes) as f64 * self.cache_write_per_million
                + hour_writes as f64 * hour_rate)
            / 1_000_000.0
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TokenCounts {
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// Part of `cache_write` that is kept for one hour.
    #[serde(default)]
    pub cache_write_1h: u64,
}

impl TokenCounts {
    pub fn total(&self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.reasoning)
            .saturating_add(self.cache_read)
            .saturating_add(self.cache_write)
    }

    fn add_assign(&mut self, other: &Self) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.reasoning = self.reasoning.saturating_add(other.reasoning);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.cache_write = self.cache_write.saturating_add(other.cache_write);
        self.cache_write_1h = self.cache_write_1h.saturating_add(other.cache_write_1h);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageRecord {
    pub message_id: String,
    pub session_id: String,
    pub project_dir: Option<String>,
    pub surface: String,
    pub provider: String,
    pub model: String,
    pub variant: Option<String>,
    pub timestamp_ms: i64,
    pub tokens: TokenCounts,
    pub reported_cost_usd: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSkips {
    pub duplicate_ids: u64,
    pub duplicate_conflicts: u64,
    pub missing_tokens: u64,
    pub invalid_tokens: u64,
    pub missing_model: u64,
    pub missing_cost: u64,
    pub malformed_rows: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageTotals {
    pub messages: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub total_tokens: u64,
    pub reported_cost_usd: f64,
    pub reported_cost_messages: u64,
    pub missing_cost_messages: u64,
    pub computed_cost_usd: f64,
    pub priced_messages: u64,
    pub unpriced_messages: u64,
    /// `cache_read / (input + cache_read)` for this group (0 when empty).
    pub cache_hit_ratio: f64,
}

impl UsageTotals {
    fn add_tokens(&mut self, tokens: &TokenCounts) {
        self.messages += 1;
        self.input_tokens = self.input_tokens.saturating_add(tokens.input);
        self.output_tokens = self.output_tokens.saturating_add(tokens.output);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(tokens.reasoning);
        self.cache_read_tokens = self.cache_read_tokens.saturating_add(tokens.cache_read);
        self.cache_write_tokens = self.cache_write_tokens.saturating_add(tokens.cache_write);
        self.total_tokens = self.total_tokens.saturating_add(tokens.total());
    }

    fn add_record(&mut self, record: &UsageRecord, price: Option<&PriceEntry>) {
        self.add_tokens(&record.tokens);
        if let Some(cost) = record.reported_cost_usd {
            self.reported_cost_usd += cost;
            self.reported_cost_messages += 1;
        } else {
            self.missing_cost_messages += 1;
        }
        if let Some(entry) = price {
            self.computed_cost_usd += entry.compute_cost_usd(&record.tokens);
            self.priced_messages += 1;
        } else {
            self.unpriced_messages += 1;
        }
    }

    fn finish(&mut self) {
        let denom = self.input_tokens.saturating_add(self.cache_read_tokens);
        self.cache_hit_ratio = if denom > 0 {
            self.cache_read_tokens as f64 / denom as f64
        } else {
            0.0
        };
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageProjectRow {
    pub project_dir: String,
    pub sessions: usize,
    pub totals: UsageTotals,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageModelRow {
    pub provider: String,
    pub model: String,
    pub variants: Vec<String>,
    pub totals: UsageTotals,
}

/// One day in the time zone of this computer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageDayRow {
    /// `2026-12-31`
    pub day: String,
    pub messages: u64,
    pub tokens: u64,
    /// What the program reported, or else the list price.
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageDelta {
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub reasoning_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub total_tokens: i64,
    pub cost_usd: f64,
}

impl UsageDelta {
    fn is_zero(&self) -> bool {
        self.input_tokens == 0
            && self.output_tokens == 0
            && self.reasoning_tokens == 0
            && self.cache_read_tokens == 0
            && self.cache_write_tokens == 0
            && self.total_tokens == 0
            && self.cost_usd.abs() <= 1e-9
    }

    fn add_assign(&mut self, other: &Self) {
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(other.reasoning_tokens);
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(other.cache_read_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(other.cache_write_tokens);
        self.total_tokens = self.total_tokens.saturating_add(other.total_tokens);
        self.cost_usd += other.cost_usd;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionAggregateMismatch {
    pub session_id: String,
    pub project_dir: Option<String>,
    pub normalized_messages: u64,
    pub delta: UsageDelta,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageReconciliation {
    pub sessions_with_messages: u64,
    pub compared_sessions: u64,
    pub matched_sessions: u64,
    pub mismatched_sessions: u64,
    pub sessions_without_aggregate: u64,
    /// Sum of `normalized - session aggregate` across compared sessions.
    pub delta: UsageDelta,
    pub examples: Vec<SessionAggregateMismatch>,
    pub examples_truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostReconciliation {
    pub compared_messages: u64,
    pub reported_cost_usd: f64,
    pub computed_cost_usd: f64,
    /// `reported - computed` on priced messages that also carry reported cost.
    pub delta_usd: f64,
    pub priced_messages_missing_cost: u64,
    pub unpriced_messages_with_reported_cost: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PriceTableInfo {
    pub version: u32,
    pub as_of: String,
    pub source: String,
    pub entries: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageReport {
    pub source: String,
    pub surfaces: Vec<String>,
    pub project_filter: Option<String>,
    pub price_table: PriceTableInfo,
    pub skips: UsageSkips,
    pub totals: UsageTotals,
    pub projects: Vec<UsageProjectRow>,
    pub models: Vec<UsageModelRow>,
    /// Oldest first; only days with messages.
    #[serde(default)]
    pub days: Vec<UsageDayRow>,
    pub reconciliation: UsageReconciliation,
    pub cost_reconciliation: CostReconciliation,
    pub note: String,
}

#[derive(Debug, Clone, Default)]
struct SessionAggregate {
    cost: f64,
    tokens: TokenCounts,
}

#[derive(Debug, Clone, Default)]
struct SessionInfo {
    directory: Option<String>,
    aggregate: Option<SessionAggregate>,
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
        [table],
        |r| r.get(0),
    )?;
    Ok(count > 0)
}

fn table_columns(conn: &Connection, table: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
    let mut cols = Vec::new();
    for r in rows {
        cols.push(r?);
    }
    Ok(cols)
}

fn load_sessions(
    conn: &Connection,
    table: &str,
    infos: &mut HashMap<String, SessionInfo>,
) -> Result<bool> {
    if !table_exists(conn, table)? {
        return Ok(false);
    }
    let cols = table_columns(conn, table)?;
    let has = |name: &str| cols.iter().any(|c| c == name);
    if !has("id") || !has("directory") {
        return Ok(true);
    }
    let agg_cols = [
        "cost",
        "tokens_input",
        "tokens_output",
        "tokens_reasoning",
        "tokens_cache_read",
        "tokens_cache_write",
    ];
    let select_cols: Vec<String> = agg_cols
        .iter()
        .map(|c| {
            if has(c) {
                (*c).to_string()
            } else {
                "NULL".to_string()
            }
        })
        .collect();
    let sql = format!(
        "SELECT id, directory, {} FROM {table}",
        select_cols.join(", ")
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, Option<f64>>(2)?,
            r.get::<_, Option<i64>>(3)?,
            r.get::<_, Option<i64>>(4)?,
            r.get::<_, Option<i64>>(5)?,
            r.get::<_, Option<i64>>(6)?,
            r.get::<_, Option<i64>>(7)?,
        ))
    })?;
    for row in rows {
        let (id, directory, cost, ti, to, tr, tcr, tcw) = row?;
        let entry = infos.entry(id).or_default();
        if entry.directory.is_none()
            && let Some(dir) = directory
            && !dir.trim().is_empty()
        {
            entry.directory = Some(dir);
        }
        if entry.aggregate.is_none() {
            let all_null = cost.is_none()
                && ti.is_none()
                && to.is_none()
                && tr.is_none()
                && tcr.is_none()
                && tcw.is_none();
            if !all_null {
                let to_u64 = |v: Option<i64>| -> u64 { v.unwrap_or(0).max(0) as u64 };
                entry.aggregate = Some(SessionAggregate {
                    cost: cost.unwrap_or(0.0).max(0.0),
                    tokens: TokenCounts {
                        input: to_u64(ti),
                        output: to_u64(to),
                        reasoning: to_u64(tr),
                        cache_read: to_u64(tcr),
                        cache_write: to_u64(tcw),
                        cache_write_1h: 0,
                    },
                });
            }
        }
    }
    Ok(true)
}

fn normalize_path_for_compare(raw: &str) -> String {
    let p = Path::new(raw);
    let canon = crate::config::canonicalize_path(p).unwrap_or_else(|_| p.to_path_buf());
    let mut s = canon.to_string_lossy().replace('\\', "/");
    if let Some(rest) = s.strip_prefix("//?/UNC/") {
        s = format!("//{rest}");
    } else if let Some(rest) = s.strip_prefix("//?/") {
        s = rest.to_string();
    }
    let out = s.trim_end_matches('/').to_string();
    if cfg!(windows) {
        out.to_lowercase()
    } else {
        out
    }
}

fn delta_i64(a: u64, b: u64) -> i64 {
    (a as i128 - b as i128).clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

pub(crate) struct Filter {
    normalized: String,
    cache: HashMap<String, bool>,
}

impl Filter {
    pub(crate) fn new(path: &Path) -> Self {
        Self {
            normalized: normalize_path_for_compare(&path.to_string_lossy()),
            cache: HashMap::new(),
        }
    }

    pub(crate) fn matches(&mut self, dir: Option<&str>) -> bool {
        let Some(dir) = dir else {
            return false;
        };
        if let Some(hit) = self.cache.get(dir) {
            return *hit;
        }
        let hit = normalize_path_for_compare(dir) == self.normalized;
        self.cache.insert(dir.to_string(), hit);
        hit
    }
}

fn parse_token_counts(value: &Value) -> std::result::Result<TokenCounts, ()> {
    let obj = value.as_object().ok_or(())?;
    let get = |key: &str| -> std::result::Result<u64, ()> {
        match obj.get(key) {
            None | Some(Value::Null) => Ok(0),
            Some(v) => v.as_u64().ok_or(()),
        }
    };
    let input = get("input")?;
    let output = get("output")?;
    let reasoning = get("reasoning")?;
    let (cache_read, cache_write) = match obj.get("cache") {
        Some(Value::Object(cache)) => {
            let get_c = |key: &str| -> std::result::Result<u64, ()> {
                match cache.get(key) {
                    None | Some(Value::Null) => Ok(0),
                    Some(v) => v.as_u64().ok_or(()),
                }
            };
            (get_c("read")?, get_c("write")?)
        }
        Some(Value::Null) | None => (get("cache_read")?, get("cache_write")?),
        Some(_) => return Err(()),
    };
    Ok(TokenCounts {
        input,
        output,
        reasoning,
        cache_read,
        cache_write,
        cache_write_1h: 0,
    })
}

fn parse_reported_cost(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Number(n)) => n.as_f64().filter(|c| c.is_finite() && *c >= 0.0),
        _ => None,
    }
}

fn parse_model(data: &Value) -> (String, String, Option<String>) {
    let model_obj = data.get("model").and_then(|m| m.as_object());
    let provider = model_obj
        .and_then(|m| m.get("providerID"))
        .or_else(|| data.get("providerID"))
        .or_else(|| data.get("provider"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("unknown");
    let model = model_obj
        .and_then(|m| m.get("id"))
        .or_else(|| data.get("modelID"))
        .or_else(|| data.get("model"))
        .and_then(|v| if v.is_string() { v.as_str() } else { None })
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("unknown");
    let variant = model_obj
        .and_then(|m| m.get("variant"))
        .or_else(|| data.get("variant"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string());
    (
        clean_label(provider, "unknown"),
        clean_label(model, "unknown"),
        variant
            .map(|v| clean_label(&v, ""))
            .filter(|v| !v.is_empty()),
    )
}

/// DB-derived labels are shown in reports: drop control characters (ANSI/escape
/// and newline injection) and fall back when nothing printable remains.
fn clean_label(raw: &str, fallback: &str) -> String {
    let clean: String = raw.chars().filter(|c| !c.is_control()).collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

fn parse_fields(
    surface: &str,
    message_id: &str,
    session_id: &str,
    project_dir: Option<&str>,
    time_created: i64,
    data: &Value,
) -> std::result::Result<UsageRecord, &'static str> {
    let obj = data.as_object().ok_or("invalid_tokens")?;
    let tokens_value = match obj.get("tokens") {
        None | Some(Value::Null) => return Err("missing_tokens"),
        Some(v) => v,
    };
    let tokens = parse_token_counts(tokens_value).map_err(|_| "invalid_tokens")?;
    let (provider, model, variant) = parse_model(data);
    let reported_cost_usd = parse_reported_cost(obj.get("cost"));
    let timestamp_ms = if time_created > 0 {
        time_created
    } else {
        obj.get("time")
            .and_then(|t| t.get("created"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
    };
    Ok(UsageRecord {
        message_id: message_id.to_string(),
        session_id: session_id.to_string(),
        project_dir: project_dir.map(|s| s.to_string()),
        surface: surface.to_string(),
        provider,
        model,
        variant,
        timestamp_ms,
        tokens,
        reported_cost_usd,
    })
}

fn same_usage(a: &UsageRecord, b: &UsageRecord) -> bool {
    a.session_id == b.session_id
        && a.provider == b.provider
        && a.model == b.model
        && a.variant == b.variant
        && a.tokens == b.tokens
        && match (a.reported_cost_usd, b.reported_cost_usd) {
            (Some(x), Some(y)) => (x - y).abs() <= 1e-12,
            (None, None) => true,
            _ => false,
        }
}

/// SQLite knows the time zone of the computer; nothing else here does.
fn local_day(zone: &Connection, ms: i64) -> Result<String> {
    let sql = "SELECT strftime('%Y-%m-%d', ?1, 'unixepoch', 'localtime')";
    let day = zone
        .prepare_cached(sql)?
        .query_row([ms / 1000], |r| r.get::<_, Option<String>>(0))?;
    Ok(day.unwrap_or_default())
}

fn day_rows(records: &[UsageRecord], prices: &PriceTable) -> Result<Vec<UsageDayRow>> {
    const QUARTER_MS: i64 = 15 * 60 * 1000;
    let zone = Connection::open_in_memory()?;
    // No time zone changes its day within a quarter of an hour.
    let mut known: HashMap<i64, String> = HashMap::new();
    let mut days: BTreeMap<String, UsageDayRow> = BTreeMap::new();
    for record in records.iter().filter(|r| r.timestamp_ms > 0) {
        let quarter = record.timestamp_ms / QUARTER_MS;
        let day = match known.get(&quarter) {
            Some(day) => day.clone(),
            None => {
                let day = local_day(&zone, record.timestamp_ms)?;
                known.insert(quarter, day.clone());
                day
            }
        };
        let row = days.entry(day.clone()).or_insert_with(|| UsageDayRow {
            day,
            messages: 0,
            tokens: 0,
            cost_usd: 0.0,
        });
        let listed = || {
            let price = prices.find(&record.provider, &record.model);
            price.map_or(0.0, |p| p.compute_cost_usd(&record.tokens))
        };
        row.messages += 1;
        row.tokens = row.tokens.saturating_add(record.tokens.total());
        row.cost_usd += record.reported_cost_usd.unwrap_or_else(listed);
    }
    Ok(days.into_values().collect())
}

/// What this month has cost so far, against the limit that the user set.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MonthBudget {
    pub spent_usd: f64,
    /// 0 is no limit.
    pub limit_usd: i64,
    /// At this pace, at the end of the month.
    pub expected_usd: f64,
}

impl MonthBudget {
    /// `near` from 80% on, `over` from 100% on.
    pub fn state(&self) -> &'static str {
        match self.spent_usd / self.limit_usd.max(1) as f64 {
            _ if self.limit_usd <= 0 => "none",
            1.0.. => "over",
            0.8.. => "near",
            _ => "ok",
        }
    }
}

impl crate::store::Store {
    /// `days` of all programs together.
    pub fn month_budget<'a>(
        &self,
        days: impl IntoIterator<Item = &'a UsageDayRow>,
    ) -> Result<MonthBudget> {
        let (today, length): (String, f64) = self.conn().query_row(
            "SELECT strftime('%Y-%m-%d', 'now', 'localtime'),
                    CAST(strftime('%d', 'now', 'localtime', 'start of month', '+1 month', '-1 day') AS REAL)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(month_so_far(
            days,
            &today,
            length,
            self.setting_int("usage.month_limit_usd"),
        ))
    }
}

fn month_so_far<'a>(
    days: impl IntoIterator<Item = &'a UsageDayRow>,
    today: &str,
    length: f64,
    limit_usd: i64,
) -> MonthBudget {
    let days = days
        .into_iter()
        .filter(|d| d.day.get(..7) == today.get(..7));
    // An empty sum is -0.
    let spent_usd = days.map(|d| d.cost_usd).sum::<f64>() + 0.0;
    let gone: f64 = today.get(8..).and_then(|d| d.parse().ok()).unwrap_or(1.0);
    MonthBudget {
        spent_usd,
        limit_usd,
        expected_usd: spent_usd / gone.max(1.0) * length,
    }
}

fn build_report(
    records: &[UsageRecord],
    skips: UsageSkips,
    surfaces: Vec<String>,
    sessions: &HashMap<String, SessionInfo>,
    prices: &PriceTable,
    project_filter: Option<String>,
) -> Result<UsageReport> {
    let days = day_rows(records, prices)?;
    let mut totals = UsageTotals::default();
    let mut projects: HashMap<String, (BTreeSet<String>, UsageTotals)> = HashMap::new();
    let mut models: HashMap<(String, String), (BTreeSet<String>, UsageTotals)> = HashMap::new();
    let mut by_session: HashMap<String, (u64, TokenCounts, f64)> = HashMap::new();

    for record in records {
        let price = prices.find(&record.provider, &record.model);
        totals.add_record(record, price);
        let project_dir = record
            .project_dir
            .clone()
            .unwrap_or_else(|| "(unknown)".to_string());
        let p = projects.entry(project_dir).or_default();
        p.0.insert(record.session_id.clone());
        p.1.add_record(record, price);
        let m = models
            .entry((record.provider.clone(), record.model.clone()))
            .or_default();
        if let Some(variant) = &record.variant {
            m.0.insert(variant.clone());
        }
        m.1.add_record(record, price);
        let s = by_session
            .entry(record.session_id.clone())
            .or_insert_with(|| (0, TokenCounts::default(), 0.0));
        s.0 = s.0.saturating_add(1);
        s.1.add_assign(&record.tokens);
        s.2 += record.reported_cost_usd.unwrap_or(0.0);
    }
    totals.finish();

    let mut project_rows: Vec<UsageProjectRow> = projects
        .into_iter()
        .map(|(project_dir, (sessions, mut totals))| {
            totals.finish();
            UsageProjectRow {
                project_dir,
                sessions: sessions.len(),
                totals,
            }
        })
        .collect();
    project_rows.sort_by(|a, b| {
        b.totals
            .total_tokens
            .cmp(&a.totals.total_tokens)
            .then_with(|| a.project_dir.cmp(&b.project_dir))
    });

    let mut model_rows: Vec<UsageModelRow> = models
        .into_iter()
        .map(|((provider, model), (variants, mut totals))| {
            totals.finish();
            UsageModelRow {
                provider,
                model,
                variants: variants.into_iter().collect(),
                totals,
            }
        })
        .collect();
    model_rows.sort_by(|a, b| {
        b.totals
            .total_tokens
            .cmp(&a.totals.total_tokens)
            .then_with(|| a.provider.cmp(&b.provider))
            .then_with(|| a.model.cmp(&b.model))
    });

    let mut reconciliation = UsageReconciliation {
        sessions_with_messages: 0,
        compared_sessions: 0,
        matched_sessions: 0,
        mismatched_sessions: 0,
        sessions_without_aggregate: 0,
        delta: UsageDelta::default(),
        examples: Vec::new(),
        examples_truncated: false,
    };
    let mut session_ids: Vec<&String> = by_session.keys().collect();
    session_ids.sort();
    const MAX_EXAMPLES: usize = 10;
    for sid in session_ids {
        let (messages, tokens, reported_cost) = &by_session[sid];
        reconciliation.sessions_with_messages += 1;
        let agg = sessions.get(sid).and_then(|info| info.aggregate.as_ref());
        let Some(agg) = agg else {
            reconciliation.sessions_without_aggregate += 1;
            continue;
        };
        reconciliation.compared_sessions += 1;
        let delta = UsageDelta {
            input_tokens: delta_i64(tokens.input, agg.tokens.input),
            output_tokens: delta_i64(tokens.output, agg.tokens.output),
            reasoning_tokens: delta_i64(tokens.reasoning, agg.tokens.reasoning),
            cache_read_tokens: delta_i64(tokens.cache_read, agg.tokens.cache_read),
            cache_write_tokens: delta_i64(tokens.cache_write, agg.tokens.cache_write),
            total_tokens: delta_i64(tokens.total(), agg.tokens.total()),
            cost_usd: *reported_cost - agg.cost,
        };
        reconciliation.delta.add_assign(&delta);
        if delta.is_zero() {
            reconciliation.matched_sessions += 1;
        } else {
            reconciliation.mismatched_sessions += 1;
            if reconciliation.examples.len() < MAX_EXAMPLES {
                reconciliation.examples.push(SessionAggregateMismatch {
                    session_id: sid.clone(),
                    project_dir: sessions.get(sid).and_then(|s| s.directory.clone()),
                    normalized_messages: *messages,
                    delta,
                });
            } else {
                reconciliation.examples_truncated = true;
            }
        }
    }

    let mut cost_reconciliation = CostReconciliation {
        compared_messages: 0,
        reported_cost_usd: 0.0,
        computed_cost_usd: 0.0,
        delta_usd: 0.0,
        priced_messages_missing_cost: 0,
        unpriced_messages_with_reported_cost: 0,
    };
    for record in records {
        let Some(entry) = prices.find(&record.provider, &record.model) else {
            if record.reported_cost_usd.is_some() {
                cost_reconciliation.unpriced_messages_with_reported_cost += 1;
            }
            continue;
        };
        let Some(reported) = record.reported_cost_usd else {
            cost_reconciliation.priced_messages_missing_cost += 1;
            continue;
        };
        cost_reconciliation.compared_messages += 1;
        cost_reconciliation.reported_cost_usd += reported;
        cost_reconciliation.computed_cost_usd += entry.compute_cost_usd(&record.tokens);
    }
    cost_reconciliation.delta_usd =
        cost_reconciliation.reported_cost_usd - cost_reconciliation.computed_cost_usd;

    Ok(UsageReport {
        source: "opencode-sqlite".to_string(),
        surfaces,
        project_filter,
        price_table: PriceTableInfo {
            version: prices.version,
            as_of: prices.as_of.clone(),
            source: prices.source.clone(),
            entries: prices.entries.len(),
        },
        skips,
        totals,
        projects: project_rows,
        models: model_rows,
        days,
        reconciliation,
        cost_reconciliation,
        note: "Observed billed usage only (read-only host export); never summed with measured-in-process or potential savings. Cost delta = reported - computed on priced messages that carry reported cost; unknown models stay unpriced.".to_string(),
    })
}

pub(crate) fn open_usage_db(db_path: &Path) -> Result<Connection> {
    if !db_path.is_file() {
        return Err(CortexError::validation(format!(
            "OpenCode database not found: {}",
            db_path.display()
        )));
    }
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| {
        CortexError::validation(format!(
            "cannot open OpenCode database read-only at {}: {e}",
            db_path.display()
        ))
    })?;
    conn.execute_batch("PRAGMA query_only = ON; BEGIN;")?;
    Ok(conn)
}

fn scan_usage(
    conn: &Connection,
    sessions: &HashMap<String, SessionInfo>,
    filter_project: Option<&Path>,
    compare_duplicates: bool,
    mut accept: impl FnMut(UsageRecord),
) -> Result<(UsageSkips, Vec<String>)> {
    let has_v2 = table_exists(conn, "session_message")?;
    let has_legacy = table_exists(conn, "message")?;
    if !has_v2 && !has_legacy {
        return Err(CortexError::validation(
            "not an OpenCode usage database: missing session_message and message tables",
        ));
    }
    let mut filter = filter_project.map(Filter::new);
    let session_included = |session_id: &str, filter: &mut Option<Filter>| -> bool {
        match filter {
            None => true,
            Some(f) => {
                let dir = sessions
                    .get(session_id)
                    .and_then(|s| s.directory.as_deref());
                f.matches(dir)
            }
        }
    };

    let mut surfaces = Vec::new();
    if has_v2 {
        surfaces.push("session_message".to_string());
    }
    if has_legacy {
        surfaces.push("message".to_string());
    }
    let mut skips = UsageSkips::default();
    let mut seen: HashMap<String, Option<Box<UsageRecord>>> = HashMap::new();
    let mut invalid_ids: BTreeSet<String> = BTreeSet::new();

    if has_v2 {
        let mut stmt = conn.prepare(
            "SELECT id, session_id, type, time_created, data FROM session_message WHERE type = 'assistant'",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;
        for row in rows {
            let (id, session_id, _kind, time_created, data_text) = row?;
            if !session_included(&session_id, &mut filter) {
                continue;
            }
            let data: Value = match serde_json::from_str(&data_text) {
                Ok(v) => v,
                Err(_) => {
                    skips.malformed_rows += 1;
                    continue;
                }
            };
            let project_dir = sessions
                .get(&session_id)
                .and_then(|s| s.directory.as_deref());
            let parsed = parse_fields(
                "session_message",
                &id,
                &session_id,
                project_dir,
                time_created,
                &data,
            );
            match parsed {
                Ok(record) => {
                    if seen.contains_key(&id) {
                        skips.duplicate_ids += 1;
                        if let Some(Some(prev)) = seen.get(&id)
                            && !same_usage(prev, &record)
                        {
                            skips.duplicate_conflicts += 1;
                        }
                        continue;
                    }
                    if record.provider == "unknown" || record.model == "unknown" {
                        skips.missing_model += 1;
                    }
                    if record.reported_cost_usd.is_none() {
                        skips.missing_cost += 1;
                    }
                    seen.insert(id, compare_duplicates.then(|| Box::new(record.clone())));
                    accept(record);
                }
                Err("missing_tokens") => {
                    if invalid_ids.insert(id.clone()) {
                        skips.missing_tokens += 1;
                    }
                }
                Err("invalid_tokens") => {
                    if invalid_ids.insert(id.clone()) {
                        skips.invalid_tokens += 1;
                    }
                }
                Err(_) => {
                    skips.malformed_rows += 1;
                }
            }
        }
    }

    if has_legacy {
        let mut stmt = conn.prepare("SELECT id, session_id, time_created, data FROM message")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        for row in rows {
            let (id, session_id, time_created, data_text) = row?;
            if !session_included(&session_id, &mut filter) {
                continue;
            }
            let data: Value = match serde_json::from_str(&data_text) {
                Ok(v) => v,
                Err(_) => {
                    skips.malformed_rows += 1;
                    continue;
                }
            };
            if data.get("role").and_then(|v| v.as_str()) != Some("assistant") {
                continue;
            }
            let project_dir = sessions
                .get(&session_id)
                .and_then(|s| s.directory.as_deref());
            if seen.contains_key(&id) {
                skips.duplicate_ids += 1;
                if let Some(Some(prev)) = seen.get(&id)
                    && let Ok(candidate) = parse_fields(
                        "message",
                        &id,
                        &session_id,
                        project_dir,
                        time_created,
                        &data,
                    )
                    && !same_usage(prev, &candidate)
                {
                    skips.duplicate_conflicts += 1;
                }
                continue;
            }
            let parsed = parse_fields(
                "message",
                &id,
                &session_id,
                project_dir,
                time_created,
                &data,
            );
            match parsed {
                Ok(record) => {
                    if record.provider == "unknown" || record.model == "unknown" {
                        skips.missing_model += 1;
                    }
                    if record.reported_cost_usd.is_none() {
                        skips.missing_cost += 1;
                    }
                    seen.insert(id, compare_duplicates.then(|| Box::new(record.clone())));
                    accept(record);
                }
                Err("missing_tokens") => {
                    seen.insert(id.clone(), None);
                    if invalid_ids.insert(id) {
                        skips.missing_tokens += 1;
                    }
                }
                Err("invalid_tokens") => {
                    seen.insert(id.clone(), None);
                    if invalid_ids.insert(id) {
                        skips.invalid_tokens += 1;
                    }
                }
                Err(_) => {
                    skips.malformed_rows += 1;
                }
            }
        }
    }

    Ok((skips, surfaces))
}

/// Read an OpenCode SQLite usage database read-only and build a normalized,
/// reconciled report. The host database is never modified.
pub fn read_opencode_usage(
    db_path: &Path,
    filter_project: Option<&Path>,
    prices: &PriceTable,
) -> Result<UsageReport> {
    let conn = open_usage_db(db_path)?;
    let mut sessions = HashMap::new();
    load_sessions(&conn, "session_v2", &mut sessions)?;
    load_sessions(&conn, "session", &mut sessions)?;
    let mut records = Vec::new();
    let (skips, surfaces) = scan_usage(&conn, &sessions, filter_project, true, |record| {
        records.push(record);
    })?;
    build_report(
        &records,
        skips,
        surfaces,
        &sessions,
        prices,
        filter_project.map(|p| p.display().to_string()),
    )
}

/// Installation-wide counts for diagnostics. Keep only the IDs needed for
/// deduplication, without loading session metadata or building per-model reports.
pub(crate) fn read_opencode_totals(db_path: &Path) -> Result<UsageTotals> {
    let conn = open_usage_db(db_path)?;
    let mut totals = UsageTotals::default();
    scan_usage(&conn, &HashMap::new(), None, false, |record| {
        totals.add_tokens(&record.tokens);
    })?;
    Ok(totals)
}

/// Read Claude Code session transcripts (`<config>/projects`) and build the same
/// report. Only ids, model names, folders and token counts are kept.
pub fn read_claude_usage(
    projects_dir: &Path,
    filter_project: Option<&Path>,
    prices: &PriceTable,
) -> Result<UsageReport> {
    if !projects_dir.is_dir() {
        return Err(CortexError::validation(format!(
            "Claude Code transcripts not found: {}",
            projects_dir.display()
        )));
    }
    let mut files = Vec::new();
    collect_transcripts(projects_dir, 0, &mut files);
    files.sort();
    let mut filter = filter_project.map(Filter::new);
    let mut skips = UsageSkips::default();
    let mut records: Vec<UsageRecord> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for file in &files {
        scan_transcript(file, &mut filter, &mut skips, &mut records, &mut seen);
    }
    skips.missing_cost = records.len() as u64;
    let mut report = build_report(
        &records,
        skips,
        vec!["transcripts".to_string()],
        &HashMap::new(),
        prices,
        filter_project.map(|p| p.display().to_string()),
    )?;
    report.source = "claude-code-transcripts".to_string();
    report.note = "Token counts Claude Code wrote to its local transcripts (read-only; deleted after 30 days by default). Cost is a list-price estimate, not a bill: subscription plans are billed differently.".to_string();
    Ok(report)
}

/// Transcript files, subagent transcripts included. Links are not followed.
pub(crate) fn collect_transcripts(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() && depth < 6 {
            collect_transcripts(&entry.path(), depth + 1, out);
        } else if kind.is_file() && entry.path().extension().is_some_and(|ext| ext == "jsonl") {
            out.push(entry.path());
        }
    }
}

/// Add the replies of one transcript. A reply is written once per content block
/// and copied into resumed or forked sessions, so its id counts only once.
fn scan_transcript(
    file: &Path,
    filter: &mut Option<Filter>,
    skips: &mut UsageSkips,
    records: &mut Vec<UsageRecord>,
    seen: &mut HashMap<String, usize>,
) {
    let Ok(handle) = fs::File::open(file) else {
        return;
    };
    let mut reader = BufReader::new(handle);
    let mut line = Vec::new();
    // The shell can move between folders; the session belongs to the first one.
    let mut project_dir: Option<String> = None;
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let has = |needle: &[u8]| line.windows(needle.len()).any(|w| w == needle);
        if !(has(b"\"usage\"") || project_dir.is_none() && has(b"\"cwd\"")) {
            continue;
        }
        let Ok(row) = serde_json::from_slice::<Value>(&line) else {
            skips.malformed_rows += 1;
            continue;
        };
        if project_dir.is_none() {
            project_dir = row.get("cwd").and_then(Value::as_str).map(str::to_string);
        }
        if row.get("type").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        if let Some(filter) = filter
            && !filter.matches(project_dir.as_deref())
        {
            continue;
        }
        let message = &row["message"];
        let model = message["model"].as_str().unwrap_or("unknown");
        // Placeholder replies Claude Code writes itself, without a request.
        let (Some(id), Some(usage)) = (message["id"].as_str(), message.get("usage")) else {
            continue;
        };
        if model == "<synthetic>" {
            continue;
        }
        let Ok(tokens) = claude_tokens(usage) else {
            if !seen.contains_key(id) {
                seen.insert(id.to_string(), usize::MAX);
                skips.invalid_tokens += 1;
            }
            continue;
        };
        match seen.get(id) {
            // Only unreadable lines of this reply so far.
            Some(&usize::MAX) => skips.invalid_tokens -= 1,
            Some(&at) => {
                // Early lines of a streamed reply carry a partial output count.
                if tokens.output > records[at].tokens.output {
                    records[at].tokens = tokens;
                }
                continue;
            }
            None => {}
        }
        let mut model = clean_label(undated_model(model), "unknown");
        if usage["speed"] == "fast" {
            model.push_str("-fast");
        }
        seen.insert(id.to_string(), records.len());
        records.push(UsageRecord {
            message_id: id.to_string(),
            session_id: row["sessionId"].as_str().unwrap_or("unknown").to_string(),
            project_dir: project_dir.clone(),
            surface: "transcripts".to_string(),
            provider: "anthropic".to_string(),
            model,
            variant: None,
            timestamp_ms: row["timestamp"]
                .as_str()
                .and_then(crate::util::ms_from_iso)
                .unwrap_or(0),
            tokens,
            reported_cost_usd: None,
        });
    }
}

fn claude_tokens(usage: &Value) -> std::result::Result<TokenCounts, ()> {
    let get = |value: Option<&Value>| match value {
        None | Some(Value::Null) => Ok(0),
        Some(v) => v.as_u64().ok_or(()),
    };
    Ok(TokenCounts {
        input: get(usage.get("input_tokens"))?,
        output: get(usage.get("output_tokens"))?,
        reasoning: 0,
        cache_read: get(usage.get("cache_read_input_tokens"))?,
        cache_write: get(usage.get("cache_creation_input_tokens"))?,
        cache_write_1h: get(usage.pointer("/cache_creation/ephemeral_1h_input_tokens"))?,
    })
}

/// `claude-haiku-4-5-20251001` is priced as `claude-haiku-4-5`.
fn undated_model(model: &str) -> &str {
    match model.rsplit_once('-') {
        Some((base, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => model,
    }
}

/// Folder Claude Code keeps its transcripts in.
pub fn default_claude_projects_dir() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::config::home_dir().join(".claude"))
        .join("projects")
}

/// Default OpenCode database path for this platform (read-only source).
pub fn default_opencode_db_path() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("OPENCODE_DB") {
        let p = PathBuf::from(explicit);
        if !p.as_os_str().is_empty() {
            return Some(p);
        }
    }
    let non_empty = |key: &str| {
        std::env::var_os(key)
            .filter(|v| !v.to_string_lossy().trim().is_empty())
            .map(PathBuf::from)
    };
    let base = if let Some(xdg) = non_empty("XDG_DATA_HOME") {
        xdg
    } else {
        // Mirror home_dir(): HOME first, then USERPROFILE on Windows.
        let home = non_empty("HOME").or_else(|| non_empty("USERPROFILE"))?;
        home.join(".local").join("share")
    };
    Some(base.join("opencode").join("opencode.db"))
}
