//! Hooks around the host's own tools. They watch and add a note; they never
//! block, change or repeat a tool call.

use serde_json::Value;

use crate::checks::{self, NO_EVIDENCE, OBSERVED_PREFIX};
use crate::error::Result;
use crate::hints;
use crate::store::Store;
use crate::undo;

fn text<'a>(input: &'a Value, pointer: &str) -> Option<&'a str> {
    input.pointer(pointer).and_then(Value::as_str)
}

/// Before a tool runs: back up what a destructive command may lose.
pub(crate) fn before_tool(store: &Store, input: &Value) -> Result<bool> {
    let (Some("Bash"), Some(command)) = (
        text(input, "/tool_name"),
        text(input, "/tool_input/command"),
    ) else {
        return Ok(false);
    };
    let Some(cwd) = crate::hooks::hook_cwd(input) else {
        return Ok(false);
    };
    let Some(project) = crate::hooks::project_for_dir(store, &cwd)? else {
        return Ok(false);
    };
    store.save_before_command(&project.id, &cwd, command, &undo::call_key(input, command))
}

/// After a tool ran (`failed`: the host reports an error). Returns a note for
/// the agent, if any.
pub(crate) fn after_tool(store: &Store, input: &Value, failed: bool) -> Result<Option<String>> {
    match text(input, "/tool_name") {
        Some("Bash") => after_command(store, input, failed),
        Some("Edit" | "MultiEdit" | "Write") if !failed => {
            let Some(cwd) = crate::hooks::hook_cwd(input) else {
                return Ok(None);
            };
            // An edit may be in another project than the working directory.
            let dir = text(input, "/tool_input/file_path")
                .map(|f| cwd.join(f))
                .and_then(|f| f.parent().map(std::path::Path::to_path_buf))
                .unwrap_or(cwd);
            match crate::hooks::project_for_dir(store, &dir)? {
                Some(project) => crate::edit_notes::after_edit(store, input, &project),
                None => Ok(None),
            }
        }
        Some(name) if name.ends_with("__code") => {
            hints::note_code_tool(store, input);
            Ok(None)
        }
        _ => Ok(None),
    }
}

fn after_command(store: &Store, input: &Value, failed: bool) -> Result<Option<String>> {
    let Some(command) = text(input, "/tool_input/command") else {
        return Ok(None);
    };
    // Still running: neither its output nor its effect is complete.
    if input
        .pointer("/tool_input/run_in_background")
        .and_then(Value::as_bool)
        == Some(true)
    {
        return Ok(None);
    }
    let Some(cwd) = crate::hooks::hook_cwd(input) else {
        return Ok(None);
    };
    let Some(project) = crate::hooks::project_for_dir(store, &cwd)? else {
        return Ok(None);
    };
    let lost = store.settle_after_command(&project.id, &undo::call_key(input, command))?;
    let mut notes = Vec::new();
    if lost > 0 && hints::take(store, input, "undo") {
        notes.push(format!(
            "Cortex saved {lost} file(s) before this command changed or deleted them. If that was not intended, `cortex undo` shows them and `cortex undo --yes` brings them back."
        ));
    }
    notes.extend(note_check(store, input, &project, command, failed)?);
    Ok((!notes.is_empty()).then(|| notes.join("\n")))
}

fn note_check(
    store: &Store,
    input: &Value,
    project: &crate::model::Project,
    command: &str,
    failed: bool,
) -> Result<Option<String>> {
    let project_id = project.id.as_str();
    let response = input.get("tool_response").or_else(|| input.get("error"));
    if input
        .pointer("/tool_response/interrupted")
        .or_else(|| input.get("is_interrupt"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        return Ok(None);
    }
    let calls = crate::shell::calls(command);
    let output = response.map(checks::response_text).unwrap_or_default();
    let Some(seen) = checks::observe(&calls, &output, failed) else {
        return Ok(None);
    };
    store.record_check(
        project_id,
        None,
        &format!("{OBSERVED_PREFIX}{}", seen.check.tool),
        Some(command),
        seen.result,
        Some(&seen.detail),
        Some(false),
    )?;
    if seen.result == "pass"
        && let Ok(root) = crate::checkpoint::project_root(project)
        && let Some(cwd) = crate::hooks::hook_cwd(input)
    {
        store.learn_command(project_id, &root, &cwd, &calls);
        store.note_solved(project_id, &seen.check.tool, &root);
    }
    if seen.result == "fail"
        && let Some(known) = store.note_error(project_id, &seen.check.tool, &output)
        && hints::take(store, input, &format!("error {known}"))
    {
        return Ok(Some(known));
    }
    if seen.result == NO_EVIDENCE && hints::take(store, input, "no-tests") {
        return Ok(Some(format!(
            "Cortex: no test ran in this `{}` ({}). It does not show that the change works; check the filter or the path.",
            seen.check.tool, seen.detail
        )));
    }
    Ok(None)
}
