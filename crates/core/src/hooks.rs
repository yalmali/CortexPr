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
//!   does not spend its first turns rediscovering the repo. A resumed session
//!   whose prompt cache has expired also shows the user what continuing costs.
//! - Before compaction: plain text for the summary, naming what must survive
//!   (goal, changed files, last check, decisions). The brief after compaction
//!   repeats the goal, so it is not lost even if the summary drops it.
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
        .map(|h| {
            let name = crate::redact::sanitize_line(&h.skill.name).0;
            if h.skill.managed {
                // The host cannot load a skill that only Cortex holds.
                format!("{name} (Cortex MCP `skill` action=load id={})", h.skill.id)
            } else {
                name
            }
        })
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

/// Write a per-session state file: owner-only, never through a symlink.
pub(crate) fn write_session_state(path: &Path, body: &str) -> bool {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    crate::config::atomic_replace(path, body.as_bytes(), Some(0o600)).is_ok()
}

/// What the user asked for in this session: the first request and the latest
/// one, redacted. Survives compaction, removed when a new session starts.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct SessionGoal {
    first: String,
    latest: String,
}

const GOAL_MAX_CHARS: usize = 400;

fn remember_goal(state: &Path, clean_prompt: &str) {
    let path = state.with_extension("goal");
    let prompt = truncate_words(&crate::util::collapse_ws(clean_prompt), GOAL_MAX_CHARS);
    let mut goal = read_goal(state).unwrap_or_default();
    if goal.first.is_empty() {
        // A new session: a good moment to drop what old ones left.
        if let Some(dir) = state.parent() {
            prune_session_state(dir);
        }
        goal.first = prompt.clone();
    }
    goal.latest = prompt;
    if let Ok(body) = serde_json::to_string(&goal) {
        write_session_state(&path, &body);
    }
}

fn read_goal(state: &Path) -> Option<SessionGoal> {
    let text = fs::read_to_string(state.with_extension("goal")).ok()?;
    serde_json::from_str(&text).ok()
}

fn session_prompt_path(store: &Store, session_id: &str) -> Option<PathBuf> {
    session_state_path(store, session_id).map(|p| p.with_extension("prompt"))
}

pub(crate) fn session_state_path(store: &Store, session_id: &str) -> Option<PathBuf> {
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

/// Blocks a host puts into a prompt by itself. They are not the user's words.
const HOST_BLOCKS: [&str; 6] = [
    "task-notification",
    "system-reminder",
    "ci-monitor-event",
    "side-sessions-event",
    "local-command-stdout",
    "local-command-caveat",
];

/// The part of a prompt the user wrote: without the blocks the host put in
/// front of it, and empty for an automated notification.
pub(crate) fn user_words(prompt: &str) -> &str {
    let mut rest = prompt.trim();
    if rest.starts_with("[SYSTEM NOTIFICATION - NOT USER INPUT]") {
        return "";
    }
    while let Some(tag) = HOST_BLOCKS.iter().find(|tag| {
        rest.strip_prefix('<')
            .and_then(|r| r.strip_prefix(**tag))
            .is_some_and(|r| r.starts_with(['>', ' ']))
    }) {
        let close = format!("</{tag}>");
        // A block that was cut off has no words of the user after it.
        let Some(end) = rest.find(&close) else {
            return "";
        };
        rest = rest[end + close.len()..].trim_start();
    }
    rest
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
    let state = session_id.and_then(|s| session_state_path(store, s));
    // People paste keys into prompts: only a redacted copy reaches the disk.
    let clean_prompt = crate::redact::redact_secrets(prompt).0;
    if let Some(state) = &state {
        remember_goal(state, &clean_prompt);
    }
    // Remember the prompt so a skill loaded next can learn from it.
    if let Some(path) = session_id.and_then(|s| session_prompt_path(store, s)) {
        write_session_state(&path, &truncate_words(&clean_prompt, 2_000));
    }
    if !store.setting_bool("skills.enabled") {
        return Ok((None, "disabled"));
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
        let mut lines: Vec<&String> = seen.iter().collect();
        lines.sort();
        let body: String = lines.iter().map(|s| format!("{s}\n")).collect();
        write_session_state(path, &body);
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

/// Pointer to indexed names the prompt talks about, unless it spells them out
/// or the agent already searches the index.
fn code_names_note(store: &Store, input: &Value, prompt: &str) -> Result<Option<String>> {
    if prompt.trim_start().starts_with('/')
        || !store.setting_bool("code.enabled")
        || crate::hints::code_tool_used(store, input)
    {
        return Ok(None);
    }
    let Some(project) = hook_cwd(input).and_then(|c| project_for_dir(store, &c).transpose()) else {
        return Ok(None);
    };
    let names = store.names_in_prompt(&project?.id, prompt, 3)?;
    if names.is_empty() || names.iter().any(|n| prompt.contains(&n.name)) {
        return Ok(None);
    }
    let key = format!("names {}", names[0].name);
    if !crate::hints::take(store, input, &key) {
        return Ok(None);
    }
    let list: Vec<String> = names
        .iter()
        .map(|n| {
            let (name, _) = crate::redact::sanitize_line(&n.name);
            let (path, _) = crate::redact::sanitize_line(&n.file_path);
            format!("`{name}` ({path}:{})", n.line)
        })
        .collect();
    Ok(Some(format!(
        "Cortex code index: names that may match this request: {}. Read those lines directly if they fit.\n",
        list.join(", ")
    )))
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

pub(crate) fn empty_git_hooks_path() -> PathBuf {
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

pub(crate) fn git(root: &Path, args: &[&str]) -> Option<String> {
    let out = git_bytes(root, args)?;
    Some(String::from_utf8_lossy(&out).trim().to_string())
}

fn git_bytes(root: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let hooks_path = empty_git_hooks_path();
    let mut cmd = crate::hygiene::git_command(root, &hooks_path);
    cmd.args(args);
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(out.stdout)
}

/// The texts of many `commit:./path` objects from one git process; one that
/// does not exist gives an empty text.
pub(crate) fn git_texts(root: &Path, objects: &[String]) -> Vec<String> {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::process::Stdio;
    let mut out = vec![String::new(); objects.len()];
    // The names go to git one per line.
    let asked: Vec<usize> = (0..objects.len())
        .filter(|i| !objects[*i].contains('\n'))
        .collect();
    let lines: String = asked.iter().map(|i| format!("{}\n", objects[*i])).collect();
    let spawned = crate::hygiene::git_command(root, &empty_git_hooks_path())
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = spawned else {
        return out;
    };
    if let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) {
        // Git answers while it still reads, so a second thread asks.
        let writer = std::thread::spawn(move || stdin.write_all(lines.as_bytes()));
        let mut stdout = BufReader::new(stdout);
        for i in asked {
            let mut head = Vec::new();
            if !stdout.read_until(b'\n', &mut head).is_ok_and(|n| n > 0) {
                break;
            }
            let head = String::from_utf8_lossy(&head);
            // `<id> blob <size>`; `<name> missing` has no text after it.
            let mut words = head.trim_end().rsplitn(3, ' ');
            let (size, kind) = (words.next().map(str::parse::<u64>), words.next());
            let (Some(Ok(size)), Some("blob" | "tree" | "commit" | "tag")) = (size, kind) else {
                continue;
            };
            let mut text = Vec::new();
            if (&mut stdout).take(size + 1).read_to_end(&mut text).is_err() {
                break;
            }
            text.pop();
            if kind == Some("blob") {
                out[i] = String::from_utf8_lossy(&text).into_owned();
            }
        }
        drop(stdout);
        let _ = writer.join();
    }
    let _ = child.wait();
    out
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
    // A linked git worktree nobody opened yet, possibly inside its main
    // checkout: that one may be registered. File paths resolve in the worktree.
    let depth = best.as_ref().map_or(0, |(depth, _)| *depth);
    for dir in cwd
        .ancestors()
        .take_while(|d| d.components().count() > depth)
    {
        let Some(main) = crate::store::main_checkout(dir) else {
            continue;
        };
        let main = main.to_string_lossy();
        let shared = store
            .list_projects()?
            .into_iter()
            .find(|p| p.root_path.as_deref() == Some(&*main));
        if let Some(mut p) = shared {
            p.root_path = Some(dir.to_string_lossy().into_owned());
            return Ok(Some(p));
        }
        break;
    }
    Ok(best.map(|(_, p)| p))
}

/// Short project brief for session start. Returns `None` when the directory
/// has no git repo, registered project or indexed skills; a registered project
/// always gets the capture-reminder brief even before its first memory exists.
pub fn session_start_context(store: &Store, cwd: &Path) -> Result<Option<String>> {
    Ok(session_start_context_labeled(store, cwd, None, false, false)?.0)
}

/// Paths `git status` reports as changed, in git's order.
pub(crate) fn changed_files(cwd: &Path) -> Option<Vec<String>> {
    // `-z` keeps odd names unquoted; a rename is followed by its old path.
    let args = crate::hygiene::git_status_args(cwd, &empty_git_hooks_path())?;
    let raw = git_bytes(cwd, &args)?;
    // Git names the files from the top of the repository.
    let below = cwd
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .and_then(|top| cwd.strip_prefix(top).ok())
        .map(crate::util::path_to_slash)
        .filter(|dir| !dir.is_empty())
        .map(|dir| format!("{dir}/"))
        .unwrap_or_default();
    let mut out = Vec::new();
    let mut fields = raw.split(|b| *b == 0);
    while let Some(field) = fields.next() {
        // Two status bytes, one space, then the path (which may have spaces).
        if field.len() < 4 || field[2] != b' ' {
            continue;
        }
        if field[..2].iter().any(|s| matches!(s, b'R' | b'C')) {
            fields.next();
        }
        let path = String::from_utf8_lossy(&field[3..]);
        out.extend(path.strip_prefix(&below).map(str::to_string));
    }
    Some(out)
}

/// Branch with the number of changed files, when that is known.
pub(crate) fn branch_line(branch: &str, changed: Option<usize>) -> String {
    let branch = crate::redact::sanitize_line(branch).0;
    match changed {
        Some(n) => format!("branch {branch}, {n} changed file(s)"),
        None => format!("branch {branch}"),
    }
}

fn changed_files_line(files: &[String], max: usize) -> String {
    let mut names: Vec<String> = files
        .iter()
        .take(max)
        .map(|f| crate::redact::sanitize_line(f).0)
        .collect();
    if files.len() > max {
        names.push(format!("+{} more", files.len() - max));
    }
    names.join(", ")
}

fn goal_lines(goal: &SessionGoal) -> String {
    let clean = |text: &str| crate::redact::sanitize_line(text).0;
    let mut out = format!("- goal of this session: {}\n", clean(&goal.first));
    if goal.latest != goal.first {
        out.push_str(&format!("- latest request: {}\n", clean(&goal.latest)));
    }
    out
}

/// The newest recorded check of the last day, with its result and age.
fn last_check_line(store: &Store, project_id: &str) -> Result<Option<String>> {
    let Some(check) = store.list_verifications(project_id, 1)?.pop() else {
        return Ok(None);
    };
    let minutes = (now_ms() - check.created_at).max(0) / 60_000;
    if minutes > 24 * 60 {
        return Ok(None);
    }
    let name = crate::redact::sanitize_line(&check.name).0;
    Ok(Some(format!(
        "- last recorded check: {} = {}, {minutes} min ago\n",
        truncate_words(&name, 110),
        check.result
    )))
}

/// Room for commands, changes and the project map in the session brief.
const PROJECT_MAX_CHARS: usize = 1_600;

/// Memory kinds shown to a session, with a label and the most entries of each.
/// Dead ends come first: a long text is cut at its end.
const MEMORY_SECTIONS: [(NodeKind, &str, usize); 3] = [
    (NodeKind::DeadEnd, "dead ends (do not retry)", 3),
    (NodeKind::Decision, "decisions", 5),
    (NodeKind::Task, "open tasks", 3),
];

/// Titles of current memories of one kind. A memory whose file changed since
/// it was written is marked, so it is checked instead of trusted.
fn memory_section(
    store: &Store,
    nodes: &[crate::model::Node],
    root: Option<&str>,
    kind: NodeKind,
    label: &str,
    max: usize,
) -> String {
    let mut out = String::new();
    for n in nodes
        .iter()
        .filter(|n| {
            n.kind == kind
                && n.valid_to.is_none()
                && !crate::model::status_is_invalid(&n.status)
                && !crate::model::tags_mark_secret(&n.tags)
                && !matches!(n.status.as_str(), "done" | "closed" | "completed")
        })
        .take(max)
    {
        if out.is_empty() {
            out.push_str(&format!("- {label}:\n"));
        }
        let (t, _) = crate::redact::sanitize_line(&n.title);
        let stale = if store.node_file_stale_with_root(root, n) {
            " [STALE: its file changed or is gone; verify first]"
        } else {
            ""
        };
        out.push_str(&format!("  - {}{stale}\n", truncate_words(&t, 110)));
    }
    out
}

/// Whole lines of `text` that fit into `max` characters; the first one that
/// does not fit is shortened.
fn fit_lines(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut room = max;
    for line in text.lines() {
        let need = line.chars().count() + 1;
        if need > room {
            let indent = &line[..line.len() - line.trim_start().len()];
            let left = room.saturating_sub(indent.chars().count() + 1);
            if left > 30 {
                out.push_str(indent);
                out.push_str(&truncate_words(line, left));
                out.push('\n');
            }
            break;
        }
        room -= need;
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Instructions for the compaction summary. `None` when nothing is known.
/// The headings are fixed, so that a second compaction finds them again.
fn pre_compact_text(
    store: &Store,
    cwd: &Path,
    state: Option<&Path>,
    input: &Value,
) -> Result<Option<String>> {
    let goal = state
        .and_then(read_goal)
        .map(|g| goal_lines(&g))
        .unwrap_or_default();
    let (mut memory, mut check, mut files) = (String::new(), String::new(), String::new());
    if let Some(changed) = changed_files(cwd).filter(|f| !f.is_empty()) {
        files.push_str(&format!(
            "- files changed but not committed: {}\n",
            changed_files_line(&changed, 20)
        ));
    }
    if let Some(project) = project_for_dir(store, cwd)? {
        store.note_compacted(&project.id, input);
        check = last_check_line(store, &project.id)?.unwrap_or_default();
        let nodes = store.with_shared_memory(&project.id, |id| store.brief_nodes(id))?;
        let root = project.root_path.as_deref();
        for (kind, label, max) in MEMORY_SECTIONS {
            memory.push_str(&memory_section(store, &nodes, root, kind, label, max));
        }
        if let Ok(root) = crate::checkpoint::project_root(&project) {
            let (changed, read) = crate::transcript::touched_files(input, &root);
            for (label, list) in [("changed", changed), ("read", read)] {
                if !list.is_empty() {
                    files.push_str(&format!("- {label}: {}\n", changed_files_line(&list, 15)));
                }
            }
        }
    }
    let sections = [
        ("Goal", goal),
        ("Checks", check),
        ("Decisions and dead ends", memory),
        ("Files", fit_lines(&files, PROJECT_MAX_CHARS)),
    ];
    if sections.iter().all(|(_, text)| text.is_empty()) {
        return Ok(None);
    }
    let facts: String = sections
        .iter()
        .filter(|(_, text)| !text.is_empty())
        .map(|(title, text)| format!("## {title}\n{text}"))
        .collect();
    Ok(Some(format!(
        "Use these headings in the summary and keep the facts below them; they come from Cortex's local records. Add to the lists of an earlier summary instead of replacing them.\n{}## Next step\nAlso keep: what was tried and failed, checks still failing, and the exact next step.",
        fit_lines(&facts, HOOK_MAX_CHARS + PROJECT_MAX_CHARS)
    )))
}

/// Smallest context worth a warning when its prompt cache has expired.
const RESUME_WARN_TOKENS: u64 = 50_000;

/// One line for the user when continuing an old session means paying for the
/// whole context again. Built only from what Claude Code reports; older
/// versions send no such fields and get no message.
fn resume_cost_warning(input: &Value) -> Option<String> {
    let source = input.get("source").and_then(Value::as_str)?;
    if !matches!(source, "resume" | "fork")
        || input
            .get("prompt_cache_likely_expired")
            .and_then(Value::as_bool)
            != Some(true)
    {
        return None;
    }
    let tokens = input.get("context_tokens").and_then(Value::as_u64)?;
    if tokens < RESUME_WARN_TOKENS {
        return None;
    }
    let cost = input
        .get("estimated_cache_write_usd")
        .and_then(Value::as_f64)
        .filter(|usd| usd.is_finite() && *usd >= 0.01)
        .map(|usd| format!(" (about ${usd:.2})"))
        .unwrap_or_default();
    Some(format!(
        "Cortex: the prompt cache of this session has probably expired, so the next message pays for about {}k tokens again{cost}. If you are starting something new, /clear is cheaper; Cortex brings the project brief along.",
        tokens / 1_000
    ))
}

fn session_start_context_labeled(
    store: &Store,
    cwd: &Path,
    goal: Option<&SessionGoal>,
    new_session: bool,
    host_shows_git: bool,
) -> Result<(Option<String>, &'static str)> {
    let mut out =
        String::from("Cortex project brief (from local memory; verify before relying on it):\n");
    let mut useful = false;
    // Has its own room, so it never pushes out dead ends and decisions.
    let mut about = String::new();
    let project = project_for_dir(store, cwd)?;
    // Only set right after compaction: what the summary may have lost.
    if let Some(goal) = goal {
        out.push_str(&goal_lines(goal));
        useful = true;
    }
    if let Some(branch) = git(cwd, &["rev-parse", "--abbrev-ref", "HEAD"]) {
        let changed = changed_files(cwd);
        if !host_shows_git || goal.is_some() {
            let count = changed.as_ref().map(Vec::len);
            out.push_str(&format!("- git: {}\n", branch_line(&branch, count)));
            useful = true;
        }
        if let Some(changed) = changed.filter(|c| goal.is_some() && !c.is_empty()) {
            out.push_str(&format!("  - {}\n", changed_files_line(&changed, 12)));
        }
        if !host_shows_git {
            let log = git(cwd, &["log", "-3", "--format=%h %s"]).unwrap_or_default();
            for l in log.lines() {
                let l = crate::redact::sanitize_line(l).0;
                out.push_str(&format!("  - {}\n", truncate_words(&l, 100)));
            }
        }
    }
    if let Some(project) = project {
        out.push_str(&store.everywhere_lines()?);
        out.push_str(&store.allowed_checks_line(&project.id)?);
        if goal.is_some()
            && let Some(line) = last_check_line(store, &project.id)?
        {
            out.push_str(&line);
        }
        let nodes = store.with_shared_memory(&project.id, |id| store.brief_nodes(id))?;
        let root = project.root_path.as_deref();
        if let Ok(root) = crate::checkpoint::project_root(&project) {
            about = store.project_lines(&project.id, &root, new_session)?;
        }
        // The project's instruction file already says how to use Cortex.
        let told = root.is_some_and(|r| {
            crate::integrations::PROJECT_INSTRUCTION_FILES
                .iter()
                .any(|f| crate::integrations::has_instruction_block(&Path::new(r).join(f)))
        });
        if !told {
            out.push_str("- Record durable findings with Cortex MCP `remember` as you work (capture != belief; secrets redacted); finish with `task` action=finish.\n");
        }
        for (kind, label, max) in MEMORY_SECTIONS {
            out.push_str(&memory_section(store, &nodes, root, kind, label, max));
        }
        if !told {
            out.push_str("- Search more with Cortex MCP `search` / `context_pack` instead of re-reading files.\n");
        }
        useful = true;
    }
    let skills = store.offered_skill_count().unwrap_or(0);
    if skills > 0 {
        out.push_str(&format!(
            "- {skills} skills indexed; Cortex names the relevant ones per prompt, so there is no need to browse the skill list.\n"
        ));
    }
    if !useful {
        return Ok((None, "none"));
    }
    let mut out = fit_lines(&out, HOOK_MAX_CHARS);
    out.push_str(&fit_lines(&about, PROJECT_MAX_CHARS));
    Ok((Some(out), "brief"))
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

pub(crate) fn hook_cwd(input: &Value) -> Option<PathBuf> {
    input
        .get("cwd")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
}

/// Dispatch one hook event from its stdin JSON. Returns the JSON to print (a
/// JSON string means plain text), or `None` to print nothing.
pub fn run_claude_hook(store: &Store, event: &str, input: &Value) -> Result<Option<Value>> {
    let started = std::time::Instant::now();
    let canonical = match event {
        "user-prompt-submit" | "UserPromptSubmit" => "user-prompt-submit",
        "pre-tool-use" | "PreToolUse" => "pre-tool-use",
        "post-tool-use" | "PostToolUse" => "post-tool-use",
        "post-tool-use-failure" | "PostToolUseFailure" => "post-tool-use-failure",
        "session-start" | "SessionStart" => "session-start",
        "pre-compact" | "PreCompact" => "pre-compact",
        other => {
            let err = CortexError::InvalidInput(format!(
                "unknown hook event '{other}' (use user-prompt-submit, pre-tool-use, post-tool-use, post-tool-use-failure, session-start or pre-compact)"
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
            let prompt = user_words(input.get("prompt").and_then(Value::as_str).unwrap_or(""));
            let (ctx, mut label) = user_prompt_context_labeled(store, prompt, session)?;
            let names = code_names_note(store, input, prompt)?;
            if let Some(project) =
                hook_cwd(input).and_then(|c| project_for_dir(store, &c).transpose())
            {
                store.propose_corrections(&project?.id, prompt)?;
            }
            if ctx.is_none() && names.is_some() {
                label = "names";
            }
            let ctx = match (ctx, names) {
                (Some(a), Some(b)) => Some(format!("{a}{b}")),
                (a, b) => a.or(b),
            };
            Ok((
                ctx.map(|c| claude_hook_output("UserPromptSubmit", &c)),
                label,
            ))
        }
        "pre-tool-use" => {
            let saved = crate::tool_hooks::before_tool(store, input)?;
            Ok((None, if saved { "saved" } else { "none" }))
        }
        "post-tool-use" => {
            if learn_from_tool_use(store, input)? {
                return Ok((None, "learned"));
            }
            let note = match crate::tool_hooks::after_tool(store, input, false)? {
                Some(note) => Some(note),
                None => crate::edit_notes::post_tool_file_note(store, input)?,
            };
            let label = if note.is_some() { "note" } else { "none" };
            Ok((note.map(|n| claude_hook_output("PostToolUse", &n)), label))
        }
        "post-tool-use-failure" => {
            let note = crate::tool_hooks::after_tool(store, input, true)?;
            let label = if note.is_some() { "note" } else { "none" };
            let answer = note.map(|n| claude_hook_output("PostToolUseFailure", &n));
            Ok((answer, label))
        }
        "pre-compact" => {
            let Some(cwd) = hook_cwd(input) else {
                return Ok((None, "none"));
            };
            let state = session.and_then(|s| session_state_path(store, s));
            let text = pre_compact_text(store, &cwd, state.as_deref(), input)?;
            let label = if text.is_some() { "recovery" } else { "none" };
            // Plain text, not JSON: Claude Code adds PreCompact stdout to the
            // instructions of the compaction summary.
            Ok((text.map(Value::String), label))
        }
        _ => {
            let source = input.get("source").and_then(Value::as_str).unwrap_or("");
            let state = session.and_then(|s| session_state_path(store, s));
            let mut goal = None;
            if let Some(path) = &state {
                // Compaction drops the suggested skills from the context, so
                // they may be named again; a resumed session still has them.
                if !matches!(source, "resume" | "fork") {
                    let _ = fs::remove_file(path);
                    crate::hints::reset(path);
                }
                match source {
                    "compact" => goal = read_goal(path),
                    "resume" | "fork" => {}
                    _ => {
                        let _ = fs::remove_file(path.with_extension("prompt"));
                        let _ = fs::remove_file(path.with_extension("goal"));
                    }
                }
            }
            let mut answered = String::new();
            if source == "compact"
                && let Some(project) =
                    hook_cwd(input).and_then(|c| project_for_dir(store, &c).ok()?)
                && store.note_compacted(&project.id, input)
            {
                answered.push_str("- The messages from before the compaction can still be searched: Cortex MCP `search` with kind=message.\n");
            }
            let warning = resume_cost_warning(input);
            let Some(cwd) = hook_cwd(input) else {
                return Ok((None, "none"));
            };
            let (ctx, mut label) = session_start_context_labeled(
                store,
                &cwd,
                goal.as_ref(),
                !matches!(source, "resume" | "fork" | "compact"),
                // Claude Code names the event itself and puts the branch and
                // the last commits into its own prompt.
                input.get("hook_event_name").is_some(),
            )?;
            let mut answer = ctx
                .map(|c| c + &answered)
                .map(|c| claude_hook_output("SessionStart", &c));
            if let Some(text) = warning {
                answer.get_or_insert_with(|| json!({}))["systemMessage"] = json!(text);
                label = "resume-cost";
            }
            Ok((answer, label))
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
fn cortex_hook_entries(cortex_cmd: &str, include_read: bool) -> [(&'static str, Value); 6] {
    let post_tools = if include_read {
        "Skill|mcp__cortex__skill|mcp__cortex__code|Bash|Read|Edit|MultiEdit|Write"
    } else {
        "Skill|mcp__cortex__skill|mcp__cortex__code|Bash|Edit|MultiEdit|Write"
    };
    [
        (
            "PostToolUse",
            json!({"matcher": post_tools, "hooks": [{"type": "command", "command": format!("{cortex_cmd} hook post-tool-use"), "timeout": 10}]}),
        ),
        (
            "PostToolUseFailure",
            json!({"matcher": "Bash", "hooks": [{"type": "command", "command": format!("{cortex_cmd} hook post-tool-use-failure"), "timeout": 10}]}),
        ),
        // Waits for the backup, so that it exists before the command runs.
        (
            "PreToolUse",
            json!({"matcher": "Bash", "hooks": [{"type": "command", "command": format!("{cortex_cmd} hook pre-tool-use"), "timeout": 15}]}),
        ),
        (
            "UserPromptSubmit",
            json!({"hooks": [{"type": "command", "command": format!("{cortex_cmd} hook user-prompt-submit"), "timeout": 5}]}),
        ),
        (
            "SessionStart",
            json!({"matcher": "startup|resume|clear|compact|fork", "hooks": [{"type": "command", "command": format!("{cortex_cmd} hook session-start"), "timeout": 5}]}),
        ),
        (
            "PreCompact",
            json!({"hooks": [{"type": "command", "command": format!("{cortex_cmd} hook pre-compact"), "timeout": 5}]}),
        ),
    ]
}

/// The program of a `<program> hook <event>` command when it is named Cortex:
/// `cortex`, `"/a b/cortex"`, `cortex.exe`. Events are not checked, so entries
/// of older versions match; anything more than those three words does not.
pub(crate) fn cortex_hook_program(command: &str) -> Option<&str> {
    let (program, event) = command.trim().rsplit_once(" hook ")?;
    if event.is_empty() || !event.chars().all(|c| c.is_ascii_lowercase() || c == '-') {
        return None;
    }
    // Within single quotes a shell reads every character as it is.
    let literal = program
        .strip_prefix('\'')
        .and_then(|p| p.strip_suffix('\''));
    let double = program.strip_prefix('"').and_then(|p| p.strip_suffix('"'));
    let quoted = literal.or(double);
    let program = quoted.unwrap_or(program);
    let odd = |c: char| match literal {
        Some(_) => matches!(c, '\'' | '\n'),
        None if double.is_some() => matches!(c, '$' | '`' | '"' | '\n'),
        None => ";|&$`<>\"\n '".contains(c),
    };
    let name = program.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
    (matches!(name.as_str(), "cortex" | "cortex.exe") && !program.contains(odd)).then_some(program)
}

fn is_cortex_hook(hook: &Value) -> bool {
    hook.get("command")
        .and_then(Value::as_str)
        .is_some_and(|c| cortex_hook_program(c).is_some())
}

/// Take the Cortex hooks out of an event list. A group keeps the hooks the
/// user put next to them; only a group left empty goes away.
fn drop_cortex_hooks(groups: &mut Vec<Value>) {
    groups.retain_mut(|group| {
        let Some(hooks) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
            return true;
        };
        let before = hooks.len();
        hooks.retain(|h| !is_cortex_hook(h));
        hooks.len() == before || !hooks.is_empty()
    });
}

/// Whether the Cortex hooks in a settings file are there and up to date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookState {
    Missing,
    Outdated,
    Current,
}

/// Compare a settings file with what `cortex hook install` would write.
/// `file_notes` is the setting that needs the Read event.
pub fn claude_hook_state(existing: &str, cortex_cmd: &str, file_notes: bool) -> Result<HookState> {
    let root = parse_settings(existing)?;
    let installed = root
        .get("hooks")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|events| events.values())
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|group| group.get("hooks").and_then(Value::as_array))
        .flatten()
        .any(is_cortex_hook);
    if !installed {
        return Ok(HookState::Missing);
    }
    // An extra Read event does no harm; a missing one makes the setting mute.
    let (_, changed_read) = merge_claude_hooks_inner(existing, cortex_cmd, true)?;
    let (_, changed) = merge_claude_hooks_inner(existing, cortex_cmd, false)?;
    Ok(if changed_read && (changed || file_notes) {
        HookState::Outdated
    } else {
        HookState::Current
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
    merge_claude_hooks_inner(existing, cortex_cmd, false)
}

/// Like [`merge_claude_hooks`], optionally matching Read so `hooks.file_notes`
/// can note a file when the agent reads it. Off keeps the installed file
/// byte-for-byte the same as before.
pub fn merge_claude_hooks_with_read(
    existing: &str,
    cortex_cmd: &str,
    include_read: bool,
) -> Result<(String, bool)> {
    merge_claude_hooks_inner(existing, cortex_cmd, include_read)
}

fn merge_claude_hooks_inner(
    existing: &str,
    cortex_cmd: &str,
    include_read: bool,
) -> Result<(String, bool)> {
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
    let hooks = hooks.as_object_mut().expect("object");
    let entries = cortex_hook_entries(cortex_cmd, include_read);
    for (event, entry) in &entries {
        let list = hooks.entry(*event).or_insert_with(|| json!([]));
        let Some(groups) = list.as_array_mut() else {
            return Err(CortexError::InvalidInput(format!(
                "`hooks.{event}` is not an array"
            )));
        };
        // Already right: keep its place, so a second run changes no byte.
        if groups.contains(entry) {
            let place = groups.iter().position(|g| g == entry).unwrap_or(0);
            let mut rest = groups.split_off(place + 1);
            drop_cortex_hooks(&mut rest);
            let current = groups.pop();
            drop_cortex_hooks(groups);
            groups.extend(current);
            groups.append(&mut rest);
            continue;
        }
        drop_cortex_hooks(groups);
        groups.push(entry.clone());
    }
    // Events an older Cortex used and this one does not.
    hooks.retain(|event, list| {
        if entries.iter().any(|(e, _)| e == event) {
            return true;
        }
        let Some(groups) = list.as_array_mut() else {
            return true;
        };
        let before = groups.len();
        drop_cortex_hooks(groups);
        groups.len() == before || !groups.is_empty()
    });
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
                let before = arr.len();
                drop_cortex_hooks(arr);
                if arr.is_empty() && before > 0 {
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
    fn hooks_next_to_a_cortex_hook_stay() {
        let existing = r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[
            {"type":"command","command":"/old/cortex hook pre-tool-use"},
            {"type":"command","command":"my-guard"}]}],
            "Stop":[{"hooks":[{"type":"command","command":"cortex hook stop"}]}]}}"#;
        let (merged, _) = merge_claude_hooks(existing, "cortex").unwrap();
        let v: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(
            v["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
            "my-guard"
        );
        assert_eq!(v["hooks"]["PreToolUse"].as_array().unwrap().len(), 2);
        assert!(
            v["hooks"].get("Stop").is_none(),
            "old event entry is cleaned"
        );
        let (removed, _) = remove_claude_hooks(existing).unwrap();
        assert!(removed.contains("my-guard") && !removed.contains("cortex hook"));
    }

    #[test]
    fn installing_twice_changes_no_byte_for_any_install_path() {
        for cmd in ["cortex", "\"/opt/my apps/cortex\"", r"C:\tools\cortex.exe"] {
            let (first, _) = merge_claude_hooks("{}", cmd).unwrap();
            assert_eq!(
                claude_hook_state(&first, cmd, false).unwrap(),
                HookState::Current
            );
            let (second, changed) = merge_claude_hooks(&first, cmd).unwrap();
            assert!(!changed, "{cmd}");
            assert_eq!(first, second);
            let (removed, _) = remove_claude_hooks(&first).unwrap();
            assert_eq!(removed.trim(), "{}", "{cmd}");
        }
        // A hook of the user added after ours does not make it look outdated.
        let (first, _) = merge_claude_hooks("{}", "cortex").unwrap();
        let mut v: Value = serde_json::from_str(&first).unwrap();
        v["hooks"]["PreToolUse"]
            .as_array_mut()
            .unwrap()
            .push(json!({"hooks": []}));
        assert_eq!(
            claude_hook_state(&v.to_string(), "cortex", false).unwrap(),
            HookState::Current
        );
        assert_eq!(
            claude_hook_state(&v.to_string(), "/new/cortex", false).unwrap(),
            HookState::Outdated
        );
        assert_eq!(
            claude_hook_state("", "cortex", false).unwrap(),
            HookState::Missing
        );
    }

    #[test]
    fn invalid_settings_are_refused() {
        assert!(merge_claude_hooks("[1,2]", "cortex").is_err());
        assert!(merge_claude_hooks("{not json", "cortex").is_err());
        assert!(merge_claude_hooks(r#"{"hooks":[]}"#, "cortex").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn changed_files_keeps_spaces_and_skips_paths_outside_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let sub = root.join("packages/app");
        fs::create_dir_all(sub.join("src")).unwrap();
        let ok = std::process::Command::new("git")
            .current_dir(&root)
            .args(["init", "-q"])
            .status()
            .unwrap();
        assert!(ok.success());
        fs::write(sub.join("src/a  b.rs"), "x").unwrap();
        fs::write(sub.join("src/ lead.rs "), "x").unwrap();
        fs::write(root.join(" lead.rs "), "x").unwrap();
        fs::write(root.join("outside.txt"), "x").unwrap();
        let ok = std::process::Command::new("git")
            .current_dir(&root)
            .args(["add", "-A"])
            .status()
            .unwrap();
        assert!(ok.success());
        let changed = changed_files(&sub).unwrap();
        assert!(changed.contains(&"src/a  b.rs".to_string()), "{changed:?}");
        assert!(
            changed.contains(&"src/ lead.rs ".to_string()),
            "{changed:?}"
        );
        assert!(
            changed.iter().all(|p| !p.contains("outside")),
            "{changed:?}"
        );
        let top = changed_files(&root).unwrap();
        assert!(top.contains(&" lead.rs ".to_string()), "{top:?}");
    }

    #[test]
    fn reader_hook_is_added_only_when_requested_and_state_accepts_both() {
        let (plain, _) = merge_claude_hooks("{}", "cortex").unwrap();
        let (with_read, _) = merge_claude_hooks_with_read("{}", "cortex", true).unwrap();
        let plain_v: Value = serde_json::from_str(&plain).unwrap();
        let read_v: Value = serde_json::from_str(&with_read).unwrap();
        assert!(
            !plain_v["hooks"]["PostToolUse"][0]["matcher"]
                .as_str()
                .unwrap()
                .contains("Read")
        );
        assert!(
            read_v["hooks"]["PostToolUse"][0]["matcher"]
                .as_str()
                .unwrap()
                .contains("Read")
        );
        assert_eq!(
            claude_hook_state(&with_read, "cortex", false).unwrap(),
            HookState::Current
        );
        assert_eq!(
            claude_hook_state(&plain, "cortex", true).unwrap(),
            HookState::Outdated,
            "the setting is on but Claude Code never reports reads"
        );
        let (again, changed) = merge_claude_hooks_with_read(&with_read, "cortex", true).unwrap();
        assert!(!changed);
        assert_eq!(again, with_read);
        let (removed, _) = remove_claude_hooks(&with_read).unwrap();
        assert_eq!(removed.trim(), "{}");
    }
}
