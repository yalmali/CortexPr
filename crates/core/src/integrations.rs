//! Zero-friction integration with host AI coding tools.
//!
//! OpenCode is the primary target and supports one-command apply (MCP server
//! entry + bundled skill). Claude Code, Cursor and Codex get copy-ready
//! commands/snippets without touching their configs.

use std::fs;
use std::path::{Path, PathBuf};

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

    pub fn with_project_root(mut self, project_root: impl Into<PathBuf>) -> Self {
        self.project_root = Some(project_root.into());
        self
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
    /// Full resulting config text (OpenCode only, may be large).
    pub resulting_config: Option<String>,
    /// Unified-ish line preview of changed hunks (OpenCode only, can be truncated).
    pub diff_preview: Option<String>,
    pub backup_will_be_created: bool,
}

pub fn mcp_entry_value(command: &str, cortex_home_env: Option<&str>) -> serde_json::Value {
    mcp_entry_value_for_project(command, cortex_home_env, None)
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
        instructions: "Adds the local `cortex` MCP server (Code Mode friendly) and the compact `cortex` skill to your OpenCode config. Creates a backup before editing; comments and other settings are preserved.".into(),
        snippet,
        preview: None,
        apply_hint: Some("One-click apply writes the entry and skill (with backup).".into()),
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
    // Simple LCS-based diff; configs are small.
    let n = b.len();
    let m = a.len();
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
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
    while i < n && j < m {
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
                .any(|c| c.is_whitespace() || c == '\'' || c == '"')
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

fn other_targets(paths: &IntegrationPaths) -> Vec<IntegrationInfo> {
    let command = paths.command.as_str();
    let command_vector = paths.mcp_command_vector();
    let args_rest: Vec<String> = command_vector.iter().skip(1).cloned().collect();
    let cli_invocation = shell_join(&command_vector);
    let env_prefix = paths
        .cortex_home_env
        .as_deref()
        .map(|h| format!("CORTEX_HOME={h} "))
        .unwrap_or_default();

    // Claude Code
    let claude_cfg = paths.home.join(".claude.json");
    let claude_dir = paths.home.join(".claude");
    let claude_skill = claude_dir
        .join("skills")
        .join(CORTEX_SKILL_NAME)
        .join("SKILL.md");
    let claude_configured = read_optional(&claude_cfg)
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .map(|v| v.pointer("/mcpServers/cortex").is_some())
        .unwrap_or(false);

    // Cursor
    let cursor_cfg = paths.home.join(".cursor").join("mcp.json");
    let cursor_configured = read_optional(&cursor_cfg)
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .map(|v| v.pointer("/mcpServers/cortex").is_some())
        .unwrap_or(false);

    // Codex
    let codex_cfg = paths.home.join(".codex").join("config.toml");
    let codex_dir = paths.home.join(".codex");
    let codex_configured = read_optional(&codex_cfg)
        .map(|t| t.contains("[mcp_servers.cortex]"))
        .unwrap_or(false);

    let claude_snippet = serde_json::to_string_pretty(&json!({
        "mcpServers": {
            "cortex": { "command": command, "args": args_rest }
        }
    }))
    .unwrap_or_default();
    let cursor_snippet = claude_snippet.clone();
    let codex_args = args_rest
        .iter()
        .map(|a| toml_basic_string(a))
        .collect::<Vec<_>>()
        .join(", ");
    let codex_snippet = format!(
        "[mcp_servers.cortex]\ncommand = {}\nargs = [{codex_args}]\n",
        toml_basic_string(command)
    );
    let (claude_cmd, claude_skill_cmd) = if cfg!(windows) {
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
            claude_skill
                .parent()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        );
        (claude_cmd, claude_skill_cmd)
    };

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
            can_apply: false,
            instructions: format!(
                "Run the command below, then install the skill if you want the Cortex protocol: {claude_skill_cmd}"
            ),
            snippet: claude_cmd.clone(),
            preview: Some("Command (global scope):".into()),
            apply_hint: Some(format!(
                "Or add this JSON to {} under mcpServers:\n{claude_snippet}",
                claude_cfg.display()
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
            can_apply: false,
            instructions: format!(
                "Add the `cortex` entry under mcpServers in {} (or merge the snippet). Cursor will start `cortex mcp` in the project workspace.",
                cursor_cfg.display()
            ),
            snippet: cursor_snippet,
            preview: Some("MCP config:".into()),
            apply_hint: None,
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
            can_apply: false,
            instructions: format!(
                "Append the TOML snippet to {} (Codex supports stdio MCP servers).",
                codex_cfg.display()
            ),
            snippet: codex_snippet,
            preview: Some("TOML config:".into()),
            apply_hint: None,
        },
    ]
}

pub fn integration_infos(paths: &IntegrationPaths) -> Vec<IntegrationInfo> {
    let (open, _) = opencode_status(paths);
    let mut out = vec![open];
    out.extend(other_targets(paths));
    out
}

pub fn integration_preview(paths: &IntegrationPaths, target: &str) -> Result<IntegrationPreview> {
    match normalize_target(target)?.as_str() {
        "opencode" => {
            let config_path = paths.opencode_config();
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
            let preview = if exists {
                Some(make_diff_preview(&before, &after, 60))
            } else {
                Some(format!("+ {}", after.replace('\n', "\n+ ")))
            };
            Ok(IntegrationPreview {
                target: "opencode".into(),
                config_path: config_path.display().to_string(),
                config_exists: exists,
                already_configured: configured && !changed,
                skill_path: Some(skill_path.display().to_string()),
                skill_installed,
                snippet: serde_json::to_string_pretty(&json!({
                    "mcp": { "servers": { "cortex": paths.mcp_entry() } }
                }))?,
                diff_summary,
                resulting_config: None,
                diff_preview: preview,
                backup_will_be_created: exists && changed,
            })
        }
        other => {
            let infos = integration_infos(paths);
            let info = infos
                .into_iter()
                .find(|i| i.target == other)
                .ok_or_else(|| CortexError::NotFound(format!("integration {other}")))?;
            Ok(IntegrationPreview {
                target: info.target,
                config_path: info.config_path,
                config_exists: info.config_exists,
                already_configured: info.configured,
                skill_path: info.skill_path,
                skill_installed: info.skill_installed,
                snippet: info.snippet,
                diff_summary: vec![info.instructions],
                resulting_config: None,
                diff_preview: info.apply_hint,
                backup_will_be_created: false,
            })
        }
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

pub(crate) struct DirLock {
    path: PathBuf,
}

impl Drop for DirLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub(crate) fn acquire_lock(dir: &Path) -> Result<DirLock> {
    fs::create_dir_all(dir)?;
    let path = dir.join(".cortex-integrate.lock");
    for attempt in 0..2 {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                use std::io::Write;
                let _ = writeln!(f, "{}", std::process::id());
                return Ok(DirLock { path });
            }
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
                if stale && attempt == 0 {
                    let _ = fs::remove_file(&path);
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

pub(crate) fn refuse_symlink_target(path: &Path, action: &str) -> Result<()> {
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
pub(crate) fn write_private_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| CortexError::Config("invalid target path".into()))?;
    fs::create_dir_all(parent)?;
    crate::config::atomic_replace(path, contents, Some(0o600))
}

pub(crate) fn unique_backup_path(config_path: &Path) -> PathBuf {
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
    use std::io::Write;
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
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let out = child.wait_with_output();
        let _ = tx.send(out);
    });
    let output = match rx.recv_timeout(Duration::from_secs(12)) {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => {
            return SelfTestReport {
                ok: false,
                tools: 0,
                command: vector.clone(),
                error: Some(format!("self-test I/O error: {e}")),
            };
        }
        Err(_) => {
            return SelfTestReport {
                ok: false,
                tools: 0,
                command: vector.clone(),
                error: Some("self-test timed out after 12s".into()),
            };
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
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
    let ok = output.status.success() && init_ok && tools > 0 && has_context_pack;
    SelfTestReport {
        ok,
        tools,
        command: vector,
        error: if ok {
            None
        } else {
            let tail = String::from_utf8_lossy(&output.stderr);
            Some(format!(
                "initialize_ok={init_ok} tools={tools} context_pack={has_context_pack} status={:?} stderr={}",
                output.status.code(),
                truncate_chars(tail.trim(), 200)
            ))
        },
    }
}

/// Apply an integration. Currently auto-apply is implemented for OpenCode:
/// writes a timestamped backup when the config changes, updates only
/// `mcp.servers.cortex` via CST (never overwriting an existing cortex entry),
/// refuses symlink targets and installs the bundled skill atomically.
/// Other targets return instructions only.
pub fn integration_apply(paths: &IntegrationPaths, target: &str) -> Result<ApplyOutcome> {
    if let Some(err) = &paths.command_error {
        // Never persist an MCP command that failed validation.
        return Err(CortexError::security(err.clone()));
    }
    let target_norm = normalize_target(target)?;
    if target_norm != "opencode" {
        let preview = integration_preview(paths, &target_norm)?;
        return Ok(ApplyOutcome {
            target: target_norm,
            applied: false,
            config_path: preview.config_path,
            backup_path: None,
            skill_path: preview.skill_path,
            message: format!(
                "Auto-apply is only implemented for OpenCode. Follow the shown snippet/command:\n{}",
                preview.snippet
            ),
            changed: false,
            diff_summary: vec![preview.diff_summary.join("; ")],
            self_test: None,
            plugin: None,
        });
    }

    let config_path = paths.opencode_config();
    let exists = config_path.exists();
    refuse_symlink_target(&config_path, "edit")?;
    let skill_path = paths.opencode_skill_path();
    refuse_symlink_target(&skill_path, "write")?;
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
    let any_change = config_changed || skill_written;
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
    let config_path = paths.opencode_config();
    refuse_symlink_target(&config_path, "edit")?;
    let skill_path = paths.opencode_skill_path();
    refuse_symlink_target(&skill_path, "remove")?;
    let mut changed = false;
    let mut backup: Option<PathBuf> = None;
    if config_path.exists() {
        let parent = config_path
            .parent()
            .ok_or_else(|| CortexError::Config("invalid config path".into()))?;
        let _lock = acquire_lock(parent)?;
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
    let mut skill_removed = false;
    if skill_path.exists() {
        fs::remove_file(&skill_path)?;
        skill_removed = true;
    }
    Ok(ApplyOutcome {
        target: "opencode".into(),
        applied: true,
        config_path: config_path.display().to_string(),
        backup_path: backup.map(|p| p.display().to_string()),
        skill_path: Some(skill_path.display().to_string()),
        message: "Removed Cortex MCP entry and skill from OpenCode.".into(),
        changed: changed || skill_removed,
        diff_summary: vec![format!(
            "config changed: {changed}, skill removed: {skill_removed}"
        )],
        self_test: None,
        plugin: None,
    })
}

/// Export the bundled skill text for manual installation.
pub fn bundled_skill_md() -> &'static str {
    SKILL_MD
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(after.contains("\"cortex\""));
        assert!(after.contains("[\"cortex\", \"mcp\"]") || after.contains("\"cortex\""));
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
        assert!(preview.already_configured); // config untouched, skill missing? skill_current false -> already_configured false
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
        let root = r#"C:\Users\İlke\proje "quoted""#;
        paths.project_root = Some(PathBuf::from(root));
        let infos = integration_infos(&paths);
        let codex = infos.iter().find(|i| i.target == "codex").unwrap();
        assert!(
            codex
                .snippet
                .contains(r#"command = "C:\\Program Files\\Cortex\\cortex.exe""#),
            "{}",
            codex.snippet
        );
        let expected_root = serde_json::to_string(root).unwrap();
        assert!(
            codex
                .snippet
                .contains(&format!("\"--project-dir\", {expected_root}")),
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
}
