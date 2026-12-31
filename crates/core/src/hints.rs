//! A small allowance of notes per agent. Every note costs tokens for the rest
//! of the conversation, so each is given once and only a few in total. A
//! subagent shares the session id but starts with an empty context, so it has
//! its own allowance; compaction empties the context and renews it.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::store::Store;

const MAX_HINTS: usize = 5;

#[derive(Default, Serialize, Deserialize)]
struct Given {
    keys: Vec<String>,
}

fn state_path(store: &Store, input: &Value) -> Option<PathBuf> {
    let session = input.get("session_id").and_then(Value::as_str)?;
    let agent = input
        .get("agent_id")
        .and_then(Value::as_str)
        .unwrap_or("main");
    let base = crate::hooks::session_state_path(store, session)?;
    let agent: String = agent
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(60)
        .collect();
    Some(base.with_extension(format!("{agent}.hints")))
}

fn given(path: &Path) -> Given {
    fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Whether `key` could still be given, asked before costly work for a note.
pub(crate) fn open(store: &Store, input: &Value, key: &str) -> bool {
    state_path(store, input).is_some_and(|path| {
        let given = given(&path);
        given.keys.len() < MAX_HINTS && !given.keys.iter().any(|k| k == key)
    })
}

/// Reserve one note. False when this agent already got `key` or enough notes;
/// also without a session, because then nothing can be remembered.
pub(crate) fn take(store: &Store, input: &Value, key: &str) -> bool {
    let Some(path) = state_path(store, input) else {
        return false;
    };
    let mut given = given(&path);
    if given.keys.len() >= MAX_HINTS || given.keys.iter().any(|k| k == key) {
        return false;
    }
    given.keys.push(key.to_string());
    serde_json::to_string(&given)
        .ok()
        .is_some_and(|body| crate::hooks::write_session_state(&path, &body))
}

/// How long an agent that used the code index needs no pointer to it.
const CODE_TOOL_QUIET: std::time::Duration = std::time::Duration::from_secs(30 * 60);

fn code_tool_path(store: &Store, input: &Value) -> Option<PathBuf> {
    Some(state_path(store, input)?.with_extension("code"))
}

pub(crate) fn note_code_tool(store: &Store, input: &Value) {
    if let Some(path) = code_tool_path(store, input) {
        crate::hooks::write_session_state(&path, "");
    }
}

pub(crate) fn code_tool_used(store: &Store, input: &Value) -> bool {
    code_tool_path(store, input)
        .and_then(|p| fs::metadata(p).ok()?.modified().ok())
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < CODE_TOOL_QUIET)
}

/// Forget what was said in a session whose context starts over.
pub(crate) fn reset(session_state: &Path) {
    let (Some(dir), Some(stem)) = (
        session_state.parent(),
        session_state.file_stem().and_then(|s| s.to_str()),
    ) else {
        return;
    };
    let prefix = format!("{stem}.");
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(&prefix) && (name.ends_with(".hints") || name.ends_with(".code")) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hint_that_cannot_be_saved_is_not_taken() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&crate::config::CorePaths::new(dir.path().join("data"))).unwrap();
        fs::write(store.paths().root.join("hooks"), "not a directory").unwrap();
        let input = serde_json::json!({"session_id": "s"});
        assert!(!take(&store, &input, "one"));
        assert!(!take(&store, &input, "two"));
    }
}
