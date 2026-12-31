//! Persistent feature flags and settings.
//!
//! Every toggle changes real behaviour in the core/MCP layer; the GUI and CLI
//! only read/write this table. Values are stored as compact JSON scalars.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::{CortexError, Result};
use crate::store::Store;
use crate::util::now_ms;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKind {
    Bool,
    Int,
    String,
}

impl SettingKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SettingKind::Bool => "bool",
            SettingKind::Int => "int",
            SettingKind::String => "string",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SettingDef {
    pub key: &'static str,
    pub kind: SettingKind,
    pub category: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub default_bool: bool,
    pub default_int: i64,
    pub min_int: i64,
    pub max_int: i64,
}

impl SettingDef {
    pub fn default_value(&self) -> Value {
        match self.kind {
            SettingKind::Bool => json!(self.default_bool),
            SettingKind::Int => json!(self.default_int),
            SettingKind::String => json!(""),
        }
    }
}

macro_rules! bool_setting {
    ($key:literal, $cat:literal, $label:literal, $desc:literal, $default:expr) => {
        SettingDef {
            key: $key,
            kind: SettingKind::Bool,
            category: $cat,
            label: $label,
            description: $desc,
            default_bool: $default,
            default_int: 0,
            min_int: 0,
            max_int: 0,
        }
    };
}

macro_rules! int_setting {
    ($key:literal, $cat:literal, $label:literal, $desc:literal, $default:expr, $min:expr, $max:expr) => {
        SettingDef {
            key: $key,
            kind: SettingKind::Int,
            category: $cat,
            label: $label,
            description: $desc,
            default_bool: false,
            default_int: $default,
            min_int: $min,
            max_int: $max,
        }
    };
}

macro_rules! string_setting {
    ($key:literal, $cat:literal, $label:literal, $desc:literal) => {
        SettingDef {
            key: $key,
            kind: SettingKind::String,
            category: $cat,
            label: $label,
            description: $desc,
            default_bool: false,
            default_int: 0,
            min_int: 0,
            max_int: 0,
        }
    };
}

/// Canonical list of settings. Defaults are chosen to be safe and useful out
/// of the box; expensive or risky actions remain explicit.
pub const SETTINGS: &[SettingDef] = &[
    bool_setting!(
        "context.include_code",
        "context",
        "Inject relevant code blocks",
        "Add budgeted symbol/block snippets from the local code index to context_pack so the agent reads only needed blocks.",
        true
    ),
    bool_setting!(
        "context.include_skills",
        "context",
        "Suggest relevant skills",
        "Include a compact shortlist of task-relevant skills from the skill router in context_pack.",
        true
    ),
    bool_setting!(
        "retrieval.rrf",
        "context",
        "RRF hybrid fusion (A/B experiment)",
        "Use Reciprocal Rank Fusion instead of fixed lexical/semantic weights in search and context packs. Off by default: keep only if frozen eval A/B shows non-regression + improvement.",
        false
    ),
    int_setting!(
        "retrieval.rrf_k",
        "context",
        "RRF smoothing constant k",
        "Reciprocal Rank Fusion k constant (default 60 is a baseline to beat, not a law).",
        60,
        1,
        1000
    ),
    bool_setting!(
        "retrieval.trigram",
        "context",
        "Trigram lexical index (A/B experiment)",
        "Add the contentless FTS5 trigram index to lexical candidates (substring, typo and Turkish suffix recall) via RRF fusion. Off by default: keep only if frozen + trigram A/B passes all pre-registered gates.",
        false
    ),
    bool_setting!(
        "code.enabled",
        "code",
        "Code brain",
        "Enable the unified code index (file/symbol graph, block search, outline, references, safe edits) and the code tool.",
        true
    ),
    bool_setting!(
        "code.auto_index",
        "code",
        "Auto refresh code index",
        "Incrementally refresh changed files before context packs and code searches instead of waiting for an explicit index call.",
        true
    ),
    bool_setting!(
        "code.auto_checkpoint",
        "code",
        "Checkpoint before code edits",
        "Create a recovery snapshot before applying a code edit through Cortex. Turn off only for tiny throwaway workspaces.",
        true
    ),
    int_setting!(
        "code.max_file_kb",
        "code",
        "Max source file size (KB)",
        "Files larger than this are skipped by the code index (generated/minified files are excluded too).",
        256,
        16,
        2048
    ),
    bool_setting!(
        "code.dependents_note",
        "code",
        "Name code that depends on a record",
        "When a task deletes, renames or merges a kind of record, its start answer names the other files that keep or look up that record. Reads only the code index.",
        true
    ),
    bool_setting!(
        "hooks.file_notes",
        "hooks",
        "File decisions and dead ends",
        "After a file is read or edited, show one decision or dead end recorded for that file once per session. Off by default. Claude Code reports reads only after `cortex hook install` runs again.",
        false
    ),
    bool_setting!(
        "hooks.related_tests",
        "hooks",
        "Suggest related tests",
        "After an edit changes a function body, name up to 3 test files or tests that likely call it. Off by default.",
        false
    ),
    bool_setting!(
        "skills.enabled",
        "skills",
        "Skill router",
        "Enable the hierarchical skill registry, skill search/load tool and context-pack skill suggestions.",
        true
    ),
    bool_setting!(
        "skills.auto_scan",
        "skills",
        "Scan installed skills at MCP start",
        "Read-only discovery of skills installed in OpenCode, Claude Code and Agent Skills folders when cortex mcp starts.",
        true
    ),
    bool_setting!(
        "skills.include_project",
        "skills",
        "Include project skills (untrusted)",
        "Index skills from project folders (.opencode/.claude/.agents skills) in the current workspace. Off by default: repository-controlled skills are untrusted instructions and opt-in only.",
        false
    ),
    bool_setting!(
        "skills.suggest",
        "skills",
        "Suggest skills in context packs",
        "Add the compact Suggested Skills block to context_pack (at most 2 cards from the precision-gated skill router; silent when unsure). On by default since the router was measured (evals/skill_routing.jsonl).",
        true
    ),
    int_setting!(
        "skills.max_suggestions",
        "skills",
        "Max skill suggestions",
        "How many skills the router may suggest per context pack (capped at 2; a low-margin ambiguity suppresses all cards).",
        2,
        1,
        2
    ),
    bool_setting!(
        "savings.enabled",
        "savings",
        "Record token savings",
        "Write estimated baseline/used/saved token events to the local savings ledger for the dashboard.",
        true
    ),
    bool_setting!(
        "extensions.enabled",
        "extensions",
        "Extension hub AI tool",
        "Advertise the read-only ext MCP tool so the agent can list extensions. The GUI Extensions tab always stays available for user-managed installs.",
        true
    ),
    bool_setting!(
        "cache.local_prewarm",
        "cache",
        "Local prewarm at MCP start",
        "Warm SQLite pages, embeddings and FTS locally when the MCP server starts. Provider prompt-cache pings are intentionally not sent: R26 found they are not reliably renewed and can waste spend.",
        true
    ),
    bool_setting!(
        "tools.dynamic_catalog",
        "tools",
        "Hide disabled tools from MCP catalog",
        "Only advertise tools whose feature module is enabled (code brain, skill router, extension hub, rolling context), reducing tool-schema tokens.",
        true
    ),
    bool_setting!(
        "rolling.enabled",
        "rolling",
        "Rolling context",
        "Enable append-only rolling context streams and the roll MCP tool (compact only uncompacted tail chunks, never rewrite earlier compacted blocks). Off by default; its active decisions are kept as decision memories.",
        false
    ),
    int_setting!(
        "rolling.keep_tail_tokens",
        "rolling",
        "Raw tail kept by extractive compaction",
        "When compacting without a caller summary, newest uncompacted chunks up to this token budget stay raw.",
        1500,
        0,
        16000
    ),
    int_setting!(
        "rolling.max_summary_tokens",
        "rolling",
        "Max compact summary tokens",
        "Upper bound for one compacted block summary (caller-provided or deterministic extractive).",
        800,
        64,
        4000
    ),
    int_setting!(
        "rolling.rebase_after_blocks",
        "rolling",
        "Suggest rebase after N blocks",
        "After this many immutable compacted blocks, status/render suggest an explicit rebase (which invalidates the cached prefix once).",
        8,
        2,
        32
    ),
    bool_setting!(
        "capture.review",
        "capture",
        "Review agent captures before recall",
        "When on, MCP remember calls are stored as pending captures (hidden from search, context packs and evidence checks) until a human approves them via cortex review or the GUI review queue.",
        false
    ),
    string_setting!(
        "model.address",
        "context",
        "Your own text model: address",
        "Cortex contains no model. Name the address of a model program on this computer (Ollama: http://localhost:11434, LM Studio: http://localhost:1234) or of a provider (https://api.openai.com/v1) and search also finds what says the same in other words. A provider gets the texts of your memories and code, without those marked as secret. Empty: words only."
    ),
    string_setting!(
        "model.name",
        "context",
        "Your own text model: name",
        "Name of a text embedding model there, for example embeddinggemma. It is checked when you save it and refused when it cannot tell related texts from unrelated ones. The search is prepared in the background."
    ),
    string_setting!(
        "policy.write_globs",
        "policy",
        "Allowed code edit paths",
        "Comma/newline-separated workspace-relative globs that code edits may change (empty = unrestricted; * and ? stay within one segment, ** crosses segments)."
    ),
    bool_setting!(
        "policy.rollback_dry_run",
        "policy",
        "Dry-run rollback by default",
        "Default-safe rollback policy: preview rollback effects and require explicit confirmation before restoring or deleting workspace files.",
        true
    ),
    bool_setting!(
        "policy.require_preview",
        "policy",
        "Require code edit preview",
        "Require a matching preview token from code action=edit preview=true before applying code edits.",
        false
    ),
    bool_setting!(
        "capture.corrections",
        "capture",
        "Propose lasting instructions",
        "Sentences of yours such as 'from now on use pnpm' go into the review queue as proposals. Nothing is learned until you accept it there.",
        false
    ),
    int_setting!(
        "usage.month_limit_usd",
        "context",
        "Monthly limit for agents (US dollars)",
        "Cortex warns when the usage of your agents on this computer reaches 80% and 100% of this sum in a month (0 = no limit). It is an estimate at list prices, not a bill, and it stops nothing.",
        0,
        0,
        1000000
    ),
];

pub fn setting_def(key: &str) -> Option<&'static SettingDef> {
    SETTINGS.iter().find(|s| s.key == key)
}

/// Normalize a workspace-relative path (not a glob) for policy matching:
/// trim, backslashes to `/`, drop leading `./` and empty segments. Absolute
/// paths (POSIX or drive-prefixed), NUL bytes and `..` components return None.
fn normalize_policy_path(raw: &str) -> Option<String> {
    if raw.contains('\0') {
        return None;
    }
    let s = raw.trim().replace('\\', "/");
    if s.is_empty() || s.starts_with('/') {
        return None;
    }
    if s.len() >= 2 && s.as_bytes()[0].is_ascii_alphabetic() && s.as_bytes()[1] == b':' {
        return None;
    }
    let mut parts = Vec::new();
    for comp in s.split('/') {
        if comp.is_empty() || comp == "." {
            continue;
        }
        if comp == ".." {
            return None;
        }
        parts.push(comp);
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// The matcher is recursive, so the pattern length bounds its stack use.
const MAX_GLOB_CHARS: usize = 1_024;

/// Normalize a workspace-relative glob pattern the same way paths are
/// normalized. Absolute patterns and `..` components are rejected.
fn normalize_glob_opt(raw: &str) -> Option<String> {
    if raw.chars().nth(MAX_GLOB_CHARS).is_some() {
        return None;
    }
    normalize_policy_path(raw)
}

/// Validate and normalize one glob pattern.
pub fn normalize_glob_pattern(raw: &str) -> Result<String> {
    if raw.chars().nth(MAX_GLOB_CHARS).is_some() {
        return Err(CortexError::invalid(format!(
            "glob pattern is too long (at most {MAX_GLOB_CHARS} characters)"
        )));
    }
    normalize_glob_opt(raw).ok_or_else(|| {
        CortexError::invalid(format!(
            "invalid policy.write_globs pattern '{}': must be workspace-relative without '..' or an absolute prefix",
            raw.trim()
        ))
    })
}

/// Parse the comma/newline-separated `policy.write_globs` setting into
/// normalized patterns. Empty input yields an empty list (unrestricted).
pub fn parse_write_globs(raw: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for part in raw.split([',', '\n']) {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        out.push(normalize_glob_pattern(trimmed)?);
    }
    Ok(out)
}

fn glob_match_normalized(pattern: &str, path: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let s: Vec<char> = path.chars().collect();
    fn go(p: &[char], s: &[char], pi: usize, si: usize, memo: &mut [Vec<Option<bool>>]) -> bool {
        if let Some(hit) = memo[pi][si] {
            return hit;
        }
        let result = if pi == p.len() {
            si == s.len()
        } else if p[pi] == '*' {
            if pi + 1 < p.len() && p[pi + 1] == '*' {
                let mut next = pi + 2;
                while next < p.len() && p[next] == '*' {
                    next += 1;
                }
                if next < p.len() && p[next] == '/' {
                    // `**/` matches zero segments, or one or more complete
                    // segments ending in '/', so `a/**/b` matches `a/b` and
                    // `a/x/y/b` but not `a/xb`.
                    go(p, s, next + 1, si, memo)
                        || s[si..]
                            .iter()
                            .position(|&c| c == '/')
                            .is_some_and(|rel| go(p, s, pi, si + rel + 1, memo))
                } else {
                    // `**` matches any characters, including '/'.
                    go(p, s, next, si, memo) || (si < s.len() && go(p, s, pi, si + 1, memo))
                }
            } else {
                // `*` matches zero or more non-'/' characters.
                go(p, s, pi + 1, si, memo)
                    || (si < s.len() && s[si] != '/' && go(p, s, pi, si + 1, memo))
            }
        } else if p[pi] == '?' {
            si < s.len() && s[si] != '/' && go(p, s, pi + 1, si + 1, memo)
        } else {
            si < s.len() && s[si] == p[pi] && go(p, s, pi + 1, si + 1, memo)
        };
        memo[pi][si] = Some(result);
        result
    }
    let mut memo = vec![vec![None; s.len() + 1]; p.len() + 1];
    go(&p, &s, 0, 0, &mut memo)
}

/// Deterministic workspace-relative glob matcher. `*` matches within one path
/// segment, `?` matches one non-separator character, and `**` matches across
/// segments. Backslashes and leading `./` are normalized; absolute paths,
/// paths containing `..`, and invalid patterns never match.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let Some(norm_pattern) = normalize_glob_opt(pattern) else {
        return false;
    };
    let Some(norm_path) = normalize_policy_path(path) else {
        return false;
    };
    glob_match_normalized(&norm_pattern, &norm_path)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingItem {
    pub key: String,
    pub kind: String,
    pub category: String,
    pub label: String,
    pub description: String,
    pub value: Value,
    pub default: Value,
    pub default_bool: bool,
    pub default_int: i64,
    pub min_int: i64,
    pub max_int: i64,
}

impl Store {
    fn stored_setting(&self, key: &str) -> Result<Option<Value>> {
        use rusqlite::OptionalExtension;
        let raw: Option<String> = self
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?;
        // Corrupt/edited JSON falls back to the safe default, but real database
        // errors are propagated instead of being silently hidden.
        match raw {
            Some(text) => Ok(serde_json::from_str(&text).ok()),
            None => Ok(None),
        }
    }

    pub fn get_setting(&self, key: &str) -> Result<Value> {
        let def = setting_def(key)
            .ok_or_else(|| CortexError::invalid(format!("unknown setting '{key}'")))?;
        if let Some(v) = self.stored_setting(key)? {
            // Stored values are validated on write; tolerate older/edited rows.
            if value_valid(def, &v) {
                return Ok(v);
            }
        }
        Ok(def.default_value())
    }

    pub fn setting_bool(&self, key: &str) -> bool {
        self.get_setting(key)
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| setting_def(key).map(|d| d.default_bool).unwrap_or(false))
    }

    pub fn setting_int(&self, key: &str) -> i64 {
        self.get_setting(key)
            .ok()
            .and_then(|v| v.as_i64())
            .unwrap_or_else(|| setting_def(key).map(|d| d.default_int).unwrap_or(0))
    }

    pub fn setting_string(&self, key: &str) -> String {
        self.get_setting(key)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default()
    }

    /// Normalized workspace-relative globs allowed for code edits. An empty
    /// list means unrestricted; invalid or corrupt stored values fail closed.
    pub fn policy_write_globs(&self) -> Result<Vec<String>> {
        use rusqlite::OptionalExtension;
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'policy.write_globs'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let text = match raw {
            Some(encoded) => serde_json::from_str::<String>(&encoded)
                .map_err(|e| CortexError::invalid(format!("policy.write_globs: {e}")))?,
            None => String::new(),
        };
        parse_write_globs(&text)
    }

    /// Whether a workspace-relative path may be changed by code edits under
    /// `policy.write_globs`. Invalid stored globs fail closed.
    pub fn policy_path_allowed(&self, rel_path: &str) -> bool {
        // A rule that cannot be read is no permission.
        let Ok(patterns) = self.policy_write_globs() else {
            return false;
        };
        if patterns.is_empty() {
            return true;
        }
        let Some(norm_path) = normalize_policy_path(rel_path) else {
            return false;
        };
        patterns
            .iter()
            .any(|pattern| glob_match_normalized(pattern, &norm_path))
    }

    /// Default-safe rollback policy consumed by the MCP policy layer.
    pub fn policy_rollback_dry_run(&self) -> bool {
        self.setting_bool("policy.rollback_dry_run")
    }

    /// Whether code edits require a matching preview token.
    pub fn policy_require_preview(&self) -> bool {
        self.setting_bool("policy.require_preview")
    }

    pub fn set_setting_value(&self, key: &str, value: Value) -> Result<Value> {
        let def = setting_def(key)
            .ok_or_else(|| CortexError::invalid(format!("unknown setting '{key}'")))?;
        if def.kind == SettingKind::String
            && def.key == "policy.write_globs"
            && let Some(text) = value.as_str()
            && text.chars().count() <= 512
        {
            parse_write_globs(text)?;
        }
        if !value_valid(def, &value) {
            return Err(CortexError::invalid(match def.kind {
                SettingKind::Bool => format!("setting '{key}' expects true or false"),
                SettingKind::Int => format!(
                    "setting '{key}' expects an integer between {} and {}",
                    def.min_int, def.max_int
                ),
                SettingKind::String => format!("setting '{key}' expects a string (max 512 chars)"),
            }));
        }
        let compact = serde_json::to_string(&value)?;
        self.conn.execute(
            "INSERT INTO settings(key, value, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            rusqlite::params![key, compact, now_ms()],
        )?;
        Ok(value)
    }

    /// Parse a string from CLI/JSON into the typed value for this setting.
    pub fn set_setting_str(&self, key: &str, raw: &str) -> Result<Value> {
        let def = setting_def(key)
            .ok_or_else(|| CortexError::invalid(format!("unknown setting '{key}'")))?;
        let trimmed = raw.trim();
        let value = match def.kind {
            SettingKind::Bool => match trimmed.to_ascii_lowercase().as_str() {
                "true" | "1" | "on" | "yes" => json!(true),
                "false" | "0" | "off" | "no" => json!(false),
                _ => {
                    return Err(CortexError::invalid(format!(
                        "setting '{key}' expects a boolean (true/false)"
                    )));
                }
            },
            SettingKind::Int => {
                let n: i64 = trimmed.parse().map_err(|_| {
                    CortexError::invalid(format!("setting '{key}' expects an integer"))
                })?;
                json!(n)
            }
            SettingKind::String => json!(trimmed),
        };
        self.set_setting_value(key, value)
    }

    /// Set a setting from a JSON value, accepting strings for bool/int keys
    /// (so CLI/GUI text input and MCP arguments share one validator).
    pub fn set_setting_auto(&self, key: &str, value: &Value) -> Result<Value> {
        let def = setting_def(key)
            .ok_or_else(|| CortexError::invalid(format!("unknown setting '{key}'")))?;
        if let Some(text) = value.as_str()
            && def.kind != SettingKind::String
        {
            return self.set_setting_str(key, text);
        }
        self.set_setting_value(key, value.clone())
    }

    pub fn reset_setting(&self, key: &str) -> Result<Value> {
        let def = setting_def(key)
            .ok_or_else(|| CortexError::invalid(format!("unknown setting '{key}'")))?;
        self.conn
            .execute("DELETE FROM settings WHERE key = ?1", [key])?;
        Ok(def.default_value())
    }

    pub fn list_settings(&self) -> Result<Vec<SettingItem>> {
        let mut out = Vec::with_capacity(SETTINGS.len());
        for def in SETTINGS {
            let value = self.get_setting(def.key)?;
            out.push(SettingItem {
                key: def.key.to_string(),
                kind: def.kind.as_str().to_string(),
                category: def.category.to_string(),
                label: def.label.to_string(),
                description: def.description.to_string(),
                value,
                default: def.default_value(),
                default_bool: def.default_bool,
                default_int: def.default_int,
                min_int: def.min_int,
                max_int: def.max_int,
            });
        }
        Ok(out)
    }
}

fn value_valid(def: &SettingDef, value: &Value) -> bool {
    match def.kind {
        SettingKind::Bool => value.is_boolean(),
        SettingKind::Int => value
            .as_i64()
            .map(|n| n >= def.min_int && n <= def.max_int)
            .unwrap_or(false),
        SettingKind::String => value
            .as_str()
            .map(|s| s.chars().count() <= 512)
            .unwrap_or(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_overlong_glob_is_refused_and_not_followed() {
        let long = "**/".repeat(200_000) + "x";
        assert!(!glob_match(&long, "a.txt"));
        let error = normalize_glob_pattern(&long).unwrap_err().to_string();
        assert!(error.contains("too long") && error.len() < 200, "{error}");
        // The longest pattern that is allowed still works.
        let most = "**/".repeat((MAX_GLOB_CHARS - 5) / 3) + "a.txt";
        assert!(glob_match(&most, "a.txt"));
    }
    use crate::config::CorePaths;

    #[test]
    fn settings_roundtrip_validation_and_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
        assert!(store.setting_bool("code.enabled"));
        assert!(store.setting_bool("skills.suggest"));
        assert_eq!(store.setting_int("skills.max_suggestions"), 2);
        store.set_setting_str("code.auto_index", "false").unwrap();
        assert!(!store.setting_bool("code.auto_index"));
        assert!(store.set_setting_str("code.max_file_kb", "512").is_ok());
        assert!(store.set_setting_str("code.max_file_kb", "5").is_err());
        assert!(
            store
                .set_setting_value("code.enabled", json!("yes"))
                .is_err()
        );
        assert!(store.set_setting_str("no.such.key", "true").is_err());
        store.reset_setting("code.auto_index").unwrap();
        assert!(store.setting_bool("code.auto_index"));
        let list = store.list_settings().unwrap();
        assert!(
            list.iter()
                .any(|s| s.key == "cache.local_prewarm" && s.value == json!(true))
        );
    }
}

/// One diagnostic finding from [`Store::project_health`]. Codes come from a
/// closed set so callers (MCP/CLI/tests) can match without parsing prose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthIssue {
    pub code: String,
    pub severity: String,
    pub message: String,
}

/// Read-only, bounded project health snapshot used by MCP `settings
/// status|doctor`, CLI `doctor` and `settings status|doctor`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectHealth {
    pub project_id: String,
    pub root: String,
    pub schema_version: i64,
    pub sqlite_integrity: String,
    pub workspace_exists: bool,
    pub data_dir: String,
    pub data_dir_writable_estimate: bool,
    pub db_bytes: u64,
    pub nodes: i64,
    pub edges: i64,
    pub pending_reviews: i64,
    pub latest_checkpoint: Option<String>,
    pub latest_verification: Option<String>,
    pub code_enabled: bool,
    pub code_indexed_files: i64,
    pub code_symbols: i64,
    pub code_indexed_at: Option<i64>,
    pub code_stale_files: i64,
    pub issues: Vec<HealthIssue>,
}

const HEALTH_STALE_SCAN_CAP: usize = 2_000;

fn health_issue(code: &str, severity: &str, message: impl Into<String>) -> HealthIssue {
    HealthIssue {
        code: code.to_string(),
        severity: severity.to_string(),
        message: message.into(),
    }
}

fn health_hint(code: &str) -> &'static str {
    match code {
        "workspace_missing" => "restore the workspace folder or re-run `cortex init` for it",
        "sqlite_integrity" => "back up the database and investigate before writing more data",
        "data_dir_not_writable" => "check permissions on the Cortex data directory",
        "code_disabled" => {
            "enable code.enabled in Settings (or `cortex settings set code.enabled true`)"
        }
        "code_index_empty" => "run `cortex code index` (or call the MCP code action=index)",
        "code_index_stale" => "run `cortex code index` to refresh changed or missing files",
        "pending_reviews" => "review captures with `cortex review list` and approve/reject them",
        "no_checkpoint" => "create a checkpoint before risky edits (`cortex checkpoint create`)",
        "no_verification" => "record a check result with `cortex verify` or MCP verify",
        _ => "inspect the message and run `cortex doctor`",
    }
}

impl Store {
    /// Count indexed files whose current content no longer matches the stored
    /// sha (missing, symlinked, oversized or changed files count as stale).
    /// Bounded to [`HEALTH_STALE_SCAN_CAP`] files; never writes.
    fn health_stale_code_files(&self, project_id: &str, root: &str) -> Result<i64> {
        let max_bytes = self
            .setting_int("code.max_file_kb")
            .max(1)
            .saturating_mul(1024) as u64;
        let mut stmt = self.conn.prepare(
            "SELECT path, sha, size, mtime FROM code_files WHERE project_id = ?1 ORDER BY path LIMIT ?2",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![project_id, HEALTH_STALE_SCAN_CAP as i64],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    (r.get::<_, i64>(2)?, r.get::<_, i64>(3)?),
                ))
            },
        )?;
        let root_path = std::path::Path::new(root);
        let mut stale = 0i64;
        for row in rows {
            let (path, sha, stamp) = row?;
            if root.trim().is_empty() {
                stale += 1;
                continue;
            }
            let full = root_path.join(&path);
            let Ok(meta) = std::fs::symlink_metadata(&full) else {
                stale += 1;
                continue;
            };
            if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > max_bytes {
                stale += 1;
                continue;
            }
            // Same size and time as when indexed: no need to read the file.
            let mtime = crate::code_index::file_mtime_ms(&meta);
            if stamp == (meta.len() as i64, mtime) && crate::code_index::stamp_is_reliable(mtime) {
                continue;
            }
            match std::fs::read(&full) {
                Ok(bytes) => {
                    if crate::ids::full_hash(&bytes) != sha {
                        stale += 1;
                    }
                }
                Err(_) => stale += 1,
            }
        }
        Ok(stale)
    }

    /// Read-only, bounded project health snapshot. No repairs, no writes, no
    /// probe writes (writability is estimated from metadata permissions).
    pub fn project_health(&self, project_id: &str) -> Result<ProjectHealth> {
        let project = self.require_project(project_id)?;
        let root = project.root_path.clone().unwrap_or_default();
        let schema_version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap_or(0);
        let sqlite_integrity: String = match self
            .conn
            .query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))
        {
            Ok(v) => v,
            Err(e) => format!("error: {e}"),
        };
        let workspace_exists = !root.trim().is_empty() && std::path::Path::new(&root).is_dir();
        let data_dir = self.paths.root.display().to_string();
        let data_dir_writable_estimate = std::fs::metadata(&self.paths.root)
            .map(|m| m.is_dir() && !m.permissions().readonly())
            .unwrap_or(false);
        let stats = self.stats(project_id)?;
        let pending_reviews: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM review_items WHERE project_id = ?1 AND state = 'pending'",
                [project_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let latest_checkpoint = self
            .list_checkpoints(project_id, 1)
            .ok()
            .and_then(|list| list.into_iter().next())
            .map(|cp| cp.id);
        let latest_verification = self
            .list_verifications(project_id, 1)
            .ok()
            .and_then(|list| list.into_iter().next())
            .map(|v| {
                let (name, _) = crate::redact::sanitize_untrusted(&v.name);
                format!(
                    "{} {} [{}]",
                    v.result,
                    crate::util::truncate_chars(name.trim(), 80),
                    v.id
                )
            });
        let code_enabled = self.setting_bool("code.enabled");
        let code_indexed_files: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM code_files WHERE project_id = ?1",
                [project_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let code_symbols: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM code_symbols WHERE project_id = ?1",
                [project_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let code_indexed_at: Option<i64> = self
            .conn
            .query_row(
                "SELECT MAX(indexed_at) FROM code_files WHERE project_id = ?1",
                [project_id],
                |r| r.get(0),
            )
            .unwrap_or(None);
        let mut code_stale_files = 0i64;
        let mut stale_scan_error: Option<String> = None;
        if code_enabled && code_indexed_files > 0 {
            match self.health_stale_code_files(project_id, &root) {
                Ok(n) => code_stale_files = n,
                Err(e) => stale_scan_error = Some(crate::util::truncate_chars(&e.to_string(), 160)),
            }
        }

        let mut issues = Vec::new();
        if !workspace_exists {
            issues.push(health_issue(
                "workspace_missing",
                "error",
                format!("workspace root is missing or not a directory: {root}"),
            ));
        }
        if sqlite_integrity != "ok" {
            issues.push(health_issue(
                "sqlite_integrity",
                "error",
                format!("PRAGMA quick_check reported: {sqlite_integrity}"),
            ));
        }
        match self.search_index_gap() {
            Ok(0) => {}
            Ok(gap) => issues.push(health_issue(
                "search_index_gap",
                "error",
                format!("search tables are {gap} row(s) away from the records, so search can miss some; run `cortex optimize`"),
            )),
            Err(e) => issues.push(health_issue(
                "search_index_gap",
                "error",
                format!("search tables could not be checked: {e}"),
            )),
        }
        if !data_dir_writable_estimate {
            issues.push(health_issue(
                "data_dir_not_writable",
                "error",
                format!("data directory is missing or appears read-only: {data_dir}"),
            ));
        }
        if !code_enabled {
            issues.push(health_issue(
                "code_disabled",
                "info",
                "code brain is disabled (code.enabled=false)",
            ));
        }
        if code_enabled && code_indexed_files == 0 {
            issues.push(health_issue(
                "code_index_empty",
                "info",
                "code index has no indexed files",
            ));
        }
        if let Some(err) = &stale_scan_error {
            issues.push(health_issue(
                "code_index_stale",
                "warn",
                format!("stale-file scan was incomplete: {err}"),
            ));
        } else if code_stale_files > 0 {
            issues.push(health_issue(
                "code_index_stale",
                "warn",
                format!("{code_stale_files} indexed file(s) are missing or changed"),
            ));
        }
        if code_enabled && code_indexed_files > HEALTH_STALE_SCAN_CAP as i64 {
            issues.push(health_issue(
                "code_index_partly_checked",
                "info",
                format!("only the first {HEALTH_STALE_SCAN_CAP} of {code_indexed_files} indexed files were checked for changes"),
            ));
        }
        if pending_reviews > 0 {
            issues.push(health_issue(
                "pending_reviews",
                "info",
                format!("{pending_reviews} capture(s) are pending review"),
            ));
        }
        if latest_checkpoint.is_none() {
            issues.push(health_issue(
                "no_checkpoint",
                "info",
                "no workspace checkpoint exists yet",
            ));
        }
        if latest_verification.is_none() {
            issues.push(health_issue(
                "no_verification",
                "info",
                "no verification result has been recorded yet",
            ));
        }

        Ok(ProjectHealth {
            project_id: project.id,
            root,
            schema_version,
            sqlite_integrity,
            workspace_exists,
            data_dir,
            data_dir_writable_estimate,
            db_bytes: stats.db_bytes,
            nodes: stats.total_nodes,
            edges: stats.total_edges,
            pending_reviews,
            latest_checkpoint,
            latest_verification,
            code_enabled,
            code_indexed_files,
            code_symbols,
            code_indexed_at,
            code_stale_files,
            issues,
        })
    }

    /// Compact one-screen health status text (shared by MCP and CLI).
    pub fn settings_status_text(&self, project_id: &str) -> Result<String> {
        let h = self.project_health(project_id)?;
        let mut out = String::new();
        out.push_str("Cortex status\n");
        out.push_str(&format!("project: {} ({})\n", h.project_id, h.root));
        out.push_str(&format!(
            "sqlite: {} (schema v{})\n",
            h.sqlite_integrity, h.schema_version
        ));
        out.push_str(&format!(
            "workspace: exists={} ({})\n",
            h.workspace_exists, h.root
        ));
        out.push_str(&format!(
            "data: writable≈{} db={} bytes ({})\n",
            h.data_dir_writable_estimate, h.db_bytes, h.data_dir
        ));
        out.push_str(&format!(
            "graph: {} nodes, {} edges, {} pending review(s)\n",
            h.nodes, h.edges, h.pending_reviews
        ));
        out.push_str(&format!(
            "latest checkpoint: {}\n",
            h.latest_checkpoint.as_deref().unwrap_or("none")
        ));
        out.push_str(&format!(
            "latest verification: {}\n",
            h.latest_verification.as_deref().unwrap_or("none")
        ));
        out.push_str(&format!(
            "code: {} ({} files, {} symbols, {} stale, indexed_at={})\n",
            if h.code_enabled {
                "enabled"
            } else {
                "disabled"
            },
            h.code_indexed_files,
            h.code_symbols,
            h.code_stale_files,
            h.code_indexed_at
                .map(crate::util::iso_from_ms)
                .unwrap_or_else(|| "never".into())
        ));
        if h.issues.is_empty() {
            out.push_str("issues: none");
        } else {
            out.push_str(&format!(
                "issues: {}",
                h.issues
                    .iter()
                    .map(|i| format!("{}[{}]", i.code, i.severity))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        Ok(out)
    }

    /// Diagnostic health text with coded issues and actionable hints.
    pub fn settings_doctor_text(&self, project_id: &str) -> Result<String> {
        let h = self.project_health(project_id)?;
        let mut out = String::new();
        out.push_str("Cortex settings doctor\n");
        out.push_str(&format!("project: {} ({})\n", h.project_id, h.root));
        out.push_str(&format!("schema version: {}\n", h.schema_version));
        out.push_str(&format!("sqlite integrity: {}\n", h.sqlite_integrity));
        out.push_str(&format!(
            "workspace exists: {} ({})\n",
            h.workspace_exists, h.root
        ));
        out.push_str(&format!(
            "data dir: {} (writable≈{}, db={} bytes)\n",
            h.data_dir, h.data_dir_writable_estimate, h.db_bytes
        ));
        out.push_str(&format!("graph: {} nodes, {} edges\n", h.nodes, h.edges));
        out.push_str(&format!("pending reviews: {}\n", h.pending_reviews));
        out.push_str(&format!(
            "latest checkpoint: {}\n",
            h.latest_checkpoint.as_deref().unwrap_or("none")
        ));
        out.push_str(&format!(
            "latest verification: {}\n",
            h.latest_verification.as_deref().unwrap_or("none")
        ));
        out.push_str(&format!(
            "code: {} ({} files, {} symbols, {} stale, indexed_at={})\n",
            if h.code_enabled {
                "enabled"
            } else {
                "disabled"
            },
            h.code_indexed_files,
            h.code_symbols,
            h.code_stale_files,
            h.code_indexed_at
                .map(crate::util::iso_from_ms)
                .unwrap_or_else(|| "never".into())
        ));
        if h.issues.is_empty() {
            out.push_str("issues: none");
        } else {
            out.push_str("issues:\n");
            for issue in &h.issues {
                out.push_str(&format!(
                    "- [{}] {}: {}\n  hint: {}\n",
                    issue.severity,
                    issue.code,
                    issue.message,
                    health_hint(&issue.code)
                ));
            }
            let len = out.trim_end().len();
            out.truncate(len);
        }
        Ok(out)
    }
}
