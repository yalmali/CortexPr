//! Host hooks: Cortex as a harness helper.
//!
//! Claude Code runs `cortex hook user-prompt-submit` on every prompt and
//! `cortex hook session-start` when a session starts, resumes, clears or
//! compacts. Both read the host's JSON event on stdin and print a JSON answer
//! whose `additionalContext` is added to the model's context.
//!
//! - Every prompt: the skill router picks at most two installed skills with
//!   real evidence and names them, with a one-line description. Nothing is
//!   printed when unsure, and a skill already suggested in the same session is
//!   not repeated.
//! - Session start: a short project brief (git branch and changes, recent
//!   decisions, dead ends and open tasks from the Cortex memory) so the agent
//!   does not spend its first turns rediscovering the repo.
//!
//! Hooks fail open: any error yields an empty answer, never a blocked prompt.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::error::{CortexError, Result};
use crate::model::NodeKind;
use crate::skill_route::RouteHit;
use crate::store::Store;
use crate::util::{now_ms, truncate_words};

/// Hard cap on what a hook adds to the context (Claude Code caps at 10k chars).
pub const HOOK_MAX_CHARS: usize = 1_800;
/// Marker used to find (and remove) the hooks Cortex installed.
pub const HOOK_MARKER: &str = "cortex hook ";

/// One-line version of a long skill description: the first sentence, or the
/// first ~140 characters on a word boundary.
pub fn compact_description(desc: &str) -> String {
    let d = crate::util::collapse_ws(desc.trim());
    let first = match d.find(". ") {
        Some(i) if i >= 30 => &d[..i + 1],
        _ => d.as_str(),
    };
    truncate_words(first, 140)
}

/// Text block naming the routed skills. Host-visible skills are loaded with
/// the host's own Skill tool; vault (hidden) skills through Cortex.
pub fn format_skill_cards(hits: &[RouteHit]) -> String {
    let mut out = String::from(
        "Cortex skill router: these installed skills match this request. Before other work, load the one that applies (skip if none does):\n",
    );
    for h in hits {
        let s = &h.skill;
        let (name, _) = crate::redact::sanitize_untrusted(&s.name);
        let (desc, _) = crate::redact::sanitize_untrusted(&compact_description(&s.description));
        let how = if s.managed {
            format!("Cortex MCP `skill` action=load id={}", s.id)
        } else {
            format!("Skill tool `{name}`")
        };
        out.push_str(&format!("- {name}: {desc} [{how}]\n"));
    }
    out
}

/// Names-only line for the uncertain middle: the model decides.
pub fn format_skill_shortlist(hits: &[RouteHit], after_cards: bool) -> String {
    let names: Vec<String> = hits
        .iter()
        .map(|h| crate::redact::sanitize_untrusted(&h.skill.name).0)
        .collect();
    if after_cards {
        format!("Also possibly relevant: {}.\n", names.join(", "))
    } else {
        format!(
            "Cortex skill router: possibly relevant installed skills: {}. Load one with the Skill tool only if it clearly fits this request.\n",
            names.join(", ")
        )
    }
}

fn session_prompt_path(store: &Store, session_id: &str) -> Option<PathBuf> {
    session_state_path(store, session_id).map(|p| p.with_extension("prompt"))
}

fn session_state_path(store: &Store, session_id: &str) -> Option<PathBuf> {
    let clean: String = session_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(80)
        .collect();
    if clean.is_empty() {
        return None;
    }
    Some(
        store
            .paths()
            .root
            .join("hooks")
            .join(format!("{clean}.seen")),
    )
}

/// Delete per-session state older than two days (best effort).
fn prune_session_state(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let cutoff =
        std::time::SystemTime::now().checked_sub(std::time::Duration::from_secs(2 * 24 * 3600));
    for e in entries.flatten() {
        if let (Some(cutoff), Ok(meta)) = (cutoff, e.metadata())
            && meta.is_file()
            && meta.modified().is_ok_and(|m| m < cutoff)
        {
            let _ = fs::remove_file(e.path());
        }
    }
}

/// Context for a prompt: routed skill cards, minus skills already suggested
/// in this session. `None` means print nothing.
pub fn user_prompt_context(
    store: &Store,
    prompt: &str,
    session_id: Option<&str>,
) -> Result<Option<String>> {
    Ok(user_prompt_context_labeled(store, prompt, session_id)?.0)
}

fn user_prompt_context_labeled(
    store: &Store,
    prompt: &str,
    session_id: Option<&str>,
) -> Result<(Option<String>, &'static str)> {
    if prompt.trim().is_empty() || prompt.trim_start().starts_with('/') {
        // Slash commands already name what they run.
        return Ok((None, "skip"));
    }
    if !store.setting_bool("skills.enabled") {
        return Ok((None, "disabled"));
    }
    let state = session_id.and_then(|s| session_state_path(store, s));
    // Remember the prompt so a skill loaded next can learn from it.
    if let Some(session) = session_id
        && let Some(path) = session_prompt_path(store, session)
    {
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(&path, truncate_words(prompt, 2_000));
    }
    let routed = store.route_skills(prompt, 2)?;
    if routed.hits.is_empty() && routed.shortlist.is_empty() {
        return Ok((None, "none"));
    }
    let mut seen: HashSet<String> = state
        .as_ref()
        .and_then(|p| fs::read_to_string(p).ok())
        .map(|t| t.lines().map(str::to_string).collect())
        .unwrap_or_default();
    let cards: Vec<RouteHit> = routed
        .hits
        .into_iter()
        .filter(|h| !seen.contains(&h.skill.name))
        .collect();
    let names: Vec<RouteHit> = routed
        .shortlist
        .into_iter()
        .filter(|h| !seen.contains(&h.skill.name))
        .collect();
    if cards.is_empty() && names.is_empty() {
        return Ok((None, "none"));
    }
    if let Some(path) = &state {
        for h in cards.iter().chain(names.iter()) {
            seen.insert(h.skill.name.clone());
        }
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
            if fastrand_prune() {
                prune_session_state(dir);
            }
        }
        let mut lines: Vec<&String> = seen.iter().collect();
        lines.sort();
        let body: String = lines.iter().map(|s| format!("{s}\n")).collect();
        let _ = fs::write(path, body);
    }
    let mut text = String::new();
    if !cards.is_empty() {
        text.push_str(&format_skill_cards(&cards));
    }
    if !names.is_empty() {
        text.push_str(&format_skill_shortlist(&names, !cards.is_empty()));
    }
    let label = match (!cards.is_empty(), !names.is_empty()) {
        (true, true) => "cards+shortlist",
        (true, false) => "cards",
        (false, true) => "shortlist",
        (false, false) => "none",
    };
    Ok((Some(truncate_words(&text, HOOK_MAX_CHARS)), label))
}

/// Skill name loaded by a tool call: Claude Code's `Skill` tool, or the
/// Cortex MCP `skill` tool with action=load.
fn loaded_skill_name(store: &Store, input: &Value) -> Option<String> {
    let tool = input.get("tool_name").and_then(Value::as_str)?;
    let ti = input.get("tool_input")?;
    if tool == "Skill" {
        let raw = ["skill", "command", "name"]
            .iter()
            .find_map(|k| ti.get(*k).and_then(Value::as_str))?;
        // Plugin skills come as `plugin:skill`.
        let name = raw.trim().trim_start_matches('/');
        let name = name.rsplit(':').next().unwrap_or(name);
        return (!name.is_empty()).then(|| name.to_string());
    }
    if tool.ends_with("__skill") && ti.get("action").and_then(Value::as_str) == Some("load") {
        let ident = ti
            .get("id")
            .or_else(|| ti.get("query"))
            .and_then(Value::as_str)?;
        let skills = store.list_skills(false).ok()?;
        return skills
            .iter()
            .find(|s| s.id == ident || s.name.eq_ignore_ascii_case(ident))
            .map(|s| s.name.clone());
    }
    None
}

/// PostToolUse: when a skill is loaded, learn from the prompt that led to it.
pub fn learn_from_tool_use(store: &Store, input: &Value) -> Result<bool> {
    let Some(session) = input.get("session_id").and_then(Value::as_str) else {
        return Ok(false);
    };
    let Some(name) = loaded_skill_name(store, input) else {
        return Ok(false);
    };
    let Some(path) = session_prompt_path(store, session) else {
        return Ok(false);
    };
    let Ok(prompt) = fs::read_to_string(&path) else {
        return Ok(false);
    };
    // One prompt teaches one load; later loads need a new prompt.
    let _ = fs::remove_file(&path);
    store.learn_skill_use(&name, &prompt)
}

/// Prune roughly once every 32 calls without a RNG dependency.
fn fastrand_prune() -> bool {
    now_ms() % 32 == 0
}

fn empty_git_hooks_path() -> PathBuf {
    #[cfg(windows)]
    {
        let dir = std::env::temp_dir().join("cortex-empty-git-hooks");
        let _ = fs::create_dir_all(&dir);
        dir
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/dev/null")
    }
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let hooks_path = empty_git_hooks_path();
    let mut cmd = crate::hygiene::git_command(root, &hooks_path);
    cmd.args(args);
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Find the registered Cortex project that contains `cwd` (deepest root wins).
/// Never registers a new project.
pub fn project_for_dir(store: &Store, cwd: &Path) -> Result<Option<crate::model::Project>> {
    let cwd = crate::config::canonicalize_path(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let mut best: Option<(usize, crate::model::Project)> = None;
    for p in store.list_projects()? {
        let Some(root) = p.root_path.as_deref() else {
            continue;
        };
        let root = PathBuf::from(root);
        if cwd.starts_with(&root) {
            let depth = root.components().count();
            if best.as_ref().is_none_or(|(d, _)| depth > *d) {
                best = Some((depth, p));
            }
        }
    }
    Ok(best.map(|(_, p)| p))
}

/// Short project brief for session start. Returns `None` when the directory
/// has no git repo, registered project or indexed skills; a registered project
/// always gets the capture-reminder brief even before its first memory exists.
pub fn session_start_context(store: &Store, cwd: &Path) -> Result<Option<String>> {
    Ok(session_start_context_labeled(store, cwd)?.0)
}

fn session_start_context_labeled(
    store: &Store,
    cwd: &Path,
) -> Result<(Option<String>, &'static str)> {
    let mut out =
        String::from("Cortex project brief (from local memory; verify before relying on it):\n");
    let mut useful = false;
    if let Some(branch) = git(cwd, &["rev-parse", "--abbrev-ref", "HEAD"]) {
        let dirty = git(cwd, &["status", "--porcelain"])
            .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count())
            .unwrap_or(0);
        let log = git(cwd, &["log", "-3", "--format=%h %s"]).unwrap_or_default();
        out.push_str(&format!(
            "- git: branch {branch}, {dirty} changed file(s)\n"
        ));
        for l in log.lines() {
            out.push_str(&format!("  - {}\n", truncate_words(l, 100)));
        }
        useful = true;
    }
    if let Some(project) = project_for_dir(store, cwd)? {
        let nodes = store.recent_nodes(&project.id, 60)?;
        let section = |kind: NodeKind, label: &str, max: usize, out: &mut String| {
            let picked: Vec<_> = nodes
                .iter()
                .filter(|n| {
                    n.kind == kind
                        && n.valid_to.is_none()
                        && !crate::model::status_is_invalid(&n.status)
                        && !crate::model::tags_mark_secret(&n.tags)
                        && !matches!(n.status.as_str(), "done" | "closed" | "completed")
                })
                .take(max)
                .collect();
            if picked.is_empty() {
                return false;
            }
            out.push_str(&format!("- {label}:\n"));
            for n in picked {
                let (t, _) = crate::redact::sanitize_untrusted(&n.title);
                out.push_str(&format!("  - {}\n", truncate_words(&t, 110)));
            }
            true
        };
        out.push_str("- Record durable findings with Cortex MCP `remember` as you work (capture != belief; secrets redacted); finish with `task` action=finish.\n");
        let _ = section(NodeKind::Decision, "decisions", 5, &mut out);
        let _ = section(NodeKind::DeadEnd, "dead ends (do not retry)", 3, &mut out);
        let _ = section(NodeKind::Task, "open tasks", 3, &mut out);
        out.push_str("- Search more with Cortex MCP `search` / `context_pack` instead of re-reading files.\n");
        useful = true;
    }
    let skills = store.list_skills(true).map(|s| s.len()).unwrap_or(0);
    if skills > 0 {
        out.push_str(&format!(
            "- {skills} skills indexed; Cortex names the relevant ones per prompt, so there is no need to browse the skill list.\n"
        ));
    }
    if !useful {
        return Ok((None, "none"));
    }
    Ok((Some(truncate_words(&out, HOOK_MAX_CHARS)), "brief"))
}

/// Claude Code hook answer carrying `additionalContext`.
pub fn claude_hook_output(event: &str, context: &str) -> Value {
    json!({
        "hookSpecificOutput": {
            "hookEventName": event,
            "additionalContext": context,
        }
    })
}

/// Dispatch one hook event from its stdin JSON. Returns the JSON to print, or
/// `None` to print nothing.
pub fn run_claude_hook(store: &Store, event: &str, input: &Value) -> Result<Option<Value>> {
    let started = std::time::Instant::now();
    let canonical = match event {
        "user-prompt-submit" | "UserPromptSubmit" => "user-prompt-submit",
        "post-tool-use" | "PostToolUse" => "post-tool-use",
        "session-start" | "SessionStart" => "session-start",
        other => {
            let err = CortexError::InvalidInput(format!(
                "unknown hook event '{other}' (use user-prompt-submit, post-tool-use or session-start)"
            ));
            crate::diag::record(
                store,
                "hook",
                "unknown-event",
                "",
                "error",
                crate::diag::error_kind(&err),
                started.elapsed().as_millis().min(i64::MAX as u128) as u64,
            );
            return Err(err);
        }
    };
    let session = input.get("session_id").and_then(Value::as_str);
    let outcome: Result<(Option<Value>, &'static str)> = (|| match canonical {
        "user-prompt-submit" => {
            let prompt = input.get("prompt").and_then(Value::as_str).unwrap_or("");
            let (ctx, label) = user_prompt_context_labeled(store, prompt, session)?;
            Ok((
                ctx.map(|c| claude_hook_output("UserPromptSubmit", &c)),
                label,
            ))
        }
        "post-tool-use" => {
            let learned = learn_from_tool_use(store, input)?;
            Ok((None, if learned { "learned" } else { "none" }))
        }
        _ => {
            // A new or cleared session may re-suggest skills.
            if let Some(path) = session.and_then(|s| session_state_path(store, s)) {
                let _ = fs::remove_file(&path);
                let _ = fs::remove_file(path.with_extension("prompt"));
            }
            let cwd = input
                .get("cwd")
                .and_then(Value::as_str)
                .map(PathBuf::from)
                .or_else(|| std::env::current_dir().ok());
            let Some(cwd) = cwd else {
                return Ok((None, "none"));
            };
            let (ctx, label) = session_start_context_labeled(store, &cwd)?;
            Ok((ctx.map(|c| claude_hook_output("SessionStart", &c)), label))
        }
    })();
    let elapsed = started.elapsed().as_millis().min(i64::MAX as u128) as u64;
    match outcome {
        Ok((value, label)) => {
            let outcome_label = match label {
                "none" | "disabled" | "skip" => "none",
                _ => "ok",
            };
            crate::diag::record(store, "hook", canonical, label, outcome_label, "", elapsed);
            Ok(value)
        }
        Err(err) => {
            crate::diag::record(
                store,
                "hook",
                canonical,
                "",
                "error",
                crate::diag::error_kind(&err),
                elapsed,
            );
            Err(err)
        }
    }
}

/// The hook entries Cortex adds to a Claude Code settings file.
fn cortex_hook_entries(cortex_cmd: &str) -> [(&'static str, Value); 3] {
    [
        (
            "PostToolUse",
            json!({"matcher": "Skill|mcp__cortex__skill", "hooks": [{"type": "command", "command": format!("{cortex_cmd} hook post-tool-use"), "timeout": 5}]}),
        ),
        (
            "UserPromptSubmit",
            json!({"hooks": [{"type": "command", "command": format!("{cortex_cmd} hook user-prompt-submit"), "timeout": 5}]}),
        ),
        (
            "SessionStart",
            json!({"matcher": "startup|resume|clear|compact", "hooks": [{"type": "command", "command": format!("{cortex_cmd} hook session-start"), "timeout": 5}]}),
        ),
    ]
}

fn is_cortex_group(group: &Value) -> bool {
    group
        .get("hooks")
        .and_then(Value::as_array)
        .is_some_and(|hs| {
            hs.iter().any(|h| {
                h.get("command")
                    .and_then(Value::as_str)
                    .is_some_and(|c| c.contains(HOOK_MARKER))
            })
        })
}

fn parse_settings(existing: &str) -> Result<Value> {
    if existing.trim().is_empty() {
        return Ok(json!({}));
    }
    let v: Value = serde_json::from_str(existing)
        .map_err(|e| CortexError::InvalidInput(format!("settings file is not valid JSON: {e}")))?;
    if !v.is_object() {
        return Err(CortexError::InvalidInput(
            "settings file is not a JSON object".into(),
        ));
    }
    Ok(v)
}

/// Add (or refresh) Cortex hooks in a Claude Code settings JSON, keeping every
/// other key and hook. Returns the new text and whether it changed.
pub fn merge_claude_hooks(existing: &str, cortex_cmd: &str) -> Result<(String, bool)> {
    let mut root = parse_settings(existing)?;
    let before = root.clone();
    let hooks = root
        .as_object_mut()
        .expect("object")
        .entry("hooks")
        .or_insert_with(|| json!({}));
    if !hooks.is_object() {
        return Err(CortexError::InvalidInput(
            "`hooks` in settings is not an object".into(),
        ));
    }
    for (event, entry) in cortex_hook_entries(cortex_cmd) {
        let list = hooks
            .as_object_mut()
            .expect("object")
            .entry(event)
            .or_insert_with(|| json!([]));
        let Some(arr) = list.as_array_mut() else {
            return Err(CortexError::InvalidInput(format!(
                "`hooks.{event}` is not an array"
            )));
        };
        arr.retain(|g| !is_cortex_group(g));
        arr.push(entry);
    }
    let changed = root != before;
    Ok((serde_json::to_string_pretty(&root)? + "\n", changed))
}

/// Remove Cortex hooks (and event lists left empty) from a settings JSON.
pub fn remove_claude_hooks(existing: &str) -> Result<(String, bool)> {
    let mut root = parse_settings(existing)?;
    let before = root.clone();
    if let Some(hooks) = root.get_mut("hooks").and_then(Value::as_object_mut) {
        let events: Vec<String> = hooks.keys().cloned().collect();
        for event in events {
            if let Some(arr) = hooks.get_mut(&event).and_then(Value::as_array_mut) {
                arr.retain(|g| !is_cortex_group(g));
                if arr.is_empty() {
                    hooks.remove(&event);
                }
            }
        }
        if hooks.is_empty() {
            root.as_object_mut().expect("object").remove("hooks");
        }
    }
    let changed = root != before;
    Ok((serde_json::to_string_pretty(&root)? + "\n", changed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_description_keeps_first_sentence() {
        let d = "Comprehensive spreadsheet creation, editing, and analysis with formulas. When Claude needs to work with spreadsheets (.xlsx) for any of the following...";
        assert_eq!(
            compact_description(d),
            "Comprehensive spreadsheet creation, editing, and analysis with formulas."
        );
    }

    #[test]
    fn merge_and_remove_hooks_preserve_user_settings() {
        let existing = r#"{"model":"opus","hooks":{"UserPromptSubmit":[{"hooks":[{"type":"command","command":"my-own-hook"}]}]}}"#;
        let (merged, changed) = merge_claude_hooks(existing, "cortex").unwrap();
        assert!(changed);
        let v: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(v["model"], "opus");
        assert_eq!(v["hooks"]["UserPromptSubmit"].as_array().unwrap().len(), 2);
        assert_eq!(v["hooks"]["SessionStart"].as_array().unwrap().len(), 1);
        // Idempotent.
        let (again, changed2) = merge_claude_hooks(&merged, "cortex").unwrap();
        assert!(!changed2);
        assert_eq!(again, merged);
        let (removed, changed3) = remove_claude_hooks(&merged).unwrap();
        assert!(changed3);
        let v: Value = serde_json::from_str(&removed).unwrap();
        assert_eq!(v["model"], "opus");
        assert_eq!(v["hooks"]["UserPromptSubmit"].as_array().unwrap().len(), 1);
        assert!(v["hooks"].get("SessionStart").is_none());
    }

    #[test]
    fn invalid_settings_are_refused() {
        assert!(merge_claude_hooks("[1,2]", "cortex").is_err());
        assert!(merge_claude_hooks("{not json", "cortex").is_err());
        assert!(merge_claude_hooks(r#"{"hooks":[]}"#, "cortex").is_err());
    }
}
