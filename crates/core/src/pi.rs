//! Cortex in the Pi coding agent: one extension file that calls the same hook
//! commands as Claude Code, and an MCP entry whose tools Pi loads on demand.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::error::{CortexError, Result};
use crate::hooks::HookState;
use crate::integrations::{
    IntegrationPaths, acquire_lock, host_json_entry, host_json_merge, host_json_remove,
    refuse_symlink_path, unique_backup_path, write_private_atomic,
};

const EXTENSION: &str = include_str!("../../../plugins/pi/cortex.js");
const PLACEHOLDER: &str = "\"__CORTEX_COMMAND__\"";
/// First line of the extension: tells our file from one the user wrote.
const MARK: &str = "// Installed by `cortex hook install --pi`.";

/// What an install or uninstall does to one file. `after: None` deletes it.
pub struct FileChange {
    pub path: PathBuf,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// Pi's own folder, as Pi finds it.
pub fn pi_dir(home: &Path) -> PathBuf {
    std::env::var("PI_CODING_AGENT_DIR")
        .ok()
        .map(|dir| dir.trim().to_string())
        .filter(|dir| !dir.is_empty())
        .map_or_else(|| home.join(".pi").join("agent"), PathBuf::from)
}

fn read(path: &Path) -> Result<Option<String>> {
    refuse_symlink_path(path, "edit")?;
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(CortexError::Config(format!(
            "cannot read {}: {e}",
            path.display()
        ))),
    }
}

/// The files that differ from what installing (or removing) would leave.
pub fn plan(dir: &Path, paths: &IntegrationPaths, install: bool) -> Result<Vec<FileChange>> {
    let extension = dir.join("extensions").join("cortex.js");
    let config = dir.join("mcp.json");
    let mut changes = Vec::new();

    let before = read(&extension)?;
    if before.as_ref().is_some_and(|t| !t.starts_with(MARK)) {
        return Err(CortexError::Config(format!(
            "{} was not written by Cortex; move it away first",
            extension.display()
        )));
    }
    let source = EXTENSION.replace("\r\n", "\n");
    let after = install.then(|| source.replace(PLACEHOLDER, &json!(paths.command).to_string()));
    if before != after {
        changes.push(FileChange {
            path: extension,
            before,
            after,
        });
    }

    let before = read(&config)?;
    let text = before.clone().unwrap_or_else(|| "{\n}\n".into());
    let (after, changed) = if install {
        // Settings the user added to the entry, such as `exposure`, stay.
        let mut entry = host_json_entry(&text, "Pi")?
            .and_then(|e| e.as_object().cloned())
            .unwrap_or_else(|| {
                let first = json!({
                    "exposure": "deferred",
                    "description": "Project memory, code search, checkpoints and verification",
                });
                first.as_object().cloned().unwrap_or_default()
            });
        // Pi is used in many projects, so the entry is bound to none.
        let paths = IntegrationPaths {
            project_root: None,
            ..paths.clone()
        };
        if let Value::Object(ours) = paths.stdio_mcp_entry("pi") {
            entry.extend(ours);
        }
        host_json_merge(&text, "Pi", &Value::Object(entry))?
    } else {
        host_json_remove(&text, "Pi")?
    };
    if changed {
        changes.push(FileChange {
            path: config,
            before,
            after: Some(after),
        });
    }
    Ok(changes)
}

/// Write the planned changes. Returns the backups that were made.
pub fn apply(dir: &Path, paths: &IntegrationPaths, install: bool) -> Result<Vec<PathBuf>> {
    // Removing writes no command.
    if install && let Some(e) = &paths.command_error {
        return Err(CortexError::Config(e.clone()));
    }
    fs::create_dir_all(dir)?;
    let _lock = acquire_lock(dir)?;
    let mut backups = Vec::new();
    // Planned again under the lock, so a parallel edit is not lost.
    for change in plan(dir, paths, install)? {
        match (&change.before, &change.after) {
            (_, None) => fs::remove_file(&change.path)?,
            (before, Some(after)) => {
                if let Some(before) = before.as_ref().filter(|b| !b.starts_with(MARK)) {
                    let backup = unique_backup_path(&change.path);
                    write_private_atomic(&backup, before.as_bytes())?;
                    backups.push(backup);
                }
                write_private_atomic(&change.path, after.as_bytes())?;
            }
        }
    }
    Ok(backups)
}

/// Whether the extension is there and up to date.
pub fn state(dir: &Path, paths: &IntegrationPaths) -> Result<HookState> {
    if !dir.join("extensions").join("cortex.js").exists() {
        return Ok(HookState::Missing);
    }
    Ok(if plan(dir, paths, true)?.is_empty() {
        HookState::Current
    } else {
        HookState::Outdated
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_keeps_user_settings_and_leaves_nothing_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::config::canonicalize_path(tmp.path()).unwrap();
        let dir = home.join("agent");
        fs::create_dir_all(&dir).unwrap();
        let mine = "{\n  // mine\n  \"mcpServers\": {\n    \"docs\": { \"url\": \"https://example.com/mcp\" }\n  }\n}\n";
        fs::write(dir.join("mcp.json"), mine).unwrap();
        let mut paths = IntegrationPaths::custom(home.join("config"), &home);
        paths.command = "/opt/my \"apps\"/cortex".into();
        assert_eq!(state(&dir, &paths).unwrap(), HookState::Missing);

        assert_eq!(apply(&dir, &paths, true).unwrap().len(), 1, "one backup");
        assert_eq!(state(&dir, &paths).unwrap(), HookState::Current);
        let source = fs::read_to_string(dir.join("extensions/cortex.js")).unwrap();
        assert!(source.contains(r#"const CORTEX = "/opt/my \"apps\"/cortex";"#));
        let config = fs::read_to_string(dir.join("mcp.json")).unwrap();
        assert!(config.contains("// mine") && config.contains("\"deferred\""));

        // The user's own choice survives an update of the program path.
        fs::write(dir.join("mcp.json"), config.replace("deferred", "direct")).unwrap();
        paths.command = "/new/cortex".into();
        assert_eq!(state(&dir, &paths).unwrap(), HookState::Outdated);
        apply(&dir, &paths, true).unwrap();
        let config = fs::read_to_string(dir.join("mcp.json")).unwrap();
        assert!(config.contains("\"direct\"") && config.contains("/new/cortex"));

        apply(&dir, &paths, false).unwrap();
        assert!(!dir.join("extensions/cortex.js").exists());
        assert_eq!(fs::read_to_string(dir.join("mcp.json")).unwrap(), mine);
    }

    #[test]
    fn a_file_of_the_user_is_not_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::config::canonicalize_path(tmp.path()).unwrap();
        fs::create_dir_all(home.join("extensions")).unwrap();
        fs::write(home.join("extensions/cortex.js"), "export default () => {}").unwrap();
        let paths = IntegrationPaths::custom(home.join("config"), &home);
        assert!(apply(&home, &paths, true).is_err());
        assert!(apply(&home, &paths, false).is_err());
    }
}
