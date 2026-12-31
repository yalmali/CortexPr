//! Zero-friction integration with host AI coding tools.
//!
//! OpenCode is the primary target and supports one-command apply (MCP server
//! entry + bundled skill). Claude Code, Cursor and Codex get copy-ready
//! commands/snippets without touching their configs.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use jsonc_parser::ParseOptions;
use jsonc_parser::cst::{CstInputValue, CstRootNode};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::{canonicalize_path, home_dir, user_config_root};
use crate::error::{CortexError, Result};
use crate::util::{now_iso, truncate_chars};

pub const SKILL_MD: &str = include_str!("../../../skills/cortex/SKILL.md");
pub const CORTEX_SKILL_NAME: &str = "cortex";
pub const MCP_SERVER_NAME: &str = "cortex";

/// Managed project instruction block written to `AGENTS.md` and `CLAUDE.md`
/// by `cortex integrate <host> --apply`. Everything outside the markers stays
/// untouched; re-applying replaces only the block (idempotent).
pub const INSTRUCTIONS_START: &str = "<!-- cortex:instructions:start -->";
pub const INSTRUCTIONS_END: &str = "<!-- cortex:instructions:end -->";
pub const PROJECT_INSTRUCTION_FILES: [&str; 2] = ["AGENTS.md", "CLAUDE.md"];
pub const INSTRUCTION_BLOCK_BODY: &str = "## Cortex project memory\n\nStart with one Cortex call: `task` action=start. Its answer already holds the context pack. End with one call: `task` action=finish with `items` (only what a later session cannot see in the code or git: rules the user gave, why a choice was made, dead ends; include `file_path`; leave out what you changed, none is fine) and, if you ran a check, its `name`, `command` and `result`; no separate `remember` or `verify` for the same thing. In long work record findings with `remember` as you go - do not wait to be asked. Never report a check you did not run. Capture is not belief: unverified candidates use `capture:true`; verified needs evidence; never store secrets. Take a `checkpoint` only before risky edits.";

/// Whether an instruction file already carries the managed block.
pub(crate) fn has_instruction_block(path: &Path) -> bool {
    crate::imports::read(path).is_some_and(|text| text.contains(INSTRUCTIONS_START))
}

pub fn managed_instruction_block() -> String {
    format!("{INSTRUCTIONS_START}\n{INSTRUCTION_BLOCK_BODY}\n{INSTRUCTIONS_END}")
}

/// Locate the single managed Cortex block. Refuses dangling, reversed and
/// duplicate markers instead of guessing where the user's text ends.
fn instruction_block_bounds(existing: &str) -> Result<Option<(usize, usize)>> {
    let starts: Vec<usize> = existing
        .match_indices(INSTRUCTIONS_START)
        .map(|(i, _)| i)
        .collect();
    let ends: Vec<usize> = existing
        .match_indices(INSTRUCTIONS_END)
        .map(|(i, _)| i)
        .collect();
    match (starts.len(), ends.len()) {
        (0, 0) => Ok(None),
        (0, _) => Err(CortexError::Config(
            "instruction file has a Cortex end marker without a start marker; fix it manually"
                .into(),
        )),
        (_, 0) => Err(CortexError::Config(
            "instruction file has a Cortex start marker without an end marker; fix it manually"
                .into(),
        )),
        (1, 1) => {
            let start = starts[0];
            let end = ends[0];
            if end < start {
                return Err(CortexError::Config(
                    "instruction file has a Cortex end marker before its start marker; fix it manually"
                        .into(),
                ));
            }
            Ok(Some((start, end + INSTRUCTIONS_END.len())))
        }
        _ => Err(CortexError::Config(
            "instruction file has duplicate Cortex instruction markers; keep exactly one managed block and fix it manually"
                .into(),
        )),
    }
}

/// Insert or refresh the managed Cortex block in a Markdown instruction file.
/// Refuses dangling/duplicate markers instead of guessing where the user's text ends.
pub fn merge_instruction_text(existing: &str, block: &str) -> Result<(bool, String)> {
    if let Some((start, end)) = instruction_block_bounds(existing)? {
        let out = format!("{}{}{}", &existing[..start], block, &existing[end..]);
        return Ok((out != existing, out));
    }
    let trimmed = existing.trim_end();
    let out = if trimmed.is_empty() {
        format!("{block}\n")
    } else {
        format!("{trimmed}\n\n{block}\n")
    };
    Ok((true, out))
}

/// Remove the managed Cortex block, preserving user content. Returns
/// `(changed, text)`; an empty result means the caller may delete the file.
pub fn remove_instruction_text(existing: &str) -> Result<(bool, String)> {
    let Some((start, end)) = instruction_block_bounds(existing)? else {
        return Ok((false, existing.to_string()));
    };
    let before = existing[..start].trim_end_matches(['\n', '\r']);
    let after = existing[end..].trim_start_matches(['\n', '\r']);
    let after_trimmed = after.trim_end_matches(['\n', '\r']);
    let out = match (before.is_empty(), after_trimmed.is_empty()) {
        (true, true) => String::new(),
        (true, false) => format!("{after_trimmed}\n"),
        (false, true) => format!("{before}\n"),
        (false, false) => format!("{before}\n\n{after_trimmed}\n"),
    };
    Ok((true, out))
}

#[derive(Debug, Clone)]
pub struct IntegrationPaths {
    pub config_root: PathBuf,
    pub home: PathBuf,
    pub cortex_home_env: Option<String>,
    pub command: String,
    /// Set when a validated `CORTEX_BIN` override is in effect (surfaced as a
    /// warning in preview and apply).
    pub command_note: Option<String>,
    /// Set when `CORTEX_BIN` was provided but rejected; `integration_apply`
    /// refuses so nothing unvalidated is ever persisted.
    pub command_error: Option<String>,
    /// Canonical project root to bind with `--project-dir` (project-scoped
    /// OpenCode config). `None` keeps the legacy global config behaviour.
    pub project_root: Option<PathBuf>,
}

/// Validate an explicit `CORTEX_BIN` override before it can be persisted into
/// host integration configs. An unvalidated env value written as an MCP entry
/// `command` turns a transient environment hijack (direnv, wrapper scripts)
/// into a durable autostart executed by every future host session. Returns
/// `(command, note, error)`: no override → fallback with no note; valid
/// override → canonical path + warning note; invalid override → fallback +
/// error (apply refuses; the invalid value is never persisted).
pub fn resolve_cortex_bin_override(
    raw: Option<&str>,
    fallback: &str,
) -> (String, Option<String>, Option<String>) {
    let Some(raw) = raw else {
        return (fallback.to_string(), None, None);
    };
    let invalid = |reason: &str| {
        (
            fallback.to_string(),
            None,
            Some(format!(
                "refusing to persist invalid CORTEX_BIN override '{raw}' ({reason}); using '{fallback}' instead — remove the env var or point it at an existing, executable file"
            )),
        )
    };
    let path = Path::new(raw);
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && !m.file_type().is_symlink() => {
            // Note: no file-ownership check — an env hijacker normally runs as
            // the same uid (ownership would not stop it) and std exposes no
            // getuid without a new dependency. Shape checks + canonicalization
            // + an explicit warning are the guard.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if m.permissions().mode() & 0o111 == 0 {
                    return invalid("not executable");
                }
            }
            #[cfg(windows)]
            {
                if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| !e.eq_ignore_ascii_case("exe"))
                    .unwrap_or(true)
                {
                    return invalid("Windows override must point to a .exe file");
                }
            }
        }
        Ok(_) => return invalid("not a regular file (symlink, directory or special file)"),
        Err(e) => return invalid(&format!("cannot stat: {e}")),
    }
    let Ok(canonical) = canonicalize_path(path) else {
        return invalid("cannot canonicalize");
    };
    let shown = canonical.display().to_string();
    (
        shown.clone(),
        Some(format!(
            "CORTEX_BIN override active: persisting {shown} as the MCP command (remove the env var to track the running binary instead)"
        )),
        None,
    )
}

/// Prefer the absolute running CLI binary over a bare `cortex` name that may
/// not be on the host's PATH. GUI binaries look for a sibling `cortex`.
fn resolve_cli_command() -> String {
    if let Ok(exe) = std::env::current_exe() {
        let canonical = canonicalize_path(&exe).unwrap_or(exe);
        let stem = canonical.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if stem.eq_ignore_ascii_case("cortex") {
            return canonical.to_string_lossy().to_string();
        }
        if let Some(dir) = canonical.parent() {
            let sibling = dir.join(if cfg!(windows) {
                "cortex.exe"
            } else {
                "cortex"
            });
            if sibling.is_file() {
                return sibling.to_string_lossy().to_string();
            }
        }
    }
    "cortex".to_string()
}

impl IntegrationPaths {
    pub fn from_env() -> Self {
        let cortex_home_env = std::env::var("CORTEX_HOME")
            .ok()
            .filter(|s| !s.trim().is_empty());
        let raw_override = std::env::var("CORTEX_BIN")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let (command, command_note, command_error) =
            resolve_cortex_bin_override(raw_override.as_deref(), &resolve_cli_command());
        Self {
            config_root: user_config_root(),
            home: home_dir(),
            cortex_home_env,
            command,
            command_note,
            command_error,
            project_root: None,
        }
    }

    pub fn custom(config_root: impl Into<PathBuf>, home: impl Into<PathBuf>) -> Self {
        Self {
            config_root: config_root.into(),
            home: home.into(),
            cortex_home_env: None,
            command: "cortex".to_string(),
            command_note: None,
            command_error: None,
            project_root: None,
        }
    }

    /// MCP command vector used for both the config entry and the self-test.
    pub fn mcp_command_vector(&self) -> Vec<String> {
        let mut cmd = vec![self.command.clone(), "mcp".to_string()];
        if let Some(root) = &self.project_root {
            let canonical = canonicalize_path(root).unwrap_or_else(|_| root.clone());
            cmd.push("--project-dir".to_string());
            cmd.push(canonical.to_string_lossy().to_string());
        }
        cmd
    }

    pub fn mcp_entry(&self) -> serde_json::Value {
        mcp_entry_value_for_project(
            &self.command,
            self.cortex_home_env.as_deref(),
            self.project_root.as_deref(),
        )
    }

    /// Directory that holds OpenCode's global config and skills.
    /// Honours `OPENCODE_CONFIG_DIR` and the parent of an explicit `OPENCODE_CONFIG`.
    pub fn opencode_config_dir(&self) -> PathBuf {
        if let Ok(dir) = std::env::var("OPENCODE_CONFIG_DIR")
            && !dir.trim().is_empty()
        {
            return PathBuf::from(dir);
        }
        if let Ok(file) = std::env::var("OPENCODE_CONFIG")
            && !file.trim().is_empty()
            && let Some(parent) = Path::new(file.trim()).parent()
            && !parent.as_os_str().is_empty()
        {
            return parent.to_path_buf();
        }
        self.config_root.join("opencode")
    }

    /// Resolve the OpenCode config file. An explicit `OPENCODE_CONFIG` wins;
    /// otherwise use `opencode.jsonc` if it exists, then `opencode.json`, and
    /// default to creating `opencode.jsonc` in the config dir.
    pub fn opencode_config(&self) -> PathBuf {
        if let Ok(explicit) = std::env::var("OPENCODE_CONFIG")
            && !explicit.trim().is_empty()
        {
            return PathBuf::from(explicit.trim());
        }
        // Project scope: OpenCode documents <repo>/.opencode/opencode.json(c)
        // and <repo>/opencode.json(c); prefer an existing file, otherwise
        // create .opencode/opencode.jsonc so two repos never share a binding.
        if let Some(root) = &self.project_root {
            let candidates = [
                root.join(".opencode").join("opencode.jsonc"),
                root.join(".opencode").join("opencode.json"),
                root.join("opencode.jsonc"),
                root.join("opencode.json"),
            ];
            if let Some(found) = candidates.iter().find(|p| p.exists()) {
                return found.clone();
            }
            return candidates[0].clone();
        }
        let dir = self.opencode_config_dir();
        let jsonc = dir.join("opencode.jsonc");
        let json = dir.join("opencode.json");
        if jsonc.exists() {
            jsonc
        } else if json.exists() {
            json
        } else {
            jsonc
        }
    }

    pub fn opencode_skill_path(&self) -> PathBuf {
        if let Some(root) = &self.project_root {
            return self.opencode_project_skill_path(root);
        }
        self.opencode_config_dir()
            .join("skills")
            .join(CORTEX_SKILL_NAME)
            .join("SKILL.md")
    }

    pub fn opencode_project_skill_path(&self, project_root: &Path) -> PathBuf {
        project_root
            .join(".opencode")
            .join("skills")
            .join(CORTEX_SKILL_NAME)
            .join("SKILL.md")
    }

    /// Claude Code user config (`~/.claude.json`).
    pub fn claude_config(&self) -> PathBuf {
        self.home.join(".claude.json")
    }

    /// Claude Code bundled skill path (`~/.claude/skills/cortex/SKILL.md`).
    pub fn claude_skill_path(&self) -> PathBuf {
        self.home
            .join(".claude")
            .join("skills")
            .join(CORTEX_SKILL_NAME)
            .join("SKILL.md")
    }

    /// Cursor MCP config: the project's own file when a project is bound.
    /// Cursor runs a server from the user-wide file once for all its windows,
    /// so that server cannot know which project asks.
    pub fn cursor_config(&self) -> PathBuf {
        match &self.project_root {
            Some(root) => root.join(".cursor").join("mcp.json"),
            None => self.cursor_user_config(),
        }
    }

    /// `~/.cursor/mcp.json`, where older versions wrote the entry.
    pub fn cursor_user_config(&self) -> PathBuf {
        self.home.join(".cursor").join("mcp.json")
    }

    fn cursor_user_entry_left(&self) -> bool {
        self.cursor_config() != self.cursor_user_config()
            && read_optional(&self.cursor_user_config())
                .is_some_and(|text| host_json_entry_existed(&text, "Cursor").unwrap_or(false))
    }

    /// Codex CLI config (`~/.codex/config.toml`).
    pub fn codex_config(&self) -> PathBuf {
        self.home.join(".codex").join("config.toml")
    }

    /// Command written into a host's config. Claude Code and Codex start the
    /// server in the folder of the session, so one user-wide entry serves every
    /// project; naming a project there would answer about it everywhere.
    fn host_command_vector(&self, target: &str) -> Vec<String> {
        let mut vector = self.mcp_command_vector();
        if matches!(target, "claude-code" | "codex") {
            vector.truncate(2);
        }
        vector
    }

    /// What the written entry means for the user's other projects.
    fn binding_note(&self, target: &str) -> Option<String> {
        let root = self.project_root.as_ref()?.display();
        Some(match target {
            "cursor" => format!(
                "Bind MCP server to project {root} in the project's own file (binary {}); run the command once in every project{}",
                self.command,
                if self.cursor_user_entry_left() {
                    format!(
                        ". {} still has an older entry that answers about one project everywhere: remove it with `cortex integrate cursor --revoke`, then apply again",
                        self.cursor_user_config().display()
                    )
                } else {
                    String::new()
                }
            ),
            _ => format!(
                "Cortex follows the folder {} is opened in (binary {})",
                if target == "codex" {
                    "Codex"
                } else {
                    "Claude Code"
                },
                self.command
            ),
        })
    }

    /// Standard stdio MCP entry used by Claude Code and Cursor:
    /// `{ command, args, env? }`.
    pub fn stdio_mcp_entry(&self, target: &str) -> serde_json::Value {
        let vector = self.host_command_vector(target);
        let mut entry = serde_json::Map::new();
        entry.insert(
            "command".into(),
            serde_json::Value::String(vector.first().cloned().unwrap_or_default()),
        );
        entry.insert(
            "args".into(),
            serde_json::Value::Array(
                vector
                    .iter()
                    .skip(1)
                    .cloned()
                    .map(serde_json::Value::String)
                    .collect(),
            ),
        );
        if let Some(home) = &self.cortex_home_env {
            entry.insert("env".into(), json!({ "CORTEX_HOME": home }));
        }
        serde_json::Value::Object(entry)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationInfo {
    pub target: String,
    pub name: String,
    pub detected: bool,
    pub config_path: String,
    pub config_exists: bool,
    pub configured: bool,
    pub skill_path: Option<String>,
    pub skill_installed: bool,
    pub can_apply: bool,
    pub instructions: String,
    pub snippet: String,
    pub preview: Option<String>,
    pub apply_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelfTestReport {
    pub ok: bool,
    pub tools: usize,
    pub command: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyOutcome {
    pub target: String,
    pub applied: bool,
    pub config_path: String,
    pub backup_path: Option<String>,
    pub skill_path: Option<String>,
    pub message: String,
    pub changed: bool,
    pub diff_summary: Vec<String>,
    /// Spawned `initialize` + `tools/list` check against the configured command.
    pub self_test: Option<SelfTestReport>,
    /// Explicit opt-in hash-pinned OpenCode plugin install/remove outcome.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<crate::opencode_plugin::PluginInstallOutcome>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationPreview {
    pub target: String,
    pub config_path: String,
    pub config_exists: bool,
    pub already_configured: bool,
    pub skill_path: Option<String>,
    pub skill_installed: bool,
    pub snippet: String,
    pub diff_summary: Vec<String>,
    /// Always empty: a whole config can hold other servers' secrets.
    pub resulting_config: Option<String>,
    /// Unified-ish line preview of changed hunks (OpenCode only, can be truncated).
    pub diff_preview: Option<String>,
    pub backup_will_be_created: bool,
}

/// Build the OpenCode `mcp.servers.cortex` entry. When a project root is
/// given, `--project-dir <canonical root>` binds the MCP process to that
/// repository regardless of the host's working directory. No env-based arg
/// injection (`CORTEX_MCP_ARGS`) is supported.
pub fn mcp_entry_value_for_project(
    command: &str,
    cortex_home_env: Option<&str>,
    project_root: Option<&Path>,
) -> serde_json::Value {
    let mut command_vec = vec![json!(command), json!("mcp")];
    if let Some(root) = project_root {
        let canonical = canonicalize_path(root).unwrap_or_else(|_| root.to_path_buf());
        command_vec.push(json!("--project-dir"));
        command_vec.push(json!(canonical.to_string_lossy().to_string()));
    }
    let mut entry = serde_json::Map::new();
    entry.insert("type".into(), json!("local"));
    entry.insert("command".into(), serde_json::Value::Array(command_vec));
    if let Some(home) = cortex_home_env {
        entry.insert("environment".into(), json!({ "CORTEX_HOME": home }));
    }
    serde_json::Value::Object(entry)
}

fn cst_from_json(v: &serde_json::Value) -> CstInputValue {
    match v {
        serde_json::Value::Null => CstInputValue::Null,
        serde_json::Value::Bool(b) => CstInputValue::Bool(*b),
        serde_json::Value::Number(n) => CstInputValue::Number(n.to_string()),
        serde_json::Value::String(s) => CstInputValue::String(s.clone()),
        serde_json::Value::Array(a) => CstInputValue::Array(a.iter().map(cst_from_json).collect()),
        serde_json::Value::Object(o) => CstInputValue::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), cst_from_json(v)))
                .collect(),
        ),
    }
}

/// Return updated OpenCode config text with `mcp.servers.<server_name>` set.
/// Preserves comments and formatting through a CST edit. Never overwrites an
/// existing entry. Refuses to modify a root that is valid JSONC but not an object.
pub fn merge_opencode_mcp_entry(
    existing: &str,
    server_name: &str,
    entry: &serde_json::Value,
) -> Result<(String, bool)> {
    let name = server_name.trim();
    if name.is_empty()
        || name.len() > 32
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return Err(CortexError::validation(
            "MCP server name must be 1-32 lowercase letters, digits, '-' or '_'",
        ));
    }
    let root = CstRootNode::parse(existing, &ParseOptions::default())
        .map_err(|e| CortexError::Config(format!("cannot parse OpenCode config as JSONC: {e}")))?;
    let root_obj = match root.value() {
        Some(v) => match v.as_object() {
            Some(o) => o,
            None => {
                return Err(CortexError::Config(
                    "OpenCode config root must be a JSON object; refusing to overwrite it".into(),
                ));
            }
        },
        None => root.object_value_or_set(),
    };
    // If an existing "mcp" property is not an object, refuse instead of clobbering it.
    if let Some(prop) = root_obj.get("mcp") {
        let is_obj = prop.value().and_then(|v| v.as_object()).is_some();
        if prop.value().is_some() && !is_obj {
            return Err(CortexError::Config(
                "'mcp' in OpenCode config is not an object; fix it manually".into(),
            ));
        }
    }
    let mcp_obj = root_obj.object_value_or_set("mcp");
    if let Some(prop) = mcp_obj.get("servers") {
        let is_obj = prop.value().and_then(|v| v.as_object()).is_some();
        if prop.value().is_some() && !is_obj {
            return Err(CortexError::Config(
                "'mcp.servers' in OpenCode config is not an object; fix it manually".into(),
            ));
        }
    }
    let servers_obj = mcp_obj.object_value_or_set("servers");
    // Never overwrite a user-customised entry (disabled flag, custom environment,
    // timeouts, ...). If it is already present, merging is a no-op.
    if servers_obj.get(name).is_some() {
        return Ok((existing.to_string(), false));
    }
    servers_obj.append(name, cst_from_json(entry));
    let out = root.to_string();
    // Validate the result parses and contains the entry.
    let check_root = CstRootNode::parse(&out, &ParseOptions::default())
        .map_err(|e| CortexError::Config(format!("internal error: merged config invalid: {e}")))?;
    if !cst_root_has_server(&check_root, name) {
        return Err(CortexError::Config(format!(
            "internal error: merged config is missing mcp.servers.{name}"
        )));
    }
    Ok((out, true))
}

/// Read one existing `mcp.servers.<name>` value from JSONC (comments/trailing
/// commas allowed). Returns None when absent or unparsable as JSON.
pub fn opencode_mcp_entry(existing: &str, server_name: &str) -> Option<serde_json::Value> {
    let root = CstRootNode::parse(existing, &ParseOptions::default()).ok()?;
    let node = root
        .value()?
        .as_object()?
        .get("mcp")?
        .value()?
        .as_object()?
        .get("servers")?
        .value()?
        .as_object()?
        .get(server_name)?
        .value()?
        .to_string();
    serde_json::from_str(&node).ok()
}

/// Remove one `mcp.servers.<name>` entry from OpenCode JSONC, preserving all
/// other content/comments. Returns `(new_text, changed)`.
pub fn remove_opencode_mcp_entry(existing: &str, server_name: &str) -> Result<(String, bool)> {
    let name = server_name.trim();
    if name.is_empty() || name.len() > 32 {
        return Err(CortexError::validation("invalid MCP server name"));
    }
    let root = CstRootNode::parse(existing, &ParseOptions::default())
        .map_err(|e| CortexError::Config(format!("cannot parse OpenCode config as JSONC: {e}")))?;
    let Some(servers_prop) = root
        .value()
        .and_then(|v| v.as_object())
        .and_then(|o| o.get("mcp"))
        .and_then(|p| p.value())
        .and_then(|v| v.as_object())
        .and_then(|m| m.get("servers"))
    else {
        return Ok((existing.to_string(), false));
    };
    let Some(entry) = servers_prop
        .value()
        .and_then(|v| v.as_object())
        .and_then(|o| o.get(name))
    else {
        return Ok((existing.to_string(), false));
    };
    entry.clone().remove();
    let out = root.to_string();
    // Make sure the resulting config still parses as JSONC.
    CstRootNode::parse(&out, &ParseOptions::default()).map_err(|e| {
        CortexError::Config(format!(
            "internal error: removal produced invalid JSONC: {e}"
        ))
    })?;
    Ok((out, true))
}

/// Return updated OpenCode config text with `mcp.servers.cortex` set.
pub fn merge_opencode_config(
    existing: &str,
    command: &str,
    cortex_home_env: Option<&str>,
) -> Result<(String, bool)> {
    merge_opencode_config_for(existing, command, cortex_home_env, None)
}

/// Like `merge_opencode_config` but binds a project root via `--project-dir`.
pub fn merge_opencode_config_for(
    existing: &str,
    command: &str,
    cortex_home_env: Option<&str>,
    project_root: Option<&Path>,
) -> Result<(String, bool)> {
    let entry = mcp_entry_value_for_project(command, cortex_home_env, project_root);
    merge_opencode_mcp_entry(existing, MCP_SERVER_NAME, &entry)
}

fn cst_root_has_server(root: &CstRootNode, name: &str) -> bool {
    root.value()
        .and_then(|v| v.as_object())
        .and_then(|o| o.get("mcp"))
        .and_then(|p| p.value())
        .and_then(|v| v.as_object())
        .and_then(|m| m.get("servers"))
        .and_then(|p| p.value())
        .and_then(|v| v.as_object())
        .and_then(|s| s.get(name))
        .and_then(|p| p.value())
        .is_some()
}

fn cst_root_has_cortex(root: &CstRootNode) -> bool {
    cst_root_has_server(root, MCP_SERVER_NAME)
}

fn opencode_config_configured(text: &str) -> bool {
    match CstRootNode::parse(text, &ParseOptions::default()) {
        Ok(root) => cst_root_has_cortex(&root),
        Err(_) => false,
    }
}

fn read_optional(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

// ---------------------------------------------------------------------------
// Dependency-free JSON/JSONC scanner, comment-preserving merge and removal.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum JsoncValue {
    Object(Vec<JsoncMember>),
    Array(Vec<JsoncNode>),
    String(String),
    Number(String),
    Bool(bool),
    Null,
}

#[derive(Debug, Clone, PartialEq)]
struct JsoncMember {
    key: String,
    key_start: usize,
    value: JsoncNode,
}

#[derive(Debug, Clone, PartialEq)]
struct JsoncNode {
    start: usize,
    end: usize,
    value: JsoncValue,
}

struct JsoncParser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
}

/// Deeper than any real config, and the limit `serde_json` uses. Without one a
/// damaged file overflows the stack and ends the program.
const MAX_CONFIG_DEPTH: usize = 128;

impl<'a> JsoncParser<'a> {
    fn err(&self, msg: impl Into<String>) -> CortexError {
        CortexError::Config(format!(
            "malformed JSONC: {} (at byte {})",
            msg.into(),
            self.pos
        ))
    }

    fn skip_trivia(&mut self) -> Result<()> {
        loop {
            while self.pos < self.bytes.len()
                && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\n' | b'\r')
            {
                self.pos += 1;
            }
            if self.pos + 1 < self.bytes.len()
                && self.bytes[self.pos] == b'/'
                && self.bytes[self.pos + 1] == b'/'
            {
                self.pos += 2;
                while self.pos < self.bytes.len() && self.bytes[self.pos] != b'\n' {
                    self.pos += 1;
                }
                continue;
            }
            if self.pos + 1 < self.bytes.len()
                && self.bytes[self.pos] == b'/'
                && self.bytes[self.pos + 1] == b'*'
            {
                self.pos += 2;
                let mut closed = false;
                while self.pos + 1 < self.bytes.len() {
                    if self.bytes[self.pos] == b'*' && self.bytes[self.pos + 1] == b'/' {
                        self.pos += 2;
                        closed = true;
                        break;
                    }
                    self.pos += 1;
                }
                if !closed {
                    return Err(self.err("unterminated block comment"));
                }
                continue;
            }
            break;
        }
        Ok(())
    }

    fn parse_string(&mut self) -> Result<String> {
        if self.bytes.get(self.pos) != Some(&b'"') {
            return Err(self.err("expected string"));
        }
        let start = self.pos;
        self.pos += 1;
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b'\\' => {
                    self.pos += 1;
                    if self.pos >= self.bytes.len() {
                        return Err(self.err("unterminated string escape"));
                    }
                    self.pos += 1;
                }
                b'"' => {
                    self.pos += 1;
                    let raw = &self.text[start..self.pos];
                    let decoded: String = serde_json::from_str(raw)
                        .map_err(|e| CortexError::Config(format!("malformed JSONC: {e}")))?;
                    return Ok(decoded);
                }
                b'\n' | b'\r' => return Err(self.err("newline in string")),
                _ => self.pos += 1,
            }
        }
        Err(self.err("unterminated string"))
    }

    fn parse_literal(&mut self, word: &str) -> Result<()> {
        if !self.bytes[self.pos..].starts_with(word.as_bytes()) {
            return Err(self.err(format!("expected '{word}'")));
        }
        self.pos += word.len();
        Ok(())
    }

    fn parse_value(&mut self) -> Result<JsoncNode> {
        if self.depth == MAX_CONFIG_DEPTH {
            return Err(self.err("nested too deeply"));
        }
        self.depth += 1;
        let value = self.parse_value_inner();
        self.depth -= 1;
        value
    }

    fn parse_value_inner(&mut self) -> Result<JsoncNode> {
        self.skip_trivia()?;
        let start = self.pos;
        let b = *self
            .bytes
            .get(self.pos)
            .ok_or_else(|| self.err("unexpected end of input"))?;
        let value = match b {
            b'{' => {
                self.pos += 1;
                let mut members: Vec<JsoncMember> = Vec::new();
                self.skip_trivia()?;
                if self.bytes.get(self.pos) == Some(&b'}') {
                    self.pos += 1;
                } else {
                    loop {
                        self.skip_trivia()?;
                        let key_start = self.pos;
                        let key = self.parse_string()?;
                        if members.iter().any(|m| m.key == key) {
                            return Err(CortexError::Config(format!(
                                "malformed JSONC: duplicate key '{key}'"
                            )));
                        }
                        self.skip_trivia()?;
                        if self.bytes.get(self.pos) != Some(&b':') {
                            return Err(self.err("expected ':' after object key"));
                        }
                        self.pos += 1;
                        let value = self.parse_value()?;
                        members.push(JsoncMember {
                            key,
                            key_start,
                            value,
                        });
                        self.skip_trivia()?;
                        match self.bytes.get(self.pos) {
                            Some(b',') => {
                                self.pos += 1;
                                self.skip_trivia()?;
                                if self.bytes.get(self.pos) == Some(&b'}') {
                                    self.pos += 1;
                                    break;
                                }
                            }
                            Some(b'}') => {
                                self.pos += 1;
                                break;
                            }
                            _ => return Err(self.err("expected ',' or '}' in object")),
                        }
                    }
                }
                JsoncValue::Object(members)
            }
            b'[' => {
                self.pos += 1;
                let mut items: Vec<JsoncNode> = Vec::new();
                self.skip_trivia()?;
                if self.bytes.get(self.pos) == Some(&b']') {
                    self.pos += 1;
                } else {
                    loop {
                        let value = self.parse_value()?;
                        items.push(value);
                        self.skip_trivia()?;
                        match self.bytes.get(self.pos) {
                            Some(b',') => {
                                self.pos += 1;
                                self.skip_trivia()?;
                                if self.bytes.get(self.pos) == Some(&b']') {
                                    self.pos += 1;
                                    break;
                                }
                            }
                            Some(b']') => {
                                self.pos += 1;
                                break;
                            }
                            _ => return Err(self.err("expected ',' or ']' in array")),
                        }
                    }
                }
                JsoncValue::Array(items)
            }
            b'"' => JsoncValue::String(self.parse_string()?),
            b't' => {
                self.parse_literal("true")?;
                JsoncValue::Bool(true)
            }
            b'f' => {
                self.parse_literal("false")?;
                JsoncValue::Bool(false)
            }
            b'n' => {
                self.parse_literal("null")?;
                JsoncValue::Null
            }
            b'-' | b'0'..=b'9' => {
                let num_start = self.pos;
                while self.pos < self.bytes.len() {
                    let c = self.bytes[self.pos];
                    if c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.' | b'e' | b'E') {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                let raw = &self.text[num_start..self.pos];
                serde_json::from_str::<serde_json::Value>(raw).map_err(|e| {
                    CortexError::Config(format!("malformed JSONC: invalid number '{raw}': {e}"))
                })?;
                JsoncValue::Number(raw.to_string())
            }
            _ => return Err(self.err(format!("unexpected character '{}'", b as char))),
        };
        Ok(JsoncNode {
            start,
            end: self.pos,
            value,
        })
    }
}

fn parse_jsonc_document(text: &str) -> Result<JsoncNode> {
    let mut parser = JsoncParser {
        text,
        bytes: text.as_bytes(),
        pos: 0,
        depth: 0,
    };
    parser.skip_trivia()?;
    if parser.pos >= parser.bytes.len() {
        return Err(CortexError::Config(
            "malformed JSONC: config is empty; expected a JSON object".into(),
        ));
    }
    let node = parser.parse_value()?;
    parser.skip_trivia()?;
    if parser.pos != parser.bytes.len() {
        return Err(parser.err("trailing content after JSON value"));
    }
    Ok(node)
}

/// The whole document as a value, for tests that compare two versions.
#[cfg(test)]
pub(crate) fn jsonc_value(text: &str) -> Option<serde_json::Value> {
    Some(jsonc_to_value(&parse_jsonc_document(text).ok()?))
}

fn jsonc_to_value(node: &JsoncNode) -> serde_json::Value {
    match &node.value {
        JsoncValue::Object(members) => serde_json::Value::Object(
            members
                .iter()
                .map(|m| (m.key.clone(), jsonc_to_value(&m.value)))
                .collect(),
        ),
        JsoncValue::Array(items) => {
            serde_json::Value::Array(items.iter().map(jsonc_to_value).collect())
        }
        JsoncValue::String(s) => serde_json::Value::String(s.clone()),
        JsoncValue::Number(raw) => serde_json::from_str(raw).unwrap_or(serde_json::Value::Null),
        JsoncValue::Bool(b) => serde_json::Value::Bool(*b),
        JsoncValue::Null => serde_json::Value::Null,
    }
}

fn line_start_of(text: &str, pos: usize) -> usize {
    text[..pos.min(text.len())]
        .rfind('\n')
        .map(|i| i + 1)
        .unwrap_or(0)
}

fn indentation_before(text: &str, pos: usize) -> Option<&str> {
    let start = line_start_of(text, pos);
    let prefix = &text[start..pos.min(text.len())];
    if prefix.chars().all(|c| c == ' ' || c == '\t') {
        Some(prefix)
    } else {
        None
    }
}

fn indent_continuation(text: &str, indent: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
            out.push_str(indent);
        }
        out.push_str(line);
    }
    out
}

fn apply_text_edits(text: &str, mut edits: Vec<(usize, usize, String)>) -> String {
    if edits.is_empty() {
        return text.to_string();
    }
    edits.sort_by_key(|e| e.0);
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for (start, end, replacement) in edits {
        let start = start.min(text.len());
        let end = end.min(text.len()).max(start);
        if start < cursor {
            continue;
        }
        out.push_str(&text[cursor..start]);
        out.push_str(&replacement);
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    out
}

fn jsonc_next_significant_in(
    text: &str,
    mut pos: usize,
    limit: usize,
) -> Result<Option<(usize, u8)>> {
    let bytes = text.as_bytes();
    let limit = limit.min(bytes.len());
    loop {
        while pos < limit && matches!(bytes[pos], b' ' | b'\t' | b'\n' | b'\r') {
            pos += 1;
        }
        if pos + 1 < limit && bytes[pos] == b'/' && bytes[pos + 1] == b'/' {
            pos += 2;
            while pos < limit && bytes[pos] != b'\n' {
                pos += 1;
            }
            continue;
        }
        if pos + 1 < limit && bytes[pos] == b'/' && bytes[pos + 1] == b'*' {
            pos += 2;
            let mut closed = false;
            while pos + 1 < limit {
                if bytes[pos] == b'*' && bytes[pos + 1] == b'/' {
                    pos += 2;
                    closed = true;
                    break;
                }
                pos += 1;
            }
            if !closed {
                return Err(CortexError::Config(
                    "malformed JSONC: unterminated block comment".into(),
                ));
            }
            continue;
        }
        return Ok(if pos < limit {
            Some((pos, bytes[pos]))
        } else {
            None
        });
    }
}

fn jsonc_insert_object_property(
    text: &str,
    obj: &JsoncNode,
    key: &str,
    value: &serde_json::Value,
) -> Result<String> {
    let JsoncValue::Object(members) = &obj.value else {
        return Err(CortexError::Config(
            "internal error: JSONC insertion target is not an object".into(),
        ));
    };
    let closing_brace = obj
        .end
        .checked_sub(1)
        .ok_or_else(|| CortexError::Config("internal error: invalid object span".into()))?;
    let closing_line_start = line_start_of(text, closing_brace);
    let closing_prefix = &text[closing_line_start..closing_brace];
    let closing_own_line =
        closing_line_start > obj.start && closing_prefix.chars().all(|c| c == ' ' || c == '\t');
    let closing_indent = if closing_own_line {
        closing_prefix.to_string()
    } else {
        indentation_before(text, obj.start)
            .map(str::to_string)
            .unwrap_or_default()
    };
    let prop_indent = members
        .first()
        .and_then(|m| indentation_before(text, m.key_start))
        .map(str::to_string)
        .unwrap_or_else(|| format!("{closing_indent}  "));

    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    if let Some(last) = members.last() {
        let next = jsonc_next_significant_in(text, last.value.end, closing_brace)?;
        let has_comma = matches!(next, Some((_, b',')));
        if !has_comma {
            edits.push((last.value.end, last.value.end, ",".to_string()));
        }
    }

    let pretty = serde_json::to_string_pretty(value)?;
    let rendered_value = indent_continuation(&pretty, &prop_indent);
    let rendered_key = serde_json::to_string(key)?;
    let prop_line = format!("{prop_indent}{rendered_key}: {rendered_value}");
    let insertion = if closing_own_line {
        edits.push((
            closing_line_start,
            closing_line_start,
            format!("{prop_line}\n"),
        ));
        String::new()
    } else {
        format!("\n{prop_line}\n{closing_indent}")
    };
    if !insertion.is_empty() {
        edits.push((closing_brace, closing_brace, insertion));
    }
    Ok(apply_text_edits(text, edits))
}

fn jsonc_find_member<'a>(obj: &'a JsoncNode, key: &str) -> Option<&'a JsoncMember> {
    match &obj.value {
        JsoncValue::Object(members) => members.iter().find(|m| m.key == key),
        _ => None,
    }
}

fn jsonc_mcp_entry_value(
    existing: &str,
    container_key: &str,
    server_name: &str,
    label: &str,
) -> Result<Option<serde_json::Value>> {
    let root = parse_jsonc_document(existing)
        .map_err(|e| CortexError::Config(format!("cannot parse {label} config as JSONC: {e}")))?;
    if !matches!(root.value, JsoncValue::Object(_)) {
        return Err(CortexError::Config(format!(
            "{label} config root must be a JSON object; refusing to read it"
        )));
    }
    let Some(container_member) = jsonc_find_member(&root, container_key) else {
        return Ok(None);
    };
    let JsoncValue::Object(_) = &container_member.value.value else {
        return Err(CortexError::Config(format!(
            "'{container_key}' in {label} config is not an object; fix it manually"
        )));
    };
    let Some(entry) = jsonc_find_member(&container_member.value, server_name) else {
        return Ok(None);
    };
    Ok(Some(jsonc_to_value(&entry.value)))
}

/// True when applying `entry` would leave the config as it is. Claude Code's
/// file grows to hundreds of kilobytes, so plain JSON is read by the fast parser.
fn mcp_entry_is_current(text: &str, entry: &serde_json::Value) -> bool {
    let old = match serde_json::from_str::<serde_json::Value>(text) {
        Ok(config) => config
            .get("mcpServers")
            .and_then(|servers| servers.get(MCP_SERVER_NAME))
            .cloned(),
        Err(_) => jsonc_mcp_entry_value(text, "mcpServers", MCP_SERVER_NAME, "MCP")
            .ok()
            .flatten(),
    };
    old.is_some_and(|old| keep_user_keys(&old, entry) == old)
}

fn merge_jsonc_mcp_entry(
    existing: &str,
    container_key: &str,
    server_name: &str,
    entry: &serde_json::Value,
    label: &str,
) -> Result<(String, bool)> {
    let root = parse_jsonc_document(existing)
        .map_err(|e| CortexError::Config(format!("cannot parse {label} config as JSONC: {e}")))?;
    if !matches!(root.value, JsoncValue::Object(_)) {
        return Err(CortexError::Config(format!(
            "{label} config root must be a JSON object; refusing to overwrite it"
        )));
    }
    if let Some(container_member) = jsonc_find_member(&root, container_key) {
        let JsoncValue::Object(container_members) = &container_member.value.value else {
            return Err(CortexError::Config(format!(
                "'{container_key}' in {label} config is not an object; fix it manually"
            )));
        };
        if let Some(existing_entry) = container_members.iter().find(|m| m.key == server_name) {
            let old = jsonc_to_value(&existing_entry.value);
            let entry = &keep_user_keys(&old, entry);
            if old == *entry {
                return Ok((existing.to_string(), false));
            }
            let indent = indentation_before(existing, existing_entry.key_start).unwrap_or_default();
            let pretty = serde_json::to_string_pretty(entry)?;
            let replacement = indent_continuation(&pretty, indent);
            let out = apply_text_edits(
                existing,
                vec![(
                    existing_entry.value.start,
                    existing_entry.value.end,
                    replacement,
                )],
            );
            let check = jsonc_mcp_entry_value(&out, container_key, server_name, label)?
                .ok_or_else(|| {
                    CortexError::Config(format!(
                        "internal error: merged config is missing {container_key}.{server_name}"
                    ))
                })?;
            if check != *entry {
                return Err(CortexError::Config(format!(
                    "internal error: merged {container_key}.{server_name} does not match"
                )));
            }
            return Ok((out, true));
        }
        let out =
            jsonc_insert_object_property(existing, &container_member.value, server_name, entry)?;
        let check =
            jsonc_mcp_entry_value(&out, container_key, server_name, label)?.ok_or_else(|| {
                CortexError::Config(format!(
                    "internal error: merged config is missing {container_key}.{server_name}"
                ))
            })?;
        if check != *entry {
            return Err(CortexError::Config(format!(
                "internal error: merged {container_key}.{server_name} does not match"
            )));
        }
        return Ok((out, true));
    }
    let mut inner = serde_json::Map::new();
    inner.insert(server_name.to_string(), entry.clone());
    let container_value = serde_json::Value::Object(inner);
    let out = jsonc_insert_object_property(existing, &root, container_key, &container_value)?;
    let check =
        jsonc_mcp_entry_value(&out, container_key, server_name, label)?.ok_or_else(|| {
            CortexError::Config(format!(
                "internal error: merged config is missing {container_key}.{server_name}"
            ))
        })?;
    if check != *entry {
        return Err(CortexError::Config(format!(
            "internal error: merged {container_key}.{server_name} does not match"
        )));
    }
    Ok((out, true))
}

fn remove_jsonc_object_member(
    text: &str,
    obj: &JsoncNode,
    members: &[JsoncMember],
    idx: usize,
) -> Result<String> {
    let member = &members[idx];
    let closing_brace = obj
        .end
        .checked_sub(1)
        .ok_or_else(|| CortexError::Config("internal error: invalid object span".into()))?;
    let next = jsonc_next_significant_in(text, member.value.end, closing_brace)?;
    let comma_pos = match next {
        Some((pos, b',')) => Some(pos),
        _ => None,
    };
    let key_line_start = line_start_of(text, member.key_start);
    let key_line_prefix = &text[key_line_start..member.key_start];
    let key_on_own_line = key_line_prefix.chars().all(|c| c == ' ' || c == '\t');
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    if let Some(comma) = comma_pos {
        let prop_start = if key_on_own_line {
            key_line_start
        } else {
            member.key_start
        };
        let mut prop_end = comma + 1;
        if key_on_own_line {
            let rest_start = prop_end;
            let line_end = text[rest_start..]
                .find('\n')
                .map(|i| rest_start + i)
                .unwrap_or(text.len());
            if text[rest_start..line_end].trim().is_empty() {
                prop_end = if line_end < text.len() {
                    line_end + 1
                } else {
                    line_end
                };
            }
        }
        edits.push((prop_start, prop_end, String::new()));
    } else {
        if idx > 0 {
            let prev = &members[idx - 1];
            let prev_next = jsonc_next_significant_in(text, prev.value.end, member.key_start)?;
            if let Some((comma, b',')) = prev_next {
                edits.push((comma, comma + 1, String::new()));
            }
        }
        let value_line_end = text[member.value.end..]
            .find('\n')
            .map(|i| member.value.end + i)
            .unwrap_or(text.len());
        let rest_ws = text[member.value.end..value_line_end].trim().is_empty();
        if key_on_own_line && rest_ws {
            let prop_end = if value_line_end < text.len() {
                value_line_end + 1
            } else {
                value_line_end
            };
            edits.push((key_line_start, prop_end, String::new()));
        } else {
            edits.push((member.key_start, member.value.end, String::new()));
        }
    }
    Ok(apply_text_edits(text, edits))
}

fn remove_jsonc_mcp_entry(
    existing: &str,
    container_key: &str,
    server_name: &str,
    label: &str,
) -> Result<(String, bool)> {
    let root = parse_jsonc_document(existing)
        .map_err(|e| CortexError::Config(format!("cannot parse {label} config as JSONC: {e}")))?;
    if !matches!(root.value, JsoncValue::Object(_)) {
        return Err(CortexError::Config(format!(
            "{label} config root must be a JSON object; refusing to edit it"
        )));
    }
    let Some(container_member) = jsonc_find_member(&root, container_key) else {
        return Ok((existing.to_string(), false));
    };
    let JsoncValue::Object(container_members) = &container_member.value.value else {
        return Err(CortexError::Config(format!(
            "'{container_key}' in {label} config is not an object; fix it manually"
        )));
    };
    let Some(idx) = container_members.iter().position(|m| m.key == server_name) else {
        return Ok((existing.to_string(), false));
    };
    let out =
        remove_jsonc_object_member(existing, &container_member.value, container_members, idx)?;
    // Remove an empty container skeleton if it contains no comments, then leave
    // a clean empty object when nothing else remains.
    let mut out = out;
    let reparsed = parse_jsonc_document(&out)?;
    if let Some(cm) = jsonc_find_member(&reparsed, container_key)
        && let JsoncValue::Object(inner) = &cm.value.value
        && inner.is_empty()
    {
        let inside = &out[cm.value.start + 1..cm.value.end - 1];
        if !inside.contains("//")
            && !inside.contains("/*")
            && let JsoncValue::Object(root_members) = &reparsed.value
        {
            let idx = root_members
                .iter()
                .position(|m| m.key == container_key)
                .unwrap_or(0);
            out = remove_jsonc_object_member(&out, &reparsed, root_members, idx)?;
        }
    }
    let reparsed = parse_jsonc_document(&out)?;
    if let JsoncValue::Object(members) = &reparsed.value
        && members.is_empty()
    {
        let inside = &out[reparsed.start + 1..reparsed.end - 1];
        if !inside.contains("//") && !inside.contains("/*") && inside.trim().is_empty() {
            // Comments around the object stay.
            out = format!("{}{{}}{}", &out[..reparsed.start], &out[reparsed.end..]);
        }
    }
    if jsonc_mcp_entry_value(&out, container_key, server_name, label)?.is_some() {
        return Err(CortexError::Config(format!(
            "internal error: {container_key}.{server_name} still present after removal"
        )));
    }
    Ok((out, true))
}

// ---------------------------------------------------------------------------
// Dependency-free TOML parser/validator and Codex config merge/removal.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum TomlValue {
    String(String),
    Array(Vec<TomlValue>),
    InlineTable(BTreeMap<String, TomlValue>),
    Bool(bool),
    Number(String),
    Other(String),
}

#[derive(Debug, Clone)]
enum TomlStmtKind {
    Table {
        path: Vec<String>,
        array: bool,
    },
    KeyVal {
        table: Vec<String>,
        key: Vec<String>,
        value: TomlValue,
    },
}

#[derive(Debug, Clone)]
struct TomlStmt {
    line_start: usize,
    stmt_end: usize,
    kind: TomlStmtKind,
}

struct TomlParser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> TomlParser<'a> {
    fn err(&self, msg: impl Into<String>) -> CortexError {
        CortexError::Config(format!(
            "malformed TOML: {} (at byte {})",
            msg.into(),
            self.pos
        ))
    }

    fn skip_inline_ws(&mut self) {
        while self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b' ' | b'\t') {
            self.pos += 1;
        }
    }

    fn skip_comment_to_eol(&mut self) {
        if self.bytes.get(self.pos) == Some(&b'#') {
            while self.pos < self.bytes.len() && self.bytes[self.pos] != b'\n' {
                self.pos += 1;
            }
        }
    }

    fn skip_trivia_all(&mut self) -> Result<()> {
        loop {
            while self.pos < self.bytes.len()
                && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\n' | b'\r')
            {
                self.pos += 1;
            }
            if self.bytes.get(self.pos) == Some(&b'#') {
                self.skip_comment_to_eol();
                continue;
            }
            if self.pos + 1 < self.bytes.len()
                && self.bytes[self.pos] == b'/'
                && self.bytes[self.pos + 1] == b'/'
            {
                return Err(self.err("comments must start with '#'"));
            }
            break;
        }
        Ok(())
    }

    fn parse_key_path(&mut self) -> Result<Vec<String>> {
        let mut parts = Vec::new();
        loop {
            self.skip_inline_ws();
            let b = *self
                .bytes
                .get(self.pos)
                .ok_or_else(|| self.err("expected key"))?;
            let part = match b {
                b'"' => self.parse_basic_string(false)?,
                b'\'' => self.parse_literal_string(false)?,
                _ => {
                    let start = self.pos;
                    while self.pos < self.bytes.len()
                        && (self.bytes[self.pos].is_ascii_alphanumeric()
                            || self.bytes[self.pos] == b'_'
                            || self.bytes[self.pos] == b'-')
                    {
                        self.pos += 1;
                    }
                    if self.pos == start {
                        return Err(self.err("invalid key"));
                    }
                    self.text[start..self.pos].to_string()
                }
            };
            parts.push(part);
            let save = self.pos;
            self.skip_inline_ws();
            if self.bytes.get(self.pos) == Some(&b'.') {
                self.pos += 1;
                continue;
            }
            self.pos = save;
            break;
        }
        Ok(parts)
    }

    fn parse_basic_string(&mut self, multiline: bool) -> Result<String> {
        if multiline {
            self.pos += 3;
            if self.bytes.get(self.pos) == Some(&b'\r') {
                self.pos += 1;
            }
            if self.bytes.get(self.pos) == Some(&b'\n') {
                self.pos += 1;
            }
        } else {
            self.pos += 1;
        }
        let mut out = String::new();
        loop {
            if self.pos >= self.bytes.len() {
                return Err(self.err("unterminated string"));
            }
            if multiline && self.bytes[self.pos..].starts_with(b"\"\"\"") {
                self.pos += 3;
                return Ok(out);
            }
            let b = self.bytes[self.pos];
            if !multiline && b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if !multiline && (b == b'\n' || b == b'\r') {
                return Err(self.err("newline in single-line string"));
            }
            if b == b'\\' {
                self.pos += 1;
                let Some(&esc) = self.bytes.get(self.pos) else {
                    return Err(self.err("unterminated escape"));
                };
                if multiline && matches!(esc, b' ' | b'\t' | b'\r' | b'\n') {
                    while self.pos < self.bytes.len()
                        && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n')
                    {
                        self.pos += 1;
                    }
                    continue;
                }
                match esc {
                    b'b' => {
                        out.push('\u{0008}');
                        self.pos += 1;
                    }
                    b't' => {
                        out.push('\t');
                        self.pos += 1;
                    }
                    b'n' => {
                        out.push('\n');
                        self.pos += 1;
                    }
                    b'f' => {
                        out.push('\u{000c}');
                        self.pos += 1;
                    }
                    b'r' => {
                        out.push('\r');
                        self.pos += 1;
                    }
                    b'"' => {
                        out.push('"');
                        self.pos += 1;
                    }
                    b'\\' => {
                        out.push('\\');
                        self.pos += 1;
                    }
                    b'u' | b'U' => {
                        let n = if esc == b'u' { 4 } else { 8 };
                        self.pos += 1;
                        if self.pos + n > self.bytes.len() {
                            return Err(self.err("truncated unicode escape"));
                        }
                        let hex = self
                            .text
                            .get(self.pos..self.pos + n)
                            .filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))
                            .ok_or_else(|| self.err("invalid unicode escape"))?;
                        let code = u32::from_str_radix(hex, 16)
                            .map_err(|_| self.err("invalid unicode escape"))?;
                        let ch = char::from_u32(code)
                            .ok_or_else(|| self.err("invalid unicode scalar"))?;
                        out.push(ch);
                        self.pos += n;
                    }
                    _ => return Err(self.err("invalid escape sequence")),
                }
                continue;
            }
            if b < 0x80 {
                if b < 0x20 && b != b'\t' {
                    return Err(self.err("control character in string"));
                }
                out.push(b as char);
                self.pos += 1;
            } else {
                let ch = self.text[self.pos..]
                    .chars()
                    .next()
                    .ok_or_else(|| self.err("invalid UTF-8"))?;
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
    }

    fn parse_literal_string(&mut self, multiline: bool) -> Result<String> {
        if multiline {
            self.pos += 3;
            if self.bytes.get(self.pos) == Some(&b'\r') {
                self.pos += 1;
            }
            if self.bytes.get(self.pos) == Some(&b'\n') {
                self.pos += 1;
            }
        } else {
            self.pos += 1;
        }
        let start = self.pos;
        loop {
            if self.pos >= self.bytes.len() {
                return Err(self.err("unterminated literal string"));
            }
            if multiline && self.bytes[self.pos..].starts_with(b"'''") {
                let out = self.text[start..self.pos].to_string();
                self.pos += 3;
                return Ok(out);
            }
            let b = self.bytes[self.pos];
            if !multiline && b == b'\'' {
                let out = self.text[start..self.pos].to_string();
                self.pos += 1;
                return Ok(out);
            }
            if !multiline && (b == b'\n' || b == b'\r') {
                return Err(self.err("newline in single-line literal string"));
            }
            self.pos += 1;
        }
    }

    fn parse_array(&mut self) -> Result<TomlValue> {
        self.pos += 1;
        let mut items = Vec::new();
        loop {
            self.skip_trivia_all()?;
            if self.pos >= self.bytes.len() {
                return Err(self.err("unterminated array"));
            }
            if self.bytes[self.pos] == b']' {
                self.pos += 1;
                return Ok(TomlValue::Array(items));
            }
            let value = self.parse_value()?;
            items.push(value);
            self.skip_trivia_all()?;
            match self.bytes.get(self.pos) {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(TomlValue::Array(items));
                }
                _ => return Err(self.err("expected ',' or ']' in array")),
            }
        }
    }

    fn parse_inline_table(&mut self) -> Result<TomlValue> {
        self.pos += 1;
        let mut map = BTreeMap::new();
        loop {
            self.skip_trivia_all()?;
            if self.pos >= self.bytes.len() {
                return Err(self.err("unterminated inline table"));
            }
            if self.bytes[self.pos] == b'}' {
                self.pos += 1;
                return Ok(TomlValue::InlineTable(map));
            }
            let key = self.parse_key_path()?;
            self.skip_inline_ws();
            if self.bytes.get(self.pos) != Some(&b'=') {
                return Err(self.err("expected '=' in inline table"));
            }
            self.pos += 1;
            let value = self.parse_value()?;
            let joined = key.join(".");
            if map.insert(joined.clone(), value).is_some() {
                return Err(self.err(format!("duplicate key '{joined}' in inline table")));
            }
            self.skip_trivia_all()?;
            match self.bytes.get(self.pos) {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(TomlValue::InlineTable(map));
                }
                _ => return Err(self.err("expected ',' or '}' in inline table")),
            }
        }
    }

    fn expect_word(&mut self, word: &str) -> Result<()> {
        if !self.bytes[self.pos..].starts_with(word.as_bytes()) {
            return Err(self.err(format!("expected '{word}'")));
        }
        let after = self.pos + word.len();
        if after < self.bytes.len() {
            let c = self.bytes[after];
            if !(c.is_ascii_whitespace() || matches!(c, b',' | b']' | b'}' | b'#')) {
                return Err(self.err(format!("invalid literal starting with '{word}'")));
            }
        }
        self.pos = after;
        Ok(())
    }

    fn parse_number_or_date(&mut self) -> Result<TomlValue> {
        let start = self.pos;
        while self.pos < self.bytes.len()
            && !matches!(
                self.bytes[self.pos],
                b' ' | b'\t' | b'\r' | b'\n' | b',' | b']' | b'}' | b'#'
            )
        {
            self.pos += 1;
        }
        let token = &self.text[start..self.pos];
        if token.is_empty() {
            return Err(self.err("expected value"));
        }
        let cleaned = token.replace('_', "");
        if matches!(
            cleaned.as_str(),
            "inf" | "+inf" | "-inf" | "nan" | "+nan" | "-nan"
        ) {
            return Ok(TomlValue::Other(token.to_string()));
        }
        if let Some(rest) = cleaned
            .strip_prefix("0x")
            .or_else(|| cleaned.strip_prefix("0X"))
        {
            if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_hexdigit()) {
                return Ok(TomlValue::Number(cleaned));
            }
            return Err(self.err(format!("invalid hex number '{token}'")));
        }
        if let Some(rest) = cleaned
            .strip_prefix("0o")
            .or_else(|| cleaned.strip_prefix("0O"))
        {
            if !rest.is_empty() && rest.chars().all(|c| matches!(c, '0'..='7')) {
                return Ok(TomlValue::Number(cleaned));
            }
            return Err(self.err(format!("invalid octal number '{token}'")));
        }
        if let Some(rest) = cleaned
            .strip_prefix("0b")
            .or_else(|| cleaned.strip_prefix("0B"))
        {
            if !rest.is_empty() && rest.chars().all(|c| c == '0' || c == '1') {
                return Ok(TomlValue::Number(cleaned));
            }
            return Err(self.err(format!("invalid binary number '{token}'")));
        }
        let looks_float = cleaned.contains('.') || cleaned.contains('e') || cleaned.contains('E');
        if looks_float {
            if cleaned.parse::<f64>().is_ok() {
                return Ok(TomlValue::Number(cleaned));
            }
            return Err(self.err(format!("invalid float '{token}'")));
        }
        if cleaned.parse::<i64>().is_ok() || cleaned.parse::<u64>().is_ok() {
            return Ok(TomlValue::Number(cleaned));
        }
        if token.chars().all(|c| {
            c.is_ascii_digit() || matches!(c, '-' | ':' | '.' | 'T' | 't' | 'Z' | 'z' | '+')
        }) && token.chars().any(|c| c.is_ascii_digit())
            && (token.contains('-') || token.contains(':'))
        {
            return Ok(TomlValue::Other(token.to_string()));
        }
        Err(self.err(format!("invalid value '{token}'")))
    }

    fn parse_value(&mut self) -> Result<TomlValue> {
        if self.depth == MAX_CONFIG_DEPTH {
            return Err(self.err("nested too deeply"));
        }
        self.depth += 1;
        let value = self.parse_value_inner();
        self.depth -= 1;
        value
    }

    fn parse_value_inner(&mut self) -> Result<TomlValue> {
        self.skip_inline_ws();
        let b = *self
            .bytes
            .get(self.pos)
            .ok_or_else(|| self.err("expected value"))?;
        match b {
            b'"' => {
                if self.bytes[self.pos..].starts_with(b"\"\"\"") {
                    Ok(TomlValue::String(self.parse_basic_string(true)?))
                } else {
                    Ok(TomlValue::String(self.parse_basic_string(false)?))
                }
            }
            b'\'' => {
                if self.bytes[self.pos..].starts_with(b"'''") {
                    Ok(TomlValue::String(self.parse_literal_string(true)?))
                } else {
                    Ok(TomlValue::String(self.parse_literal_string(false)?))
                }
            }
            b'[' => self.parse_array(),
            b'{' => self.parse_inline_table(),
            b't' => {
                self.expect_word("true")?;
                Ok(TomlValue::Bool(true))
            }
            b'f' => {
                self.expect_word("false")?;
                Ok(TomlValue::Bool(false))
            }
            _ if b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'i' | b'n') => {
                self.parse_number_or_date()
            }
            _ => Err(self.err(format!("unexpected value starting with '{}'", b as char))),
        }
    }
}

fn parse_toml_document(text: &str) -> Result<Vec<TomlStmt>> {
    let mut parser = TomlParser {
        text,
        bytes: text.as_bytes(),
        pos: 0,
        depth: 0,
    };
    let mut stmts = Vec::new();
    let mut current_table: Vec<String> = Vec::new();
    let mut current_table_id = String::new();
    let mut seen_tables: BTreeMap<String, bool> = BTreeMap::new();
    let mut array_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut seen_keys: BTreeMap<(String, String), bool> = BTreeMap::new();
    loop {
        parser.skip_trivia_all()?;
        if parser.pos >= parser.bytes.len() {
            break;
        }
        let line_start = line_start_of(text, parser.pos);
        if parser.bytes[parser.pos] == b'[' {
            let array = parser.pos + 1 < parser.bytes.len() && parser.bytes[parser.pos + 1] == b'[';
            parser.pos += if array { 2 } else { 1 };
            parser.skip_inline_ws();
            let path = parser.parse_key_path()?;
            parser.skip_inline_ws();
            if array {
                if parser.bytes.get(parser.pos) != Some(&b']')
                    || parser.bytes.get(parser.pos + 1) != Some(&b']')
                {
                    return Err(parser.err("expected ']]' to close array-of-tables header"));
                }
                parser.pos += 2;
            } else {
                if parser.bytes.get(parser.pos) != Some(&b']') {
                    return Err(parser.err("expected ']' to close table header"));
                }
                parser.pos += 1;
            }
            parser.skip_inline_ws();
            parser.skip_comment_to_eol();
            if parser.bytes.get(parser.pos) == Some(&b'\r') {
                parser.pos += 1;
            }
            let end = if parser.pos < parser.bytes.len() {
                if parser.bytes[parser.pos] == b'\n' {
                    parser.pos += 1;
                    parser.pos
                } else {
                    return Err(parser.err("unexpected characters after table header"));
                }
            } else {
                parser.pos
            };
            if !array {
                let key = path.join("\u{1}");
                if seen_tables.contains_key(&key) {
                    return Err(CortexError::Config(format!(
                        "malformed TOML: table '{}' is defined more than once",
                        path.join(".")
                    )));
                }
                seen_tables.insert(key, true);
            }
            if array {
                let base = path.join("\u{1}");
                let count = array_counts.entry(base.clone()).or_insert(0);
                *count += 1;
                current_table_id = format!("{base}\u{1}#{count}");
            } else {
                current_table_id = path.join("\u{1}");
            }
            current_table = path.clone();
            stmts.push(TomlStmt {
                line_start,
                stmt_end: end,
                kind: TomlStmtKind::Table { path, array },
            });
        } else {
            let key = parser.parse_key_path()?;
            parser.skip_inline_ws();
            if parser.bytes.get(parser.pos) != Some(&b'=') {
                return Err(parser.err("expected '=' after key"));
            }
            parser.pos += 1;
            parser.skip_inline_ws();
            let value = parser.parse_value()?;
            parser.skip_inline_ws();
            parser.skip_comment_to_eol();
            if parser.bytes.get(parser.pos) == Some(&b'\r') {
                parser.pos += 1;
            }
            let end = if parser.pos < parser.bytes.len() {
                if parser.bytes[parser.pos] == b'\n' {
                    parser.pos += 1;
                    parser.pos
                } else {
                    return Err(parser.err("unexpected characters after value"));
                }
            } else {
                parser.pos
            };
            let key_id = key.join(".");
            if seen_keys
                .insert((current_table_id.clone(), key_id.clone()), true)
                .is_some()
            {
                return Err(CortexError::Config(format!(
                    "malformed TOML: duplicate key '{key_id}'"
                )));
            }
            stmts.push(TomlStmt {
                line_start,
                stmt_end: end,
                kind: TomlStmtKind::KeyVal {
                    table: current_table.clone(),
                    key,
                    value,
                },
            });
        }
    }
    Ok(stmts)
}

fn desired_codex_values(paths: &IntegrationPaths) -> BTreeMap<String, TomlValue> {
    let vector = paths.host_command_vector("codex");
    let mut map = BTreeMap::new();
    map.insert(
        "command".into(),
        TomlValue::String(vector.first().cloned().unwrap_or_default()),
    );
    map.insert(
        "args".into(),
        TomlValue::Array(
            vector
                .iter()
                .skip(1)
                .cloned()
                .map(TomlValue::String)
                .collect(),
        ),
    );
    if let Some(home) = &paths.cortex_home_env {
        let mut env = BTreeMap::new();
        env.insert("CORTEX_HOME".into(), TomlValue::String(home.clone()));
        map.insert("env".into(), TomlValue::InlineTable(env));
    }
    map
}

fn validate_codex_conflicts(stmts: &[TomlStmt]) -> Result<()> {
    for stmt in stmts {
        match &stmt.kind {
            TomlStmtKind::Table { path, array } => {
                if *array
                    && path.first().map(|s| s == "mcp_servers").unwrap_or(false)
                    && (path.len() == 1 || path.get(1).map(|s| s == "cortex").unwrap_or(false))
                {
                    return Err(CortexError::Config(
                        "Codex config defines 'mcp_servers' as an array of tables; refusing to merge [mcp_servers.cortex] — fix it manually".into(),
                    ));
                }
            }
            TomlStmtKind::KeyVal { table, key, .. } => {
                if table.is_empty() && key.first().map(|s| s == "mcp_servers").unwrap_or(false) {
                    return Err(CortexError::Config(
                        "'mcp_servers' in Codex config must be a table, not a key; fix it manually before applying Cortex"
                            .into(),
                    ));
                }
                if table.len() == 1
                    && table[0] == "mcp_servers"
                    && key.first().map(|s| s == "cortex").unwrap_or(false)
                {
                    return Err(CortexError::Config(
                        "'mcp_servers.cortex' in Codex config is defined as a key under [mcp_servers]; remove it (or use a [mcp_servers.cortex] table) before applying Cortex"
                            .into(),
                    ));
                }
            }
        }
    }
    Ok(())
}

fn is_codex_cortex_table(path: &[String]) -> bool {
    path.len() >= 2 && path[0] == "mcp_servers" && path[1] == "cortex"
}

/// The entry Cortex writes, with what the user added to the old one: a switch,
/// a timeout, other environment variables.
fn keep_user_keys(old: &serde_json::Value, entry: &serde_json::Value) -> serde_json::Value {
    // An entry for another transport shares nothing with ours.
    let Some(old) = old.as_object().filter(|o| !o.contains_key("url")) else {
        return entry.clone();
    };
    let mut merged = old.clone();
    let mut env = old
        .get("env")
        .and_then(|e| e.as_object())
        .cloned()
        .unwrap_or_default();
    env.remove("CORTEX_HOME");
    for (key, value) in entry.as_object().into_iter().flatten() {
        if key != "env" {
            merged.insert(key.clone(), value.clone());
        }
    }
    env.extend(entry["env"].as_object().cloned().unwrap_or_default());
    if env.is_empty() {
        merged.remove("env");
    } else {
        merged.insert("env".into(), env.into());
    }
    merged.into()
}

fn codex_cortex_exists(stmts: &[TomlStmt]) -> bool {
    stmts
        .iter()
        .any(|s| matches!(&s.kind, TomlStmtKind::Table { path, .. } if is_codex_cortex_table(path)))
}

fn codex_existing_matches(stmts: &[TomlStmt], expected: &BTreeMap<String, TomlValue>) -> bool {
    let mut main_header = false;
    for stmt in stmts {
        match &stmt.kind {
            TomlStmtKind::Table { path, array } => {
                if path.len() == 2 && path[0] == "mcp_servers" && path[1] == "cortex" && !*array {
                    main_header = true;
                }
            }
            TomlStmtKind::KeyVal { .. } => {}
        }
    }
    let (values, env) = codex_managed_values(stmts);
    let home = match expected.get("env") {
        Some(TomlValue::InlineTable(env)) => env.get("CORTEX_HOME"),
        _ => None,
    };
    main_header
        && ["command", "args"]
            .iter()
            .all(|key| values.get(*key) == expected.get(*key))
        && env.get("CORTEX_HOME") == home
}

/// Command and arguments of the Cortex entry, and its environment, which may be
/// written in one line, with dotted keys or as a table of its own.
fn codex_managed_values(
    stmts: &[TomlStmt],
) -> (BTreeMap<String, TomlValue>, BTreeMap<String, TomlValue>) {
    let (mut values, mut env) = (BTreeMap::new(), BTreeMap::new());
    for stmt in stmts {
        let TomlStmtKind::KeyVal {
            table, key, value, ..
        } = &stmt.kind
        else {
            continue;
        };
        if !is_codex_cortex_table(table) {
            continue;
        }
        let path: Vec<&str> = table[2..].iter().chain(key).map(String::as_str).collect();
        match (path.as_slice(), value) {
            (["env"], TomlValue::InlineTable(vars)) => env.extend(vars.clone()),
            (["env", name], _) => {
                env.insert(name.to_string(), value.clone());
            }
            ([name], _) => {
                values.insert(name.to_string(), value.clone());
            }
            _ => {}
        }
    }
    (values, env)
}

/// The Cortex block with the settings the user added to the old one.
fn codex_block_keeping_user_keys(
    existing: &str,
    stmts: &[TomlStmt],
    paths: &IntegrationPaths,
) -> String {
    let (_, mut env) = codex_managed_values(stmts);
    env.remove("CORTEX_HOME");
    if let Some(home) = &paths.cortex_home_env {
        env.insert("CORTEX_HOME".into(), TomlValue::String(home.clone()));
    }
    let mut block = String::new();
    for line in render_codex_cortex_block(paths).lines() {
        if !line.starts_with("env = ") {
            block.push_str(line);
            block.push('\n');
        }
    }
    let vars: Vec<String> = env
        .iter()
        .filter_map(|(name, value)| match value {
            TomlValue::String(value) => {
                Some(format!("{} = {}", toml_key(name), toml_basic_string(value)))
            }
            TomlValue::Bool(value) => Some(format!("{} = {value}", toml_key(name))),
            TomlValue::Number(value) => Some(format!("{} = {value}", toml_key(name))),
            _ => None,
        })
        .collect();
    if !vars.is_empty() {
        block.push_str(&format!("env = {{ {} }}\n", vars.join(", ")));
    }
    for stmt in stmts {
        if let TomlStmtKind::KeyVal { table, key, .. } = &stmt.kind
            && table.len() == 2
            && is_codex_cortex_table(table)
            && !matches!(key[0].as_str(), "command" | "args" | "env")
        {
            block.push_str(existing[stmt.line_start..stmt.stmt_end].trim());
            block.push('\n');
        }
    }
    block
}

fn toml_key(name: &str) -> String {
    let bare = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if !name.is_empty() && name.chars().all(bare) {
        name.to_string()
    } else {
        toml_basic_string(name)
    }
}

fn render_codex_cortex_block(paths: &IntegrationPaths) -> String {
    let vector = paths.host_command_vector("codex");
    let mut out = String::new();
    out.push_str("[mcp_servers.cortex]\n");
    out.push_str(&format!(
        "command = {}\n",
        toml_basic_string(vector.first().map(String::as_str).unwrap_or("cortex"))
    ));
    let args = vector
        .iter()
        .skip(1)
        .map(|a| toml_basic_string(a))
        .collect::<Vec<_>>()
        .join(", ");
    out.push_str(&format!("args = [{args}]\n"));
    if let Some(home) = &paths.cortex_home_env {
        out.push_str(&format!(
            "env = {{ CORTEX_HOME = {} }}\n",
            toml_basic_string(home)
        ));
    }
    out
}

pub(crate) fn merge_codex_config(
    existing: &str,
    paths: &IntegrationPaths,
) -> Result<(String, bool)> {
    let stmts = parse_toml_document(existing)
        .map_err(|e| CortexError::Config(format!("cannot parse Codex config as TOML: {e}")))?;
    validate_codex_conflicts(&stmts)?;
    let expected = desired_codex_values(paths);
    let has_cortex = codex_cortex_exists(&stmts);
    if has_cortex && codex_existing_matches(&stmts, &expected) {
        return Ok((existing.to_string(), false));
    }
    let block = render_codex_cortex_block(paths);
    let out = if !has_cortex {
        if existing.trim().is_empty() {
            block
        } else {
            let mut s = existing.to_string();
            if !s.ends_with('\n') {
                s.push('\n');
            }
            if !s.ends_with("\n\n") {
                s.push('\n');
            }
            s.push_str(&block);
            s
        }
    } else {
        let mut sections: Vec<(usize, usize)> = Vec::new();
        for (i, stmt) in stmts.iter().enumerate() {
            // Other tables below the entry, such as per-tool settings, stay.
            if let TomlStmtKind::Table { path, .. } = &stmt.kind
                && is_codex_cortex_table(path)
                && path.get(2).is_none_or(|name| name == "env")
            {
                let start = stmt.line_start;
                let mut end = stmt.stmt_end;
                for later in &stmts[i + 1..] {
                    match &later.kind {
                        TomlStmtKind::Table { .. } => break,
                        TomlStmtKind::KeyVal { .. } => end = later.stmt_end,
                    }
                }
                sections.push((start, end));
            }
        }
        sections.sort_by_key(|s| s.0);
        let mut edits = Vec::new();
        for (idx, (start, end)) in sections.iter().enumerate() {
            let replacement = if idx == 0 {
                codex_block_keeping_user_keys(existing, &stmts, paths)
            } else {
                String::new()
            };
            edits.push((*start, *end, replacement));
        }
        apply_text_edits(existing, edits)
    };
    let check = parse_toml_document(&out)?;
    validate_codex_conflicts(&check)?;
    if !codex_existing_matches(&check, &expected) {
        return Err(CortexError::Config(
            "internal error: merged Codex config is missing [mcp_servers.cortex]".into(),
        ));
    }
    Ok((out, true))
}

fn remove_codex_cortex(existing: &str) -> Result<(String, bool)> {
    let stmts = parse_toml_document(existing)
        .map_err(|e| CortexError::Config(format!("cannot parse Codex config as TOML: {e}")))?;
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    for (i, stmt) in stmts.iter().enumerate() {
        if let TomlStmtKind::Table { path, .. } = &stmt.kind
            && is_codex_cortex_table(path)
        {
            let start = stmt.line_start;
            let mut end = stmt.stmt_end;
            for later in &stmts[i + 1..] {
                match &later.kind {
                    TomlStmtKind::Table { .. } => break,
                    TomlStmtKind::KeyVal { .. } => end = later.stmt_end,
                }
            }
            edits.push((start, end, String::new()));
        }
    }
    if edits.is_empty() {
        return Ok((existing.to_string(), false));
    }
    let out = apply_text_edits(existing, edits);
    let out = if out.trim().is_empty() {
        String::new()
    } else {
        out
    };
    if !out.trim().is_empty() {
        parse_toml_document(&out)?;
    }
    Ok((out, true))
}

fn codex_configured(text: &str, paths: &IntegrationPaths) -> bool {
    let Ok(stmts) = parse_toml_document(text) else {
        return false;
    };
    if validate_codex_conflicts(&stmts).is_err() {
        return false;
    }
    codex_existing_matches(&stmts, &desired_codex_values(paths))
}

fn opencode_status(paths: &IntegrationPaths) -> (IntegrationInfo, Option<String>) {
    let config_path = paths.opencode_config();
    let exists = config_path.exists();
    let existing = if exists {
        read_optional(&config_path).unwrap_or_default()
    } else {
        String::new()
    };
    let configured = exists && opencode_config_configured(&existing);
    let skill_path = paths.opencode_skill_path();
    let skill_installed = skill_path.exists();
    let entry = paths.mcp_entry();
    let snippet =
        serde_json::to_string_pretty(&json!({ "mcp": { "servers": { "cortex": entry } } }))
            .unwrap_or_default();
    let parent_exists = config_path.parent().map(|p| p.exists()).unwrap_or(false);
    let detected = exists || parent_exists;
    let mut diff_summary = Vec::new();
    if !exists {
        diff_summary.push(format!(
            "Create {} with mcp.servers.cortex",
            config_path.display()
        ));
    } else if !configured {
        diff_summary.push(format!(
            "Add mcp.servers.cortex to {}",
            config_path.display()
        ));
    } else {
        diff_summary.push("mcp.servers.cortex already present (left untouched)".into());
    }
    let skill_current = read_optional(&skill_path)
        .map(|s| s == SKILL_MD)
        .unwrap_or(false);
    if skill_installed && skill_current {
        diff_summary.push(format!(
            "Skill already up to date at {}",
            skill_path.display()
        ));
    } else if skill_installed {
        diff_summary.push(format!("Refresh bundled skill at {}", skill_path.display()));
    } else {
        diff_summary.push(format!("Install bundled skill at {}", skill_path.display()));
    }
    let paths_display = config_path.display().to_string();
    let info = IntegrationInfo {
        target: "opencode".into(),
        name: "OpenCode".into(),
        detected,
        config_path: paths_display.clone(),
        config_exists: exists,
        configured,
        skill_path: Some(skill_path.display().to_string()),
        skill_installed,
        can_apply: true,
        instructions: "Adds the local `cortex` MCP server (Code Mode friendly), the compact `cortex` skill, and managed capture-reminder blocks in the project's AGENTS.md/CLAUDE.md (when a project is bound). Creates backups before editing; comments and other settings are preserved.".into(),
        snippet,
        preview: None,
        apply_hint: Some("One-click apply writes the entry, skill and project instruction blocks (with backups).".into()),
    };
    (info, Some(existing))
}

/// Build a compact line diff preview (before/after) for the config.
pub fn make_diff_preview(before: &str, after: &str, max_lines: usize) -> String {
    if before == after {
        return "(no changes)".into();
    }
    let b = before.lines().collect::<Vec<_>>();
    let a = after.lines().collect::<Vec<_>>();
    // Only what lies between the equal head and tail goes into the table.
    let head = b.iter().zip(&a).take_while(|(x, y)| x == y).count();
    let (b, a) = (&b[head..], &a[head..]);
    let tail = b
        .iter()
        .rev()
        .zip(a.iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (b, a) = (&b[..b.len() - tail], &a[..a.len() - tail]);
    let n = b.len();
    let m = a.len();
    // The table grows with both lengths; two long, wholly different texts
    // would take gigabytes. They are shown as removed and added.
    const MAX_CELLS: usize = 4_000_000;
    let is_small = n.saturating_mul(m) <= MAX_CELLS;
    let mut dp = vec![vec![0u32; if is_small { m + 1 } else { 0 }]; n + 1];
    for i in (0..if is_small { n } else { 0 }).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if b[i] == a[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0usize, 0usize);
    let mut out: Vec<String> = Vec::new();
    while is_small && i < n && j < m {
        if b[i] == a[j] {
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            out.push(format!("- {}", b[i]));
            i += 1;
        } else {
            out.push(format!("+ {}", a[j]));
            j += 1;
        }
    }
    while i < n {
        out.push(format!("- {}", b[i]));
        i += 1;
    }
    while j < m {
        out.push(format!("+ {}", a[j]));
        j += 1;
    }
    if out.is_empty() {
        "(whitespace/formatting only)".into()
    } else if out.len() > max_lines {
        let mut truncated = out.iter().take(max_lines).cloned().collect::<Vec<_>>();
        truncated.push(format!("… {} more changed line(s)", out.len() - max_lines));
        truncated.join("\n")
    } else {
        out.join("\n")
    }
}

fn shell_join(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            if a.chars()
                .any(|c| c.is_whitespace() || "'\"$&;|<>()`\\*?~#!".contains(c))
            {
                format!("'{}'", a.replace('\'', "'\\''"))
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// TOML basic-string literal safe for Windows paths (backslashes, quotes).
fn toml_basic_string(value: &str) -> String {
    serde_json::to_string(value)
        .unwrap_or_else(|_| format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"")))
}

/// PowerShell single-quoted literal (literal backslashes, doubled quotes).
fn powershell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn build_claude_commands(paths: &IntegrationPaths) -> (String, String) {
    let command = paths.command.as_str();
    let command_vector = paths.host_command_vector("claude-code");
    let cli_invocation = shell_join(&command_vector);
    let env_prefix = paths
        .cortex_home_env
        .as_deref()
        .map(|h| format!("CORTEX_HOME={} ", shell_join(&[h.to_string()])))
        .unwrap_or_default();
    let claude_skill = paths.claude_skill_path();
    if cfg!(windows) {
        let env_prefix = paths
            .cortex_home_env
            .as_deref()
            .map(|h| format!("$env:CORTEX_HOME = {}; ", powershell_quote(h)))
            .unwrap_or_default();
        let invocation = command_vector
            .iter()
            .skip(1)
            .map(|a| powershell_quote(a))
            .collect::<Vec<_>>()
            .join(" ");
        let cmd = format!(
            "{env_prefix}claude mcp add --scope user cortex -- {} {invocation}",
            powershell_quote(command)
        );
        let dir = claude_skill
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let skill_cmd = format!(
            "New-Item -ItemType Directory -Force -Path {} | Out-Null; cortex skill export --target claude-code",
            powershell_quote(&dir)
        );
        (cmd, skill_cmd)
    } else {
        let claude_cmd =
            format!("{env_prefix}claude mcp add --scope user cortex -- {cli_invocation}");
        let claude_skill_cmd = format!(
            "mkdir -p {} && cortex skill export --target claude-code",
            shell_join(&[claude_skill
                .parent()
                .map(|p| p.display().to_string())
                .unwrap_or_default()])
        );
        (claude_cmd, claude_skill_cmd)
    }
}

fn json_mcp_snippet(paths: &IntegrationPaths, target: &str) -> String {
    serde_json::to_string_pretty(&json!({
        "mcpServers": {
            "cortex": paths.stdio_mcp_entry(target)
        }
    }))
    .unwrap_or_default()
}

fn other_targets(paths: &IntegrationPaths) -> Vec<IntegrationInfo> {
    // Claude Code
    let claude_cfg = paths.claude_config();
    let claude_dir = paths.home.join(".claude");
    let claude_skill = paths.claude_skill_path();
    let claude_entry = paths.stdio_mcp_entry("claude-code");
    let claude_configured = if claude_cfg.exists() {
        read_optional(&claude_cfg).is_some_and(|t| mcp_entry_is_current(&t, &claude_entry))
    } else {
        false
    };

    // Cursor
    let cursor_cfg = paths.cursor_config();
    let cursor_entry = paths.stdio_mcp_entry("cursor");
    let cursor_configured = if cursor_cfg.exists() {
        read_optional(&cursor_cfg).is_some_and(|t| mcp_entry_is_current(&t, &cursor_entry))
    } else {
        false
    };

    // Codex
    let codex_cfg = paths.codex_config();
    let codex_dir = paths.home.join(".codex");
    let codex_configured = read_optional(&codex_cfg)
        .map(|t| codex_configured(&t, paths))
        .unwrap_or(false);

    let cursor_snippet = json_mcp_snippet(paths, "cursor");
    let codex_snippet = render_codex_cortex_block(paths);
    let (claude_cmd, claude_skill_cmd) = build_claude_commands(paths);

    vec![
        IntegrationInfo {
            target: "claude-code".into(),
            name: "Claude Code".into(),
            detected: claude_dir.exists() || claude_cfg.exists(),
            config_path: claude_cfg.display().to_string(),
            config_exists: claude_cfg.exists(),
            configured: claude_configured,
            skill_path: Some(claude_skill.display().to_string()),
            skill_installed: claude_skill.exists(),
            can_apply: true,
            instructions: format!(
                "One-click apply writes mcpServers.cortex to {}, installs the bundled skill at {}, and updates managed capture-reminder blocks in the project's AGENTS.md/CLAUDE.md (when a project is bound). Manual alternative: run the command below, then create the skill directory if desired: {claude_skill_cmd}",
                claude_cfg.display(),
                claude_skill.display()
            ),
            snippet: claude_cmd.clone(),
            preview: Some("Command (global scope):".into()),
            apply_hint: Some(format!(
                "Or add this JSON to {} under mcpServers:\n{}",
                claude_cfg.display(),
                json_mcp_snippet(paths, "claude-code")
            )),
        },
        IntegrationInfo {
            target: "cursor".into(),
            name: "Cursor".into(),
            detected: cursor_cfg.exists() || paths.home.join(".cursor").exists(),
            config_path: cursor_cfg.display().to_string(),
            config_exists: cursor_cfg.exists(),
            configured: cursor_configured,
            skill_path: None,
            skill_installed: false,
            can_apply: true,
            instructions: format!(
                "One-click apply merges the `cortex` entry under mcpServers in {}, and updates managed capture-reminder blocks in the project's AGENTS.md/CLAUDE.md (when a project is bound). Every project has its own file, so each keeps its own memory.",
                cursor_cfg.display()
            ),
            snippet: cursor_snippet,
            preview: Some("MCP config:".into()),
            apply_hint: Some(format!(
                "One-click apply writes mcpServers.cortex to {} with a backup and updates project AGENTS.md/CLAUDE.md reminder blocks.",
                cursor_cfg.display()
            )),
        },
        IntegrationInfo {
            target: "codex".into(),
            name: "Codex CLI".into(),
            detected: codex_dir.exists(),
            config_path: codex_cfg.display().to_string(),
            config_exists: codex_cfg.exists(),
            configured: codex_configured,
            skill_path: None,
            skill_installed: false,
            can_apply: true,
            instructions: format!(
                "One-click apply merges [mcp_servers.cortex] into {} (Codex supports stdio MCP servers) and updates managed capture-reminder blocks in the project's AGENTS.md/CLAUDE.md (when a project is bound).",
                codex_cfg.display()
            ),
            snippet: codex_snippet,
            preview: Some("TOML config:".into()),
            apply_hint: Some(format!(
                "One-click apply writes [mcp_servers.cortex] to {} with a backup and updates project AGENTS.md/CLAUDE.md reminder blocks.",
                codex_cfg.display()
            )),
        },
    ]
}

pub fn integration_infos(paths: &IntegrationPaths) -> Vec<IntegrationInfo> {
    let (open, _) = opencode_status(paths);
    let mut out = vec![open];
    out.extend(other_targets(paths));
    out
}

/// Snapshot files before a multi-file integration write so an error anywhere
/// in the operation restores every previously touched file (best effort on
/// disk-full rollback, atomic replace for restores). Backups created along the
/// way are harmless and intentionally kept.
struct RollbackFiles {
    entries: Vec<(PathBuf, Option<Vec<u8>>, Option<i64>)>,
    committed: bool,
}

impl RollbackFiles {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            committed: false,
        }
    }

    fn track(&mut self, path: &Path) -> Result<()> {
        if self.entries.iter().any(|(p, _, _)| p == path) {
            return Ok(());
        }
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_file() => {
                let bytes = fs::read(path)?;
                #[cfg(unix)]
                let mode = {
                    use std::os::unix::fs::PermissionsExt;
                    Some((meta.permissions().mode() & 0o777) as i64)
                };
                #[cfg(not(unix))]
                let mode = {
                    let _ = &meta;
                    None
                };
                self.entries.push((path.to_path_buf(), Some(bytes), mode));
            }
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(CortexError::security(format!(
                    "refusing to modify symlink {}",
                    path.display()
                )));
            }
            Ok(_) => {
                return Err(CortexError::Config(format!(
                    "{} exists but is not a regular file",
                    path.display()
                )));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.entries.push((path.to_path_buf(), None, None));
            }
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }

    fn track_instruction_files(&mut self, paths: &IntegrationPaths) -> Result<()> {
        if let Some(root) = &paths.project_root {
            for name in PROJECT_INSTRUCTION_FILES {
                self.track(&root.join(name))?;
            }
        }
        Ok(())
    }

    fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for RollbackFiles {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        for (path, before, mode) in self.entries.iter().rev() {
            match before {
                Some(bytes) => {
                    let _ = crate::config::atomic_replace(path, bytes, *mode);
                }
                None => {
                    let _ = fs::remove_file(path);
                }
            }
        }
    }
}

#[derive(Default)]
struct InstructionPreview {
    notes: Vec<String>,
    changed: bool,
    backup_will_be_created: bool,
}

fn preview_instruction_files(paths: &IntegrationPaths) -> Result<InstructionPreview> {
    let Some(root) = &paths.project_root else {
        return Ok(InstructionPreview::default());
    };
    let block = managed_instruction_block();
    let mut preview = InstructionPreview::default();
    for name in PROJECT_INSTRUCTION_FILES {
        let path = root.join(name);
        refuse_symlink_path(&path, "read")?;
        let current = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => {
                return Err(CortexError::Config(format!(
                    "cannot read {}: {e}",
                    path.display()
                )));
            }
        };
        let (changed, _) = merge_instruction_text(&current, &block)?;
        if !changed {
            preview.notes.push(format!(
                "Cortex instructions already up to date in {}",
                path.display()
            ));
            continue;
        }
        preview.changed = true;
        if !current.trim().is_empty() {
            preview.backup_will_be_created = true;
            preview.notes.push(format!(
                "Update Cortex instructions block in {}",
                path.display()
            ));
        } else {
            preview
                .notes
                .push(format!("Install Cortex instructions in {}", path.display()));
        }
    }
    Ok(preview)
}

/// Validate project instruction targets before any host config is touched so a
/// symlinked file or dangling marker cannot leave a half-applied integration.
fn preflight_instruction_files(paths: &IntegrationPaths, removing: bool) -> Result<()> {
    let Some(root) = &paths.project_root else {
        return Ok(());
    };
    let block = managed_instruction_block();
    for name in PROJECT_INSTRUCTION_FILES {
        let path = root.join(name);
        refuse_symlink_path(&path, if removing { "remove" } else { "write" })?;
        match fs::read_to_string(&path) {
            Ok(current) => {
                if removing {
                    remove_instruction_text(&current)?;
                } else {
                    merge_instruction_text(&current, &block)?;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(CortexError::Config(format!(
                    "cannot read {}: {e}",
                    path.display()
                )));
            }
        }
    }
    Ok(())
}

/// Write (or refresh) the managed block in the project's `AGENTS.md` and
/// `CLAUDE.md` so every coding agent sees the capture reminder, even when its
/// host does not surface MCP server instructions.
fn apply_instruction_files(paths: &IntegrationPaths) -> Result<(bool, Vec<String>)> {
    let Some(root) = &paths.project_root else {
        return Ok((false, Vec::new()));
    };
    let _lock = acquire_lock_file(root, ".cortex-instructions.lock")?;
    // Revalidate every target under the lock before writing anything.
    preflight_instruction_files(paths, false)?;
    let block = managed_instruction_block();
    struct Planned {
        path: PathBuf,
        before: Option<String>,
        after: String,
        had_user_content: bool,
        changed: bool,
        note: String,
    }
    let mut plans = Vec::new();
    for name in PROJECT_INSTRUCTION_FILES {
        let path = root.join(name);
        let before = match fs::read_to_string(&path) {
            Ok(s) => Some(s),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                return Err(CortexError::Config(format!(
                    "cannot read {}: {e}",
                    path.display()
                )));
            }
        };
        let existing_text = before.as_deref().unwrap_or("");
        let had_user_content = before.as_deref().is_some_and(|s| !s.trim().is_empty());
        let (changed, after) = merge_instruction_text(existing_text, &block)?;
        let note = if changed {
            String::new()
        } else {
            format!(
                "Cortex instructions already up to date in {}",
                path.display()
            )
        };
        plans.push(Planned {
            path,
            before,
            after,
            had_user_content,
            changed,
            note,
        });
    }
    let mut rollback = RollbackFiles::new();
    for plan in &plans {
        if plan.changed {
            rollback.track(&plan.path)?;
        }
    }
    let mut changed_any = false;
    let mut notes = Vec::with_capacity(plans.len());
    for plan in plans {
        if !plan.changed {
            notes.push(plan.note);
            continue;
        }
        let existing_text = plan.before.as_deref().unwrap_or("");
        let mut backup_note = String::new();
        if plan.had_user_content {
            let bak = unique_backup_path(&plan.path);
            write_private_atomic(&bak, existing_text.as_bytes())?;
            backup_note = format!(" (backup: {})", bak.display());
        }
        crate::config::atomic_replace(&plan.path, plan.after.as_bytes(), Some(0o644))?;
        changed_any = true;
        notes.push(if plan.had_user_content {
            format!(
                "Updated Cortex instructions block in {}{}",
                plan.path.display(),
                backup_note
            )
        } else {
            format!("Installed Cortex instructions in {}", plan.path.display())
        });
    }
    rollback.commit();
    Ok((changed_any, notes))
}

fn revoke_instruction_files(paths: &IntegrationPaths) -> Result<(bool, Vec<String>)> {
    let Some(root) = &paths.project_root else {
        return Ok((false, Vec::new()));
    };
    let _lock = acquire_lock_file(root, ".cortex-instructions.lock")?;
    preflight_instruction_files(paths, true)?;
    struct Planned {
        path: PathBuf,
        before: String,
        after: String,
        changed: bool,
    }
    let mut plans = Vec::new();
    for name in PROJECT_INSTRUCTION_FILES {
        let path = root.join(name);
        let before = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                return Err(CortexError::Config(format!(
                    "cannot read {}: {e}",
                    path.display()
                )));
            }
        };
        let (changed, after) = remove_instruction_text(&before)?;
        plans.push(Planned {
            path,
            before,
            after,
            changed,
        });
    }
    let mut rollback = RollbackFiles::new();
    for plan in &plans {
        if plan.changed {
            rollback.track(&plan.path)?;
        }
    }
    let mut changed_any = false;
    let mut notes = Vec::new();
    for plan in plans {
        if !plan.changed {
            continue;
        }
        if plan.after.trim().is_empty() {
            fs::remove_file(&plan.path)?;
            notes.push(format!(
                "Removed Cortex instructions file {}",
                plan.path.display()
            ));
        } else {
            let bak = unique_backup_path(&plan.path);
            write_private_atomic(&bak, plan.before.as_bytes())?;
            crate::config::atomic_replace(&plan.path, plan.after.as_bytes(), Some(0o644))?;
            notes.push(format!(
                "Removed Cortex instructions block from {} (backup: {})",
                plan.path.display(),
                bak.display()
            ));
        }
        changed_any = true;
    }
    rollback.commit();
    Ok((changed_any, notes))
}

pub fn integration_preview(paths: &IntegrationPaths, target: &str) -> Result<IntegrationPreview> {
    match normalize_target(target)?.as_str() {
        "opencode" => {
            let config_path = paths.opencode_config();
            refuse_symlink_path(&config_path, "read")?;
            let exists = config_path.exists();
            let before = if exists {
                fs::read_to_string(&config_path).map_err(|e| {
                    CortexError::Config(format!("cannot read {}: {e}", config_path.display()))
                })?
            } else {
                "{\n  \"$schema\": \"https://opencode.ai/config.json\"\n}\n".to_string()
            };
            let (after, changed) = merge_opencode_config_for(
                &before,
                &paths.command,
                paths.cortex_home_env.as_deref(),
                paths.project_root.as_deref(),
            )?;
            let configured = opencode_config_configured(&before);
            let skill_path = paths.opencode_skill_path();
            let skill_installed = skill_path.exists();
            let skill_current = read_optional(&skill_path)
                .map(|s| s == SKILL_MD)
                .unwrap_or(false);
            let mut diff_summary = Vec::new();
            if let Some(root) = &paths.project_root {
                diff_summary.push(format!(
                    "Bind MCP server to project {} with --project-dir (project-scoped config; absolute binary {})",
                    root.display(),
                    paths.command
                ));
            }
            diff_summary.extend(integration_warnings(paths));
            if !exists {
                diff_summary.push(format!("Create {}", config_path.display()));
            }
            if changed {
                diff_summary.push("Add mcp.servers.cortex".into());
            } else if configured {
                diff_summary.push("mcp.servers.cortex already present (left untouched)".into());
            }
            if skill_current {
                diff_summary.push("cortex skill already up to date".into());
            } else if skill_installed {
                diff_summary.push("Refresh cortex skill".into());
            } else {
                diff_summary.push("Install cortex skill".into());
            }
            let instructions = preview_instruction_files(paths)?;
            diff_summary.extend(instructions.notes);
            let preview = if exists {
                Some(make_diff_preview(&before, &after, 60))
            } else {
                Some(format!("+ {}", after.replace('\n', "\n+ ")))
            };
            Ok(IntegrationPreview {
                target: "opencode".into(),
                config_path: config_path.display().to_string(),
                config_exists: exists,
                already_configured: configured && !changed && !instructions.changed,
                skill_path: Some(skill_path.display().to_string()),
                skill_installed,
                snippet: serde_json::to_string_pretty(&json!({
                    "mcp": { "servers": { "cortex": paths.mcp_entry() } }
                }))?,
                diff_summary,
                resulting_config: None,
                diff_preview: preview,
                backup_will_be_created: (exists && changed) || instructions.backup_will_be_created,
            })
        }
        "claude-code" => preview_json_host_target(paths, "claude-code", "Claude Code"),
        "cursor" => preview_json_host_target(paths, "cursor", "Cursor"),
        "codex" => preview_codex_target(paths),
        other => Err(CortexError::NotFound(format!("integration {other}"))),
    }
}

fn normalize_target(target: &str) -> Result<String> {
    match target.trim().to_ascii_lowercase().as_str() {
        "opencode" | "open-code" | "open_code" => Ok("opencode".into()),
        "claude" | "claude-code" | "claude_code" => Ok("claude-code".into()),
        "cursor" => Ok("cursor".into()),
        "codex" | "codex-cli" => Ok("codex".into()),
        other => Err(CortexError::invalid(format!(
            "unknown integration '{other}'; valid: opencode, claude-code, cursor, codex"
        ))),
    }
}

static LOCK_SEQ: AtomicU64 = AtomicU64::new(0);

/// Unique owner marker written into a freshly created lock file.
pub(crate) fn write_lock_token(f: &mut fs::File) -> Result<String> {
    use std::io::Write;
    let token = format!(
        "{}:{}:{}",
        std::process::id(),
        crate::util::now_ms(),
        LOCK_SEQ.fetch_add(1, Ordering::Relaxed)
    );
    writeln!(f, "{token}")?;
    Ok(token)
}

/// A slow holder whose stale lock was replaced must not remove the replacement.
pub(crate) fn remove_own_lock(path: &Path, token: &str) {
    if crate::imports::read(path).is_some_and(|text| text.trim() == token) {
        let _ = fs::remove_file(path);
    }
}

pub struct DirLock {
    path: PathBuf,
    token: String,
}

impl Drop for DirLock {
    fn drop(&mut self) {
        remove_own_lock(&self.path, &self.token);
    }
}

pub fn acquire_lock(dir: &Path) -> Result<DirLock> {
    acquire_lock_file(dir, ".cortex-integrate.lock")
}

fn acquire_lock_file(dir: &Path, name: &str) -> Result<DirLock> {
    fs::create_dir_all(dir)?;
    let path = dir.join(name);
    for attempt in 0..2 {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => match write_lock_token(&mut f) {
                Ok(token) => return Ok(DirLock { path, token }),
                Err(e) => {
                    let _ = fs::remove_file(&path);
                    return Err(e);
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                // A crash can leave a stale lock; clear it after 2 minutes
                // (config merge/revoke operations take milliseconds).
                let stale = fs::symlink_metadata(&path)
                    .ok()
                    .filter(|m| m.file_type().is_file())
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.elapsed().ok())
                    .map(|d| d.as_secs() > 120)
                    .unwrap_or(false);
                if stale && attempt == 0 && clear_stale_lock(&path, 120) {
                    continue;
                }
                return Err(CortexError::Config(
                    "another cortex integrate operation appears to be running for this config; retry shortly"
                        .into(),
                ));
            }
            Err(e) => return Err(e.into()),
        }
    }
    Err(CortexError::Config("could not acquire config lock".into()))
}

/// Remove a lock left by a crash. Another process may have cleared it and made
/// its own lock in the meantime, so the file is moved aside and looked at again
/// before it goes. `false` when the lock turned out to be in use.
pub(crate) fn clear_stale_lock(path: &Path, older_than_secs: u64) -> bool {
    let aside = path.with_extension(format!("stale-{}", std::process::id()));
    if fs::rename(path, &aside).is_err() {
        // Somebody else cleared it first.
        return true;
    }
    let in_use = fs::metadata(&aside)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_none_or(|age| age.as_secs() <= older_than_secs);
    if in_use {
        let _ = fs::rename(&aside, path);
    } else {
        let _ = fs::remove_file(&aside);
    }
    !in_use
}

pub fn refuse_symlink_target(path: &Path, action: &str) -> Result<()> {
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err(CortexError::security(format!(
            "refusing to {action} symlinked path: {}",
            path.display()
        )));
    }
    Ok(())
}

/// Write a file atomically with 0600 permissions on Unix (from the first byte,
/// so there is no world-readable window on the temp file).
pub fn write_private_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| CortexError::Config("invalid target path".into()))?;
    fs::create_dir_all(parent)?;
    crate::config::atomic_replace(path, contents, Some(0o600))
}

pub fn unique_backup_path(config_path: &Path) -> PathBuf {
    let stamp = now_iso().replace([':', '-', 'T', 'Z'], "").replace('.', "");
    let stamp = &stamp[..stamp.len().min(14)];
    let ext = config_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("jsonc");
    let available = |p: &Path| fs::symlink_metadata(p).is_err();
    let base = config_path.with_extension(format!("{ext}.bak-cortex-{stamp}"));
    if available(&base) {
        return base;
    }
    for n in 1..1000 {
        let candidate = config_path.with_extension(format!("{ext}.bak-cortex-{stamp}-{n}"));
        if available(&candidate) {
            return candidate;
        }
    }
    base
}

/// Non-fatal warnings for project binding: binding `$HOME` or applying from a
/// different host cwd is allowed but made explicit.
fn integration_warnings(paths: &IntegrationPaths) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(err) = &paths.command_error {
        out.push(format!("error: {err}"));
    }
    if let Some(note) = &paths.command_note {
        out.push(format!("warning: {note}"));
    }
    let Some(root) = &paths.project_root else {
        return out;
    };
    let root_c = canonicalize_path(root).unwrap_or_else(|_| root.clone());
    if let Ok(home) = canonicalize_path(&paths.home)
        && home == root_c
    {
        out.push(
            "warning: project root is $HOME; a project-scoped config here binds the home directory"
                .into(),
        );
    }
    if let Ok(cwd) = std::env::current_dir() {
        let cwd_c = canonicalize_path(&cwd).unwrap_or(cwd);
        if cwd_c != root_c {
            out.push(format!(
                "warning: host cwd ({}) differs from bound project root ({}); --project-dir binds this repo and the MCP server warns on a mismatched cwd",
                cwd_c.display(),
                root_c.display()
            ));
        }
    }
    out
}

/// Spawn the configured MCP command, send `initialize` + `tools/list`, and
/// verify that Cortex answers and advertises at least its core tools.
pub fn run_mcp_self_test(paths: &IntegrationPaths) -> SelfTestReport {
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;

    let vector = paths.mcp_command_vector();
    let mut cmd = Command::new(&vector[0]);
    crate::config::hide_console_window(&mut cmd);
    cmd.args(&vector[1..]);
    if let Some(home) = &paths.cortex_home_env {
        cmd.env("CORTEX_HOME", home);
    }
    if let Some(root) = &paths.project_root {
        cmd.current_dir(root);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return SelfTestReport {
                ok: false,
                tools: 0,
                command: vector.clone(),
                error: Some(format!("failed to spawn {}: {e}", vector[0])),
            };
        }
    };
    if let Some(mut stdin) = child.stdin.take() {
        let requests = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-11-25\"}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n"
        );
        let _ = stdin.write_all(requests.as_bytes());
    }
    let pipes = (child.stdout.take(), child.stderr.take());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        std::thread::scope(|s| {
            s.spawn(|| pipes.1.map(|mut p| p.read_to_end(&mut stderr)));
            pipes.0.map(|mut p| p.read_to_end(&mut stdout))
        });
        let _ = tx.send((stdout, stderr));
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(12);
    let output = rx.recv_timeout(Duration::from_secs(12)).ok();
    // A program can close its output and stay alive.
    while output.is_some()
        && matches!(child.try_wait(), Ok(None))
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    let output = match output {
        Some(out) if !matches!(child.try_wait(), Ok(None)) => out,
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            return SelfTestReport {
                ok: false,
                tools: 0,
                command: vector.clone(),
                error: Some("self-test timed out after 12s".into()),
            };
        }
    };
    let status = match child.wait() {
        Ok(status) => status,
        Err(e) => {
            return SelfTestReport {
                ok: false,
                tools: 0,
                command: vector.clone(),
                error: Some(format!("self-test I/O error: {e}")),
            };
        }
    };
    let stdout = String::from_utf8_lossy(&output.0);
    let mut init_ok = false;
    let mut tools = 0usize;
    let mut has_context_pack = false;
    for line in stdout.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
            continue;
        };
        match v.get("id").and_then(|i| i.as_u64()) {
            Some(1) => {
                init_ok = v
                    .pointer("/result/serverInfo/name")
                    .and_then(|n| n.as_str())
                    == Some("cortex");
            }
            Some(2) => {
                if let Some(arr) = v.pointer("/result/tools").and_then(|t| t.as_array()) {
                    tools = arr.len();
                    has_context_pack = arr
                        .iter()
                        .any(|t| t.get("name").and_then(|n| n.as_str()) == Some("context_pack"));
                }
            }
            _ => {}
        }
    }
    let ok = status.success() && init_ok && tools > 0 && has_context_pack;
    SelfTestReport {
        ok,
        tools,
        command: vector,
        error: if ok {
            None
        } else {
            let tail = String::from_utf8_lossy(&output.1);
            Some(format!(
                "initialize_ok={init_ok} tools={tools} context_pack={has_context_pack} status={:?} stderr={}",
                status.code(),
                truncate_chars(tail.trim(), 200)
            ))
        },
    }
}

pub(crate) fn refuse_symlink_path(path: &Path, action: &str) -> Result<()> {
    refuse_symlink_target(path, action)?;
    let mut current = path.parent();
    while let Some(dir) = current {
        if dir.as_os_str().is_empty() {
            break;
        }
        if let Ok(meta) = fs::symlink_metadata(dir) {
            if meta.file_type().is_symlink() {
                return Err(CortexError::security(format!(
                    "refusing to {action} path through symlinked directory: {}",
                    dir.display()
                )));
            }
            if !meta.is_dir() {
                break;
            }
        }
        current = dir.parent();
    }
    Ok(())
}

fn write_host_config_update(
    config_path: &Path,
    before: &str,
    after: &str,
    exists: bool,
    config_changed: bool,
) -> Result<Option<PathBuf>> {
    let mut backup = None;
    if exists && config_changed {
        let bak = unique_backup_path(config_path);
        write_private_atomic(&bak, before.as_bytes())?;
        backup = Some(bak);
    }
    if config_changed {
        write_private_atomic(config_path, after.as_bytes())?;
    }
    Ok(backup)
}

fn apply_bundled_skill_if_needed(skill_path: &Path) -> Result<bool> {
    refuse_symlink_path(skill_path, "write")?;
    let current = read_optional(skill_path)
        .map(|s| s == SKILL_MD)
        .unwrap_or(false);
    if current {
        return Ok(false);
    }
    write_private_atomic(skill_path, SKILL_MD.as_bytes())?;
    Ok(true)
}

fn revoke_bundled_skill(skill_path: &Path) -> Result<(bool, bool)> {
    refuse_symlink_path(skill_path, "remove")?;
    if !skill_path.exists() {
        return Ok((false, false));
    }
    match fs::read_to_string(skill_path) {
        Ok(content) if content == SKILL_MD => {
            fs::remove_file(skill_path)?;
            Ok((true, false))
        }
        _ => Ok((false, true)),
    }
}

pub(crate) fn host_json_merge(
    before: &str,
    label: &str,
    entry: &serde_json::Value,
) -> Result<(String, bool)> {
    merge_jsonc_mcp_entry(before, "mcpServers", MCP_SERVER_NAME, entry, label)
}

pub(crate) fn host_json_remove(before: &str, label: &str) -> Result<(String, bool)> {
    remove_jsonc_mcp_entry(before, "mcpServers", MCP_SERVER_NAME, label)
}

pub(crate) fn host_json_entry(before: &str, label: &str) -> Result<Option<serde_json::Value>> {
    jsonc_mcp_entry_value(before, "mcpServers", MCP_SERVER_NAME, label)
}

fn host_json_entry_existed(before: &str, label: &str) -> Result<bool> {
    Ok(host_json_entry(before, label)?.is_some())
}

fn preview_json_host_target(
    paths: &IntegrationPaths,
    target: &str,
    label: &str,
) -> Result<IntegrationPreview> {
    let config_path = match target {
        "claude-code" => paths.claude_config(),
        "cursor" => paths.cursor_config(),
        _ => {
            return Err(CortexError::invalid(format!(
                "not a JSON host target: {target}"
            )));
        }
    };
    refuse_symlink_path(&config_path, "read")?;
    let exists = config_path.exists();
    let before = if exists {
        fs::read_to_string(&config_path).map_err(|e| {
            CortexError::Config(format!("cannot read {}: {e}", config_path.display()))
        })?
    } else {
        "{\n}\n".to_string()
    };
    let entry = paths.stdio_mcp_entry(target);
    let existed_entry = if exists {
        host_json_entry_existed(&before, label)?
    } else {
        false
    };
    let (after, changed) = host_json_merge(&before, label, &entry)?;
    let skill_path = match target {
        "claude-code" => Some(paths.claude_skill_path()),
        _ => None,
    };
    let skill_installed = skill_path.as_ref().map(|p| p.exists()).unwrap_or(false);
    let skill_current = skill_path
        .as_ref()
        .and_then(|p| read_optional(p))
        .map(|s| s == SKILL_MD)
        .unwrap_or(false);
    let mut diff_summary = Vec::new();
    diff_summary.extend(paths.binding_note(target));
    diff_summary.extend(integration_warnings(paths));
    if !exists {
        diff_summary.push(format!("Create {}", config_path.display()));
    }
    if changed {
        if exists && existed_entry {
            diff_summary.push(format!(
                "Update mcpServers.cortex in {}",
                config_path.display()
            ));
        } else {
            diff_summary.push(format!(
                "Add mcpServers.cortex to {}",
                config_path.display()
            ));
        }
    } else {
        diff_summary.push(format!(
            "mcpServers.cortex already present and up to date in {} (left untouched)",
            config_path.display()
        ));
    }
    if let Some(sp) = &skill_path {
        if skill_current {
            diff_summary.push(format!(
                "cortex skill already up to date at {}",
                sp.display()
            ));
        } else if skill_installed {
            diff_summary.push(format!("Refresh cortex skill at {}", sp.display()));
        } else {
            diff_summary.push(format!("Install cortex skill at {}", sp.display()));
        }
    }
    let instructions = preview_instruction_files(paths)?;
    diff_summary.extend(instructions.notes);
    let diff_preview = if exists {
        Some(make_diff_preview(&before, &after, 60))
    } else {
        Some(format!("+ {}", after.replace('\n', "\n+ ")))
    };
    let snippet = match target {
        "claude-code" => build_claude_commands(paths).0,
        _ => json_mcp_snippet(paths, target),
    };
    Ok(IntegrationPreview {
        target: target.into(),
        config_path: config_path.display().to_string(),
        config_exists: exists,
        already_configured: exists && !changed && !instructions.changed,
        skill_path: skill_path.as_ref().map(|p| p.display().to_string()),
        skill_installed,
        snippet,
        diff_summary,
        resulting_config: None,
        diff_preview,
        backup_will_be_created: (exists && changed) || instructions.backup_will_be_created,
    })
}

fn preview_codex_target(paths: &IntegrationPaths) -> Result<IntegrationPreview> {
    let config_path = paths.codex_config();
    refuse_symlink_path(&config_path, "read")?;
    let exists = config_path.exists();
    let before = if exists {
        fs::read_to_string(&config_path).map_err(|e| {
            CortexError::Config(format!("cannot read {}: {e}", config_path.display()))
        })?
    } else {
        String::new()
    };
    let existed_entry = if exists {
        parse_toml_document(&before)
            .map(|stmts| codex_cortex_exists(&stmts))
            .unwrap_or(false)
    } else {
        false
    };
    let (after, changed) = merge_codex_config(&before, paths)?;
    let mut diff_summary = Vec::new();
    diff_summary.extend(paths.binding_note("codex"));
    diff_summary.extend(integration_warnings(paths));
    if !exists {
        diff_summary.push(format!("Create {}", config_path.display()));
    }
    if changed {
        if exists && existed_entry {
            diff_summary.push(format!(
                "Update [mcp_servers.cortex] in {}",
                config_path.display()
            ));
        } else {
            diff_summary.push(format!(
                "Add [mcp_servers.cortex] to {}",
                config_path.display()
            ));
        }
    } else {
        diff_summary.push(format!(
            "[mcp_servers.cortex] already present and up to date in {} (left untouched)",
            config_path.display()
        ));
    }
    let instructions = preview_instruction_files(paths)?;
    diff_summary.extend(instructions.notes);
    let diff_preview = if exists {
        Some(make_diff_preview(&before, &after, 60))
    } else {
        Some(format!("+ {}", after.replace('\n', "\n+ ")))
    };
    Ok(IntegrationPreview {
        target: "codex".into(),
        config_path: config_path.display().to_string(),
        config_exists: exists,
        already_configured: exists && !changed && !instructions.changed,
        skill_path: None,
        skill_installed: false,
        snippet: render_codex_cortex_block(paths),
        diff_summary,
        resulting_config: None,
        diff_preview,
        backup_will_be_created: (exists && changed) || instructions.backup_will_be_created,
    })
}

fn apply_json_host_target(
    paths: &IntegrationPaths,
    target: &str,
    label: &str,
) -> Result<ApplyOutcome> {
    let config_path = match target {
        "claude-code" => paths.claude_config(),
        "cursor" => paths.cursor_config(),
        _ => {
            return Err(CortexError::invalid(format!(
                "not a JSON host target: {target}"
            )));
        }
    };
    let skill_path = match target {
        "claude-code" => Some(paths.claude_skill_path()),
        _ => None,
    };
    refuse_symlink_path(&config_path, "edit")?;
    if let Some(sp) = &skill_path {
        refuse_symlink_path(sp, "write")?;
    }
    let parent = config_path
        .parent()
        .ok_or_else(|| CortexError::Config("invalid config path".into()))?;
    fs::create_dir_all(parent)?;
    let _lock = acquire_lock(parent)?;

    let exists = config_path.exists();
    let before = if exists {
        fs::read_to_string(&config_path).map_err(|e| {
            CortexError::Config(format!("cannot read {}: {e}", config_path.display()))
        })?
    } else {
        "{\n}\n".to_string()
    };
    let entry = paths.stdio_mcp_entry(target);
    let existed_entry = if exists {
        host_json_entry_existed(&before, label)?
    } else {
        false
    };
    let (after, merge_changed) = host_json_merge(&before, label, &entry)?;
    let config_changed = merge_changed || !exists;
    let mut rollback = RollbackFiles::new();
    rollback.track(&config_path)?;
    if let Some(sp) = &skill_path {
        rollback.track(sp)?;
    }
    rollback.track_instruction_files(paths)?;
    let backup_path =
        write_host_config_update(&config_path, &before, &after, exists, config_changed)?;

    let mut skill_written = false;
    if let Some(sp) = &skill_path {
        skill_written = apply_bundled_skill_if_needed(sp)?;
    }
    let (instructions_changed, instruction_notes) = apply_instruction_files(paths)?;

    let mut diff_summary = Vec::new();
    diff_summary.extend(paths.binding_note(target));
    diff_summary.extend(integration_warnings(paths));
    diff_summary.push(if !exists {
        format!("Created {}", config_path.display())
    } else if config_changed {
        if existed_entry {
            format!("Updated mcpServers.cortex in {}", config_path.display())
        } else {
            format!("Added mcpServers.cortex to {}", config_path.display())
        }
    } else {
        format!(
            "No MCP config changes needed in {} (existing entry already up to date)",
            config_path.display()
        )
    });
    if let Some(sp) = &skill_path {
        diff_summary.push(if skill_written {
            format!("Skill written to {}", sp.display())
        } else {
            format!("Skill already up to date at {}", sp.display())
        });
    }
    diff_summary.extend(instruction_notes);
    let self_test = run_mcp_self_test(paths);
    diff_summary.push(if self_test.ok {
        format!(
            "MCP self-test ok: initialize + tools/list returned {} tool(s) using {}",
            self_test.tools,
            self_test.command.join(" ")
        )
    } else {
        format!(
            "warning: MCP self-test failed: {}",
            self_test.error.as_deref().unwrap_or("unknown error")
        )
    });
    let any_change = config_changed || skill_written || instructions_changed;
    let restart_hint = if target == "claude-code" {
        "Restart Claude Code or start a new session to load the MCP server and skill."
    } else {
        "Restart Cursor or reload the MCP server to pick up the change."
    };
    rollback.commit();
    Ok(ApplyOutcome {
        target: target.into(),
        applied: true,
        config_path: config_path.display().to_string(),
        backup_path: backup_path.map(|p| p.display().to_string()),
        skill_path: skill_path.as_ref().map(|p| p.display().to_string()),
        message: if any_change {
            format!("{label} connected to Cortex. {restart_hint}")
        } else {
            format!("{label} is already connected to Cortex; no changes were needed.")
        },
        changed: any_change,
        diff_summary,
        self_test: Some(self_test),
        plugin: None,
    })
}

fn apply_codex_host_target(paths: &IntegrationPaths) -> Result<ApplyOutcome> {
    let config_path = paths.codex_config();
    refuse_symlink_path(&config_path, "edit")?;
    let parent = config_path
        .parent()
        .ok_or_else(|| CortexError::Config("invalid config path".into()))?;
    fs::create_dir_all(parent)?;
    let _lock = acquire_lock(parent)?;

    let exists = config_path.exists();
    let before = if exists {
        fs::read_to_string(&config_path).map_err(|e| {
            CortexError::Config(format!("cannot read {}: {e}", config_path.display()))
        })?
    } else {
        String::new()
    };
    let existed_entry = if exists {
        parse_toml_document(&before)
            .map(|stmts| codex_cortex_exists(&stmts))
            .unwrap_or(false)
    } else {
        false
    };
    let (after, merge_changed) = merge_codex_config(&before, paths)?;
    let config_changed = merge_changed || !exists;
    let mut rollback = RollbackFiles::new();
    rollback.track(&config_path)?;
    rollback.track_instruction_files(paths)?;
    let backup_path =
        write_host_config_update(&config_path, &before, &after, exists, config_changed)?;
    let (instructions_changed, instruction_notes) = apply_instruction_files(paths)?;

    let mut diff_summary = Vec::new();
    diff_summary.extend(paths.binding_note("codex"));
    diff_summary.extend(integration_warnings(paths));
    diff_summary.push(if !exists {
        format!("Created {}", config_path.display())
    } else if config_changed {
        if existed_entry {
            format!("Updated [mcp_servers.cortex] in {}", config_path.display())
        } else {
            format!("Added [mcp_servers.cortex] to {}", config_path.display())
        }
    } else {
        format!(
            "No MCP config changes needed in {} (existing entry already up to date)",
            config_path.display()
        )
    });
    diff_summary.extend(instruction_notes);
    let self_test = run_mcp_self_test(paths);
    diff_summary.push(if self_test.ok {
        format!(
            "MCP self-test ok: initialize + tools/list returned {} tool(s) using {}",
            self_test.tools,
            self_test.command.join(" ")
        )
    } else {
        format!(
            "warning: MCP self-test failed: {}",
            self_test.error.as_deref().unwrap_or("unknown error")
        )
    });
    let any_change = config_changed || instructions_changed;
    rollback.commit();
    Ok(ApplyOutcome {
        target: "codex".into(),
        applied: true,
        config_path: config_path.display().to_string(),
        backup_path: backup_path.map(|p| p.display().to_string()),
        skill_path: None,
        message: if any_change {
            "Codex connected to Cortex. Restart Codex or start a new session to load the MCP server.".into()
        } else {
            "Codex is already connected to Cortex; no changes were needed.".into()
        },
        changed: any_change,
        diff_summary,
        self_test: Some(self_test),
        plugin: None,
    })
}

/// Apply an integration. Auto-apply is implemented for OpenCode, Claude Code,
/// Cursor and Codex: writes a timestamped backup when the config changes,
/// updates only the Cortex entry/table while preserving comments and unrelated
/// content, refuses symlink targets and installs the bundled skill where the
/// host supports it.
pub fn integration_apply(paths: &IntegrationPaths, target: &str) -> Result<ApplyOutcome> {
    if let Some(err) = &paths.command_error {
        // Never persist an MCP command that failed validation.
        return Err(CortexError::security(err.clone()));
    }
    let target_norm = normalize_target(target)?;
    preflight_instruction_files(paths, false)?;
    match target_norm.as_str() {
        "claude-code" => return apply_json_host_target(paths, "claude-code", "Claude Code"),
        "cursor" => return apply_json_host_target(paths, "cursor", "Cursor"),
        "codex" => return apply_codex_host_target(paths),
        _ => {}
    }

    let config_path = paths.opencode_config();
    let exists = config_path.exists();
    refuse_symlink_path(&config_path, "edit")?;
    let skill_path = paths.opencode_skill_path();
    refuse_symlink_path(&skill_path, "write")?;
    let parent = config_path
        .parent()
        .ok_or_else(|| CortexError::Config("invalid config path".into()))?;
    fs::create_dir_all(parent)?;
    let _lock = acquire_lock(parent)?;

    let before = if exists {
        fs::read_to_string(&config_path).map_err(|e| {
            CortexError::Config(format!("cannot read {}: {e}", config_path.display()))
        })?
    } else {
        "{\n  \"$schema\": \"https://opencode.ai/config.json\"\n}\n".to_string()
    };
    let (after, changed) = merge_opencode_config_for(
        &before,
        &paths.command,
        paths.cortex_home_env.as_deref(),
        paths.project_root.as_deref(),
    )?;
    let config_changed = changed || !exists;
    let mut rollback = RollbackFiles::new();
    rollback.track(&config_path)?;
    rollback.track(&skill_path)?;
    rollback.track_instruction_files(paths)?;
    let mut backup_path: Option<PathBuf> = None;
    if exists && config_changed {
        let bak = unique_backup_path(&config_path);
        // Write the backup atomically with 0600 from the already-read bytes;
        // never follow a pre-created symlink at the backup path.
        write_private_atomic(&bak, before.as_bytes())?;
        backup_path = Some(bak);
    }
    if config_changed {
        write_private_atomic(&config_path, after.as_bytes())?;
    }

    // Install/refresh bundled skill only when its content differs.
    let skill_current = read_optional(&skill_path)
        .map(|s| s == SKILL_MD)
        .unwrap_or(false);
    let skill_written = !skill_current;
    if skill_written {
        write_private_atomic(&skill_path, SKILL_MD.as_bytes())?;
    }
    let (instructions_changed, instruction_notes) = apply_instruction_files(paths)?;

    let mut diff_summary = Vec::new();
    if let Some(root) = &paths.project_root {
        diff_summary.push(format!(
            "Bound MCP server to project {} via --project-dir (project-scoped config)",
            root.display()
        ));
    }
    diff_summary.extend(integration_warnings(paths));
    diff_summary.push(if !exists {
        format!("Created {}", config_path.display())
    } else if config_changed {
        format!("Updated mcp.servers.cortex in {}", config_path.display())
    } else {
        format!(
            "No MCP config changes needed in {} (existing entry left untouched)",
            config_path.display()
        )
    });
    diff_summary.push(if skill_written {
        format!("Skill written to {}", skill_path.display())
    } else {
        format!("Skill already up to date at {}", skill_path.display())
    });
    diff_summary.extend(instruction_notes);
    let self_test = run_mcp_self_test(paths);
    diff_summary.push(if self_test.ok {
        format!(
            "MCP self-test ok: initialize + tools/list returned {} tool(s) using {}",
            self_test.tools,
            self_test.command.join(" ")
        )
    } else {
        format!(
            "warning: MCP self-test failed: {}",
            self_test.error.as_deref().unwrap_or("unknown error")
        )
    });
    let any_change = config_changed || skill_written || instructions_changed;
    rollback.commit();
    Ok(ApplyOutcome {
        target: "opencode".into(),
        applied: true,
        config_path: config_path.display().to_string(),
        backup_path: backup_path.map(|p| p.display().to_string()),
        skill_path: Some(skill_path.display().to_string()),
        message: if any_change {
            "OpenCode connected to Cortex. Restart OpenCode or open a new session to load the MCP server and skill.".into()
        } else {
            "OpenCode is already connected to Cortex; no changes were needed.".into()
        },
        changed: any_change,
        diff_summary,
        self_test: Some(self_test),
        plugin: None,
    })
}

/// Remove the Cortex MCP entry + skill from OpenCode config (used by uninstall / tests).
pub fn integration_revoke_opencode(paths: &IntegrationPaths) -> Result<ApplyOutcome> {
    preflight_instruction_files(paths, true)?;
    let config_path = paths.opencode_config();
    refuse_symlink_path(&config_path, "edit")?;
    let skill_path = paths.opencode_skill_path();
    refuse_symlink_path(&skill_path, "remove")?;
    // Hold the host-config lock across config, skill and instruction changes,
    // and only snapshot after acquiring it so a failed lock acquisition can
    // never roll back over a concurrent writer's result.
    let parent = config_path
        .parent()
        .ok_or_else(|| CortexError::Config("invalid config path".into()))?;
    fs::create_dir_all(parent)?;
    let _lock = acquire_lock(parent)?;
    let mut rollback = RollbackFiles::new();
    rollback.track(&config_path)?;
    rollback.track(&skill_path)?;
    rollback.track_instruction_files(paths)?;
    let mut changed = false;
    let mut backup: Option<PathBuf> = None;
    if config_path.exists() {
        let before = fs::read_to_string(&config_path)?;
        let root = CstRootNode::parse(&before, &ParseOptions::default())
            .map_err(|e| CortexError::Config(format!("cannot parse config: {e}")))?;
        if let Some(root_obj) = root.value().and_then(|v| v.as_object())
            && let Some(mcp) = root_obj
                .get("mcp")
                .and_then(|p| p.value())
                .and_then(|v| v.as_object())
            && let Some(servers) = mcp
                .get("servers")
                .and_then(|p| p.value())
                .and_then(|v| v.as_object())
            && let Some(cortex) = servers.get("cortex")
        {
            cortex.remove();
            changed = true;
        }
        if changed {
            let after = root.to_string();
            let bak = unique_backup_path(&config_path);
            write_private_atomic(&bak, before.as_bytes())?;
            write_private_atomic(&config_path, after.as_bytes())?;
            backup = Some(bak);
        }
    }
    let (skill_removed, skill_left) = revoke_bundled_skill(&skill_path)?;
    let (instructions_removed, instruction_notes) = revoke_instruction_files(paths)?;
    let mut diff_summary = vec![format!(
        "config changed: {changed}, skill removed: {skill_removed}"
    )];
    if skill_left {
        diff_summary.push(format!(
            "kept user-modified skill at {}",
            skill_path.display()
        ));
    }
    diff_summary.extend(instruction_notes);
    let any_change = changed || skill_removed || instructions_removed;
    let message = if changed || skill_removed {
        if skill_left {
            format!(
                "Removed Cortex MCP entry from OpenCode (kept user-modified skill at {}).",
                skill_path.display()
            )
        } else {
            "Removed Cortex MCP entry and skill from OpenCode.".into()
        }
    } else if instructions_removed {
        "Removed Cortex project instructions from OpenCode.".into()
    } else if skill_left {
        format!(
            "Cortex is not configured in OpenCode (kept user-modified skill at {}).",
            skill_path.display()
        )
    } else {
        "Cortex is not configured in OpenCode; nothing was removed.".into()
    };
    rollback.commit();
    Ok(ApplyOutcome {
        target: "opencode".into(),
        applied: true,
        config_path: config_path.display().to_string(),
        backup_path: backup.map(|p| p.display().to_string()),
        skill_path: Some(skill_path.display().to_string()),
        message,
        changed: any_change,
        diff_summary,
        self_test: None,
        plugin: None,
    })
}

fn revoke_json_host_target(
    paths: &IntegrationPaths,
    target: &str,
    label: &str,
) -> Result<ApplyOutcome> {
    let config_path = match target {
        "claude-code" => paths.claude_config(),
        "cursor" => paths.cursor_config(),
        _ => {
            return Err(CortexError::invalid(format!(
                "not a JSON host target: {target}"
            )));
        }
    };
    let skill_path = match target {
        "claude-code" => Some(paths.claude_skill_path()),
        _ => None,
    };
    // An entry of an older version may still be in the user-wide file.
    let older =
        (target == "cursor" && paths.cursor_user_entry_left()).then(|| paths.cursor_user_config());
    refuse_symlink_path(&config_path, "edit")?;
    if let Some(older) = &older {
        refuse_symlink_path(older, "edit")?;
    }
    if let Some(sp) = &skill_path {
        refuse_symlink_path(sp, "remove")?;
    }
    let parent = config_path
        .parent()
        .ok_or_else(|| CortexError::Config("invalid config path".into()))?;
    fs::create_dir_all(parent)?;
    let _lock = acquire_lock(parent)?;
    let _older_lock = match older.as_deref().and_then(Path::parent) {
        Some(dir) => Some(acquire_lock(dir)?),
        None => None,
    };
    let mut rollback = RollbackFiles::new();
    rollback.track(&config_path)?;
    if let Some(older) = &older {
        rollback.track(older)?;
    }
    if let Some(sp) = &skill_path {
        rollback.track(sp)?;
    }
    rollback.track_instruction_files(paths)?;
    let mut changed = false;
    let mut backup: Option<PathBuf> = None;
    for file in std::iter::once(&config_path).chain(&older) {
        if !file.exists() {
            continue;
        }
        let before = fs::read_to_string(file)
            .map_err(|e| CortexError::Config(format!("cannot read {}: {e}", file.display())))?;
        let (after, config_changed) =
            remove_jsonc_mcp_entry(&before, "mcpServers", MCP_SERVER_NAME, label)?;
        if config_changed {
            let bak = unique_backup_path(file);
            write_private_atomic(&bak, before.as_bytes())?;
            write_private_atomic(file, after.as_bytes())?;
            backup.get_or_insert(bak);
            changed = true;
        }
    }
    let mut skill_removed = false;
    let mut skill_left = false;
    if let Some(sp) = &skill_path {
        let (removed, left) = revoke_bundled_skill(sp)?;
        skill_removed = removed;
        skill_left = left;
    }
    let (instructions_removed, instruction_notes) = revoke_instruction_files(paths)?;
    let mut diff_summary = vec![format!(
        "config changed: {changed}, skill removed: {skill_removed}"
    )];
    if skill_left && let Some(sp) = &skill_path {
        diff_summary.push(format!("kept user-modified skill at {}", sp.display()));
    }
    diff_summary.extend(instruction_notes);
    let any_change = changed || skill_removed || instructions_removed;
    let message = if changed || skill_removed {
        if skill_left && let Some(sp) = &skill_path {
            format!(
                "Removed Cortex MCP entry from {label} (kept user-modified skill at {}).",
                sp.display()
            )
        } else {
            format!("Removed Cortex MCP entry from {label}.")
        }
    } else if instructions_removed {
        format!("Removed Cortex project instructions from {label}.")
    } else if skill_left && let Some(sp) = &skill_path {
        format!(
            "Cortex is not configured in {label} (kept user-modified skill at {}).",
            sp.display()
        )
    } else {
        format!("Cortex is not configured in {label}; nothing was removed.")
    };
    rollback.commit();
    Ok(ApplyOutcome {
        target: target.into(),
        applied: true,
        config_path: config_path.display().to_string(),
        backup_path: backup.map(|p| p.display().to_string()),
        skill_path: skill_path.as_ref().map(|p| p.display().to_string()),
        message,
        changed: any_change,
        diff_summary,
        self_test: None,
        plugin: None,
    })
}

fn revoke_codex_host_target(paths: &IntegrationPaths) -> Result<ApplyOutcome> {
    let config_path = paths.codex_config();
    refuse_symlink_path(&config_path, "edit")?;
    let parent = config_path
        .parent()
        .ok_or_else(|| CortexError::Config("invalid config path".into()))?;
    fs::create_dir_all(parent)?;
    let _lock = acquire_lock(parent)?;
    let mut rollback = RollbackFiles::new();
    rollback.track(&config_path)?;
    rollback.track_instruction_files(paths)?;
    let mut changed = false;
    let mut backup: Option<PathBuf> = None;
    if config_path.exists() {
        let before = fs::read_to_string(&config_path).map_err(|e| {
            CortexError::Config(format!("cannot read {}: {e}", config_path.display()))
        })?;
        let (after, config_changed) = remove_codex_cortex(&before)?;
        if config_changed {
            let bak = unique_backup_path(&config_path);
            write_private_atomic(&bak, before.as_bytes())?;
            write_private_atomic(&config_path, after.as_bytes())?;
            backup = Some(bak);
            changed = true;
        }
    }
    let (instructions_removed, instruction_notes) = revoke_instruction_files(paths)?;
    let any_change = changed || instructions_removed;
    let mut diff_summary = vec![format!("config changed: {changed}")];
    diff_summary.extend(instruction_notes);
    rollback.commit();
    Ok(ApplyOutcome {
        target: "codex".into(),
        applied: true,
        config_path: config_path.display().to_string(),
        backup_path: backup.map(|p| p.display().to_string()),
        skill_path: None,
        message: if changed {
            "Removed Cortex MCP server from Codex CLI.".into()
        } else if instructions_removed {
            "Removed Cortex project instructions from Codex CLI.".into()
        } else {
            "Cortex is not configured in Codex CLI; nothing was removed.".into()
        },
        changed: any_change,
        diff_summary,
        self_test: None,
        plugin: None,
    })
}

/// Revoke Cortex from a host integration, preserving unrelated config and
/// comments. Removes the bundled skill only when it is still unmodified.
pub fn integration_revoke(paths: &IntegrationPaths, target: &str) -> Result<ApplyOutcome> {
    let target_norm = normalize_target(target)?;
    preflight_instruction_files(paths, true)?;
    match target_norm.as_str() {
        "opencode" => integration_revoke_opencode(paths),
        "claude-code" => revoke_json_host_target(paths, "claude-code", "Claude Code"),
        "cursor" => revoke_json_host_target(paths, "cursor", "Cursor"),
        "codex" => revoke_codex_host_target(paths),
        other => Err(CortexError::NotFound(format!("integration {other}"))),
    }
}

/// Export the bundled skill text for manual installation.
pub fn bundled_skill_md() -> &'static str {
    SKILL_MD
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_current_entry_is_recognised_in_json_and_jsonc() {
        let entry = serde_json::json!({"type": "stdio", "command": "/bin/cortex", "args": ["mcp"]});
        let with = |entry: &serde_json::Value| {
            serde_json::json!({"mcpServers": {"cortex": entry, "x": {}}}).to_string()
        };
        assert!(mcp_entry_is_current(&with(&entry), &entry));
        assert!(mcp_entry_is_current(
            &format!("// note\n{}", with(&entry)),
            &entry
        ));
        let mut other = entry.clone();
        other["command"] = "/old/cortex".into();
        for text in [
            with(&other),
            "{}".into(),
            "{\"mcpServers\": 1}".into(),
            "nonsense".into(),
        ] {
            assert!(!mcp_entry_is_current(&text, &entry), "{text}");
            assert!(
                !mcp_entry_is_current(&format!("// note\n{text}"), &entry),
                "{text}"
            );
            // The same answer as the merge that would be applied.
            let merged = merge_jsonc_mcp_entry(&text, "mcpServers", "cortex", &entry, "t");
            assert!(merged.map_or(true, |(_, changed)| changed), "{text}");
        }
    }

    #[test]
    fn merge_preserves_comments_and_is_idempotent() {
        let before = r#"{
  // keep me
  "model": "foo/bar",
  "mcp": {
    "servers": {
      "headroom": { "type": "local", "command": ["headroom", "mcp", "serve"] }
    }
  }
}
"#;
        let (after, changed) = merge_opencode_config(before, "cortex", None).unwrap();
        assert!(changed);
        assert!(after.contains("// keep me"));
        assert!(after.contains("\"model\": \"foo/bar\""));
        assert!(after.contains("\"headroom\""));
        let entry = opencode_mcp_entry(&after, "cortex").expect("cortex entry");
        assert_eq!(entry["type"], "local");
        assert_eq!(entry["command"], serde_json::json!(["cortex", "mcp"]));
        let (again, changed2) = merge_opencode_config(&after, "cortex", None).unwrap();
        assert!(!changed2, "second merge should be a no-op");
        assert_eq!(after, again);
    }

    #[test]
    fn merge_empty_and_rejects_non_object() {
        let (after, _) = merge_opencode_config("{}", "cortex", None).unwrap();
        assert!(opencode_config_configured(&after));
        assert!(merge_opencode_config("[]", "cortex", None).is_err());
        assert!(merge_opencode_config("{ invalid", "cortex", None).is_err());
    }

    #[test]
    fn detects_existing_json_and_never_overwrites_custom_cortex_entry() {
        let dir = tempfile::tempdir().unwrap();
        let paths = IntegrationPaths::custom(dir.path().join("config"), dir.path().join("home"));
        std::fs::create_dir_all(paths.config_root.join("opencode")).unwrap();
        let json_path = paths.config_root.join("opencode").join("opencode.json");
        let original = "{\n  // keep custom cortex entry\n  \"mcp\": {\n    \"servers\": {\n      \"cortex\": {\n        \"type\": \"local\",\n        \"command\": [\"/custom/bin/cortex\", \"mcp\"],\n        \"disabled\": true,\n        \"environment\": { \"CORTEX_HOME\": \"/custom/data\" }\n      }\n    }\n  }\n}\n";
        std::fs::write(&json_path, original).unwrap();

        // The existing opencode.json is chosen instead of creating opencode.jsonc.
        assert_eq!(paths.opencode_config(), json_path);
        let infos = integration_infos(&paths);
        let open = infos.iter().find(|i| i.target == "opencode").unwrap();
        assert!(open.configured);

        let preview = integration_preview(&paths, "opencode").unwrap();
        assert_eq!(preview.config_path, json_path.display().to_string());
        assert!(!preview.backup_will_be_created);
        // already_configured covers config + instructions; apply still installs the skill.
        assert!(preview.already_configured);
        let outcome = integration_apply(&paths, "opencode").unwrap();
        assert!(outcome.applied);
        assert!(
            outcome.backup_path.is_none(),
            "no config change means no backup"
        );
        assert_eq!(std::fs::read_to_string(&json_path).unwrap(), original);
        assert!(paths.opencode_skill_path().exists());
        assert!(
            !paths
                .config_root
                .join("opencode")
                .join("opencode.jsonc")
                .exists()
        );

        // Applying again is a true no-op (no backup, changed=false).
        let again = integration_apply(&paths, "opencode").unwrap();
        assert!(!again.changed);
        assert!(again.backup_path.is_none());
        assert!(again.message.contains("already connected"));

        // Revoke removes only the cortex entry, leaving the rest of the JSON intact.
        let revoked = integration_revoke_opencode(&paths).unwrap();
        assert!(revoked.changed);
        let after = std::fs::read_to_string(&json_path).unwrap();
        assert!(!after.contains("\"cortex\""));
        assert!(after.contains("// keep custom cortex entry"));
        assert!(!paths.opencode_skill_path().exists());
    }

    #[test]
    fn apply_creates_backup_and_skill() {
        let dir = tempfile::tempdir().unwrap();
        let paths = IntegrationPaths::custom(dir.path().join("config"), dir.path().join("home"));
        std::fs::create_dir_all(paths.config_root.join("opencode")).unwrap();
        std::fs::write(
            paths.opencode_config(),
            "{\n  // user comment\n  \"model\": \"keep/me\"\n}\n",
        )
        .unwrap();
        let outcome = integration_apply(&paths, "opencode").unwrap();
        assert!(outcome.applied);
        assert!(outcome.backup_path.is_some());
        let text = std::fs::read_to_string(paths.opencode_config()).unwrap();
        assert!(text.contains("// user comment"));
        assert!(text.contains("\"cortex\""));
        assert!(paths.opencode_skill_path().exists());
        let infos = integration_infos(&paths);
        let open = infos.iter().find(|i| i.target == "opencode").unwrap();
        assert!(open.configured);
        assert!(open.skill_installed);
    }

    #[cfg(unix)]
    #[test]
    fn cortex_bin_override_validation_matrix() {
        let dir = tempfile::tempdir().unwrap();
        let fb = || "cortex".to_string();

        // Missing path -> refused, fallback kept.
        let (cmd, note, err) =
            resolve_cortex_bin_override(Some("/nonexistent/cortex-evil"), "cortex");
        assert_eq!(cmd, "cortex");
        assert!(note.is_none());
        assert!(err.unwrap().contains("refusing to persist"));

        // Directory -> refused.
        let (cmd, _, err) =
            resolve_cortex_bin_override(Some(&dir.path().display().to_string()), "cortex");
        assert_eq!(cmd, "cortex");
        assert!(err.is_some());

        // Regular but non-executable file -> refused.
        let plain = dir.path().join("plain");
        fs::write(&plain, b"x").unwrap();
        let (_, _, err) = resolve_cortex_bin_override(Some(&plain.display().to_string()), "cortex");
        let err = err.unwrap();
        assert!(err.contains("not executable"), "{err}");

        // Symlink to an executable file -> refused (no indirection for a
        // persisted autostart entry).
        use std::os::unix::fs::PermissionsExt;
        let exec = dir.path().join("exec");
        fs::write(&exec, b"#!/bin/sh\n").unwrap();
        fs::set_permissions(&exec, fs::Permissions::from_mode(0o755)).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&exec, &link).unwrap();
        let (_, _, err) = resolve_cortex_bin_override(Some(&link.display().to_string()), "cortex");
        let err = err.unwrap();
        assert!(err.contains("not a regular file"), "{err}");

        // Valid user-owned executable -> canonical path + explicit note.
        let (cmd, note, err) =
            resolve_cortex_bin_override(Some(&exec.display().to_string()), "cortex");
        assert!(err.is_none(), "{err:?}");
        assert!(note.unwrap().contains("CORTEX_BIN override active"));
        assert_eq!(cmd, exec.canonicalize().unwrap().to_string_lossy());
        assert_eq!(fb(), "cortex");

        // No override at all -> silent fallback, no notes.
        let (cmd, note, err) = resolve_cortex_bin_override(None, "cortex");
        assert_eq!(
            (cmd.as_str(), note.as_deref(), err.as_deref()),
            ("cortex", None, None)
        );
    }

    #[test]
    fn codex_snippet_escapes_windows_paths_as_valid_toml_strings() {
        let dir = tempfile::tempdir().unwrap();
        let mut paths =
            IntegrationPaths::custom(dir.path().join("config"), dir.path().join("home"));
        paths.command = r"C:\Program Files\Cortex\cortex.exe".to_string();
        let data = r#"C:\Users\İlke\veri "quoted""#;
        paths.cortex_home_env = Some(data.to_string());
        paths.project_root = Some(PathBuf::from(r"C:\proje"));
        let infos = integration_infos(&paths);
        let codex = infos.iter().find(|i| i.target == "codex").unwrap();
        assert!(
            codex
                .snippet
                .contains(r#"command = "C:\\Program Files\\Cortex\\cortex.exe""#),
            "{}",
            codex.snippet
        );
        let expected = serde_json::to_string(data).unwrap();
        assert!(
            codex.snippet.contains(&format!("CORTEX_HOME = {expected}"))
                && !codex.snippet.contains("--project-dir"),
            "{}",
            codex.snippet
        );
        assert!(
            !codex.snippet.contains(r#""C:\Program Files"#),
            "unescaped backslash path leaked into TOML: {}",
            codex.snippet
        );
    }

    #[test]
    fn claude_snippet_uses_powershell_syntax_on_windows() {
        let dir = tempfile::tempdir().unwrap();
        let mut paths =
            IntegrationPaths::custom(dir.path().join("config"), dir.path().join("home"));
        paths.command = r"C:\Program Files\Cortex\cortex.exe".to_string();
        paths.cortex_home_env = Some(r"C:\Users\İlke\AppData\Roaming\cortex".to_string());
        paths.project_root = Some(PathBuf::from(r"C:\Users\İlke\My Repo"));
        let infos = integration_infos(&paths);
        let claude = infos.iter().find(|i| i.target == "claude-code").unwrap();
        if cfg!(windows) {
            assert!(
                claude.snippet.starts_with(
                    "$env:CORTEX_HOME = 'C:\\Users\\İlke\\AppData\\Roaming\\cortex'; claude mcp add"
                ),
                "{}",
                claude.snippet
            );
            assert!(
                claude
                    .snippet
                    .contains("'C:\\Program Files\\Cortex\\cortex.exe'")
            );
            assert!(claude.instructions.contains("New-Item"));
            assert!(!claude.instructions.contains("mkdir -p"));
        } else {
            assert!(claude.snippet.contains("CORTEX_HOME="));
            assert!(claude.instructions.contains("mkdir -p"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn integration_apply_refuses_invalid_cortex_bin_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut paths =
            IntegrationPaths::custom(dir.path().join("config"), dir.path().join("home"));
        let (_, _, err) =
            resolve_cortex_bin_override(Some("/tmp/definitely-not-a-real-cortex-bin"), "cortex");
        paths.command_error = err;
        let e = integration_apply(&paths, "opencode").unwrap_err();
        assert!(e.to_string().contains("refusing to persist"), "{e}");
        assert!(!paths.opencode_config().exists());
        assert!(!paths.opencode_skill_path().exists());
    }

    #[test]
    fn an_expired_holder_does_not_remove_a_replacement_lock() {
        let dir = tempfile::tempdir().unwrap();
        let old_holder = acquire_lock(dir.path()).unwrap();
        let path = dir.path().join(".cortex-integrate.lock");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(300);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert!(clear_stale_lock(&path, 120));
        let replacement = acquire_lock(dir.path()).unwrap();
        drop(old_holder);
        assert!(path.exists(), "old holder deleted the replacement lock");
        drop(replacement);
        assert!(!path.exists());
    }
}
