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
        "Enable append-only rolling context streams and the roll MCP tool (compact only uncompacted tail chunks, never rewrite earlier compacted blocks).",
        true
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
];

pub fn setting_def(key: &str) -> Option<&'static SettingDef> {
    SETTINGS.iter().find(|s| s.key == key)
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

    pub fn set_setting_value(&self, key: &str, value: Value) -> Result<Value> {
        let def = setting_def(key)
            .ok_or_else(|| CortexError::invalid(format!("unknown setting '{key}'")))?;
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
