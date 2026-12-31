//! Composite task loop core: `task start` (project briefing + budgeted context
//! pack) and `task finish` (verification + memory batch + read-only hygiene).
//!
//! Every section is isolated: one failing section is reported in
//! `sections_failed` and as a redacted error line, yet the remaining sections
//! still run. Outputs stay bounded, local-only and deterministic.

use std::path::Path;
use std::process::Output;

use serde::{Deserialize, Serialize};

use rusqlite::OptionalExtension;

use crate::checkpoint::{Verification, project_root};
use crate::context::{
    ContextPackOptions, DEFAULT_CONTEXT_BUDGET, MAX_CONTEXT_BUDGET, MIN_CONTEXT_BUDGET,
};
use crate::error::{CortexError, Result};
use crate::hygiene::format_report_compact;
use crate::model::RememberInput;
use crate::redact::{redact_secrets, sanitize_untrusted, strip_control_chars};
use crate::store::Store;
use crate::util::{collapse_ws, iso_from_ms, now_ms, truncate_chars, truncate_words};

const MAX_ERROR_CHARS: usize = 240;
const MAX_GIT_LOG_LINES: usize = 3;
const MAX_DISPLAY_LINES: usize = 24;
const MAX_DONE_WHEN: usize = 8;
const MAX_DONE_WHEN_CHARS: usize = 300;

/// Input for the composite `task start` operation.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskStartOptions {
    #[serde(default)]
    pub task: String,
    /// Same clamping as context packs: 0 -> default, otherwise MIN..=MAX.
    #[serde(default)]
    pub budget_tokens: usize,
    #[serde(default)]
    pub focus_files: Vec<String>,
    /// Up to eight short "done when" lines stored in the task memory's meta.
    #[serde(default)]
    pub done_when: Vec<String>,
    /// Preview keeps the pack out of analytics and savings events.
    #[serde(default)]
    pub preview: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskStartReport {
    pub text: String,
    pub project_id: String,
    pub root: String,
    pub git_branch: Option<String>,
    pub git_dirty: Option<usize>,
    pub pack_tokens_est: usize,
    pub pack_items: usize,
    pub pack_omitted: usize,
    pub latest_checkpoint_id: Option<String>,
    pub latest_verification: Option<String>,
    pub pending_review: usize,
    pub sections_failed: Vec<String>,
}

/// Input for the composite `task finish` operation.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskFinishOptions {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub result: Option<String>,
    #[serde(default)]
    pub checkpoint_id: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub auto_revert: Option<bool>,
    #[serde(default)]
    pub memories: Vec<RememberInput>,
    #[serde(default)]
    pub skip_hygiene: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskAcceptanceItem {
    pub item: String,
    /// Id and name of a passing check since the start whose text mentions the
    /// item. A hint for the reader, not a proof.
    pub matching_check: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskFinishReport {
    pub text: String,
    pub verification_id: Option<String>,
    pub verification_result: Option<String>,
    pub remembered: usize,
    pub remember_pending: usize,
    pub remember_failed: usize,
    pub memory_ids: Vec<String>,
    pub hygiene_summary: Option<String>,
    /// What changed, in words for somebody who does not read code.
    pub summary: Option<String>,
    #[serde(default)]
    pub acceptance: Vec<TaskAcceptanceItem>,
    pub sections_failed: Vec<String>,
}

fn push_failed(sections: &mut Vec<String>, name: &str) {
    if !sections.iter().any(|s| s == name) {
        sections.push(name.to_string());
    }
}

/// Redact, strip control/bidi characters, neutralise stored prompt-injection
/// markers and clamp to a short single-line label.
fn safe_text(raw: &str, max_chars: usize) -> String {
    let (redacted, _) = redact_secrets(raw);
    let stripped = strip_control_chars(&redacted);
    let (clean, _) = sanitize_untrusted(&stripped);
    truncate_chars(clean.trim(), max_chars)
}

fn safe_error(err: &CortexError) -> String {
    safe_text(&err.to_string(), MAX_ERROR_CHARS)
}

fn clean_done_when(lines: &[String]) -> Result<Vec<String>> {
    if lines.len() > MAX_DONE_WHEN {
        return Err(CortexError::validation(format!(
            "at most {MAX_DONE_WHEN} done-when lines"
        )));
    }
    let mut out = Vec::with_capacity(lines.len());
    for raw in lines {
        let collapsed = collapse_ws(raw.trim());
        if collapsed.is_empty() {
            return Err(CortexError::validation("done-when line must not be empty"));
        }
        if collapsed.chars().count() > MAX_DONE_WHEN_CHARS {
            return Err(CortexError::validation(format!(
                "done-when line too long (max {MAX_DONE_WHEN_CHARS} chars)"
            )));
        }
        let clean = safe_text(&collapsed, MAX_DONE_WHEN_CHARS);
        if clean.is_empty() {
            return Err(CortexError::validation("done-when line must not be empty"));
        }
        out.push(clean);
    }
    Ok(out)
}

/// Stored as `doneWhen` in the meta of a task memory.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DoneWhen {
    started_at: i64,
    items: Vec<String>,
}

const MATCH_STOP_WORDS: &[&str] = &[
    "the",
    "a",
    "an",
    "to",
    "of",
    "and",
    "or",
    "is",
    "are",
    "be",
    "been",
    "being",
    "when",
    "done",
    "it",
    "this",
    "that",
    "with",
    "for",
    "on",
    "in",
    "at",
    "by",
    "from",
    "as",
    "run",
    "runs",
    "pass",
    "passes",
    "passed",
    "passing",
    "succeed",
    "succeeds",
    "success",
    "successfully",
    "work",
    "works",
    "working",
];

fn match_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            current.push(ch.to_ascii_lowercase());
        } else if !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words.retain(|w| w.chars().count() >= 2 && !MATCH_STOP_WORDS.contains(&w.as_str()));
    words
}

fn same_word(a: &str, b: &str) -> bool {
    a == b
        || (a.chars().count() >= 3
            && b.chars().count() >= 3
            && (a.starts_with(b) || b.starts_with(a)))
}

fn check_mentions_item(item: &str, check: &str) -> bool {
    let item_words = match_words(item);
    if item_words.is_empty() {
        return false;
    }
    let check_words = match_words(check);
    item_words
        .iter()
        .all(|word| check_words.iter().any(|other| same_word(word, other)))
}

fn check_text(verification: &Verification) -> String {
    format!(
        "{} {} {} pass",
        verification.name,
        verification.command.as_deref().unwrap_or(""),
        verification.notes.as_deref().unwrap_or("")
    )
}

fn run_git(root: &Path, args: &[&str]) -> std::io::Result<Output> {
    let hooks_path = crate::hooks::empty_git_hooks_path();
    let mut cmd = crate::hygiene::git_command(root, &hooks_path);
    cmd.args(args);
    cmd.output()
}

/// `Ok(None)` means git ran but the query was not applicable (for example,
/// not a repository); `Err` is a spawn failure.
fn git_query(root: &Path, args: &[&str]) -> std::result::Result<Option<String>, String> {
    match run_git(root, args) {
        Ok(out) if out.status.success() => Ok(Some(
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
        )),
        Ok(_) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

struct GitSummary {
    branch: Option<String>,
    dirty: Option<usize>,
    log: Vec<String>,
    error: Option<String>,
}

fn note_err(slot: &mut Option<String>, error: String) {
    if slot.is_none() {
        *slot = Some(error);
    }
}

fn git_summary(root: &Path) -> GitSummary {
    let mut error = None;

    let branch_raw = match git_query(root, &["rev-parse", "--abbrev-ref", "HEAD"]) {
        Ok(found)
            if found
                .as_deref()
                .is_some_and(|b| !b.is_empty() && b != "HEAD") =>
        {
            found
        }
        Ok(_) => match git_query(root, &["symbolic-ref", "--short", "HEAD"]) {
            Ok(found) => found,
            Err(e) => {
                note_err(&mut error, e);
                None
            }
        },
        Err(e) => {
            note_err(&mut error, e);
            None
        }
    };
    let branch = branch_raw
        .map(|b| safe_text(&b, 120))
        .filter(|b| !b.is_empty());

    let dirty = crate::hooks::changed_files(root).map(|files| files.len());

    let log = match git_query(root, &["log", "-3", "--format=%h %s"]) {
        Ok(Some(out)) => out
            .lines()
            .filter(|line| !line.trim().is_empty())
            .take(MAX_GIT_LOG_LINES)
            .map(|line| {
                let clean = safe_text(line, 160);
                truncate_words(&clean, 100)
            })
            .collect(),
        Ok(None) => Vec::new(),
        Err(e) => {
            note_err(&mut error, e);
            Vec::new()
        }
    };

    GitSummary {
        branch,
        dirty,
        log,
        error,
    }
}

fn format_verification_summary(v: &Verification) -> String {
    let mut out = format!("{} {} [{}]", v.result, safe_text(&v.name, 100), v.id);
    if let Some(cp) = v
        .checkpoint_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.push_str(&format!(" (checkpoint {cp})"));
    }
    if v.auto_reverted {
        out.push_str(" (auto-reverted)");
    }
    if let Some(summary) = &v.rollback_summary {
        out.push_str(&format!(" — {}", safe_text(summary, 300)));
    }
    out
}

impl Store {
    /// Build a compact task-start briefing: project/root, safe git status,
    /// optional code-index counts, latest checkpoint/verification, pending
    /// review count and a budgeted context pack (recorded unless `preview`).
    pub fn task_start(&self, project_id: &str, opts: &TaskStartOptions) -> Result<TaskStartReport> {
        let project = self.require_project(project_id)?;
        let root = project_root(&project)?;
        let task = opts.task.trim().to_string();
        let done_when = clean_done_when(&opts.done_when)?;
        let started_at = now_ms();
        let budget = if opts.budget_tokens == 0 {
            DEFAULT_CONTEXT_BUDGET
        } else {
            opts.budget_tokens
                .clamp(MIN_CONTEXT_BUDGET, MAX_CONTEXT_BUDGET)
        };

        let mut sections_failed: Vec<String> = Vec::new();
        let mut errors: Vec<(String, String)> = Vec::new();
        let mut text = String::new();
        text.push_str("Cortex task start\n");
        text.push_str(&format!(
            "project: {} ({})\n",
            safe_text(&project.name, 120),
            project.id
        ));
        text.push_str(&format!(
            "root: {}\n",
            safe_text(&root.to_string_lossy(), 400)
        ));

        // --- git (read-only, empty hooks path, safe config) -----------------
        let git = git_summary(&root);
        if let Some(err) = &git.error {
            push_failed(&mut sections_failed, "git");
            errors.push(("git".into(), safe_text(err, MAX_ERROR_CHARS)));
        }
        let git_branch = git.branch.clone();
        let git_dirty = git.dirty;
        if git.branch.is_none() && git.dirty.is_none() && git.log.is_empty() {
            text.push_str("git: unavailable\n");
        } else {
            let branch_label = git
                .branch
                .clone()
                .unwrap_or_else(|| "(detached)".to_string());
            let line = crate::hooks::branch_line(&branch_label, git.dirty);
            text.push_str(&format!("git: {line}\n"));
            for line in &git.log {
                text.push_str(&format!("  - {line}\n"));
            }
        }

        match self.everywhere_lines() {
            Ok(lines) => text.push_str(&lines),
            Err(e) => {
                push_failed(&mut sections_failed, "everywhere");
                errors.push(("everywhere".into(), safe_error(&e)));
            }
        }

        // --- context pack ---------------------------------------------------
        let mut pack_tokens_est = 0usize;
        let mut pack_items = 0usize;
        let mut pack_omitted = 0usize;
        let mut pack_text: Option<String> = None;
        let pack_opts = ContextPackOptions {
            record: !opts.preview,
            ..Default::default()
        };
        // Without a task there is nothing to choose memories by, but the state
        // of the project is still worth an answer.
        let pack = (!task.is_empty()).then(|| {
            self.with_shared_memory(project_id, |id| {
                self.build_context_pack_with(id, &task, budget, &opts.focus_files, &pack_opts)
            })
        });
        match pack.transpose() {
            Ok(None) => {}
            Ok(Some(pack)) => {
                pack_tokens_est = pack.tokens_est;
                pack_items = pack.items_count;
                pack_omitted = pack.omitted_count;
                pack_text = Some(pack.text);
            }
            Err(e) => {
                push_failed(&mut sections_failed, "context_pack");
                errors.push(("context_pack".into(), safe_error(&e)));
            }
        }

        // --- latest checkpoint ---------------------------------------------
        let mut latest_checkpoint_id = None;
        let checkpoint_line = match self.list_checkpoints(project_id, 1) {
            Ok(list) => match list.first() {
                Some(cp) => {
                    latest_checkpoint_id = Some(cp.id.clone());
                    format!(
                        "latest checkpoint: {} ({}) — {} file(s), label {}",
                        cp.id,
                        safe_text(&cp.kind, 40),
                        cp.file_count,
                        safe_text(&cp.label, 80)
                    )
                }
                None => "latest checkpoint: none".to_string(),
            },
            Err(e) => {
                push_failed(&mut sections_failed, "checkpoint");
                errors.push(("checkpoint".into(), safe_error(&e)));
                "latest checkpoint: unavailable".to_string()
            }
        };

        // --- latest verification -------------------------------------------
        let mut latest_verification = None;
        let verification_line = match self.list_verifications(project_id, 1) {
            Ok(list) => match list.first() {
                Some(v) => {
                    let summary = format_verification_summary(v);
                    latest_verification = Some(summary.clone());
                    format!("latest verification: {summary}")
                }
                None => "latest verification: none".to_string(),
            },
            Err(e) => {
                push_failed(&mut sections_failed, "verification");
                errors.push(("verification".into(), safe_error(&e)));
                "latest verification: unavailable".to_string()
            }
        };

        // --- pending review count (no payloads) -----------------------------
        let mut pending_review = 0usize;
        let review_line = match self.with_shared_memory(project_id, |id| self.review_counts(id)) {
            Ok(counts) => {
                pending_review = counts.pending.max(0) as usize;
                format!("pending review: {pending_review}")
            }
            Err(e) => {
                push_failed(&mut sections_failed, "review");
                errors.push(("review".into(), safe_error(&e)));
                "pending review: unavailable".to_string()
            }
        };

        // --- optional code-index stats --------------------------------------
        let mut code_line = None;
        if self.setting_bool("code.enabled") {
            match self.code_stats(project_id) {
                Ok(stats) => {
                    if stats.files > 0 {
                        code_line = Some(format!(
                            "code index: {} files, {} symbols, {} edges",
                            stats.files, stats.symbols, stats.edges
                        ));
                    }
                }
                Err(e) => {
                    push_failed(&mut sections_failed, "code_index");
                    errors.push(("code_index".into(), safe_error(&e)));
                }
            }
        }

        // --- task memory with acceptance lines ----------------------------
        // A preview writes nothing.
        if !task.is_empty() && !done_when.is_empty() && !opts.preview {
            let title = safe_text(&task, 160);
            let content = format!(
                "{task}\n\nDone when:\n{}\n\nStarted: {}",
                done_when
                    .iter()
                    .map(|line| format!("- {line}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
                iso_from_ms(started_at)
            );
            let input = RememberInput {
                kind: Some("task".into()),
                title,
                content,
                status: Some("in_progress".into()),
                meta: Some(serde_json::json!({
                    "doneWhen": DoneWhen { started_at, items: done_when.clone() }
                })),
                ..Default::default()
            };
            match self.with_shared_memory(project_id, |id| self.remember(id, input)) {
                Ok(_) => text.push_str(&format!("done when: {} line(s)\n", done_when.len())),
                Err(e) => {
                    push_failed(&mut sections_failed, "task");
                    errors.push(("task".into(), safe_error(&e)));
                }
            }
        }

        if let Some(line) = &code_line {
            text.push_str(line);
            text.push('\n');
        }
        text.push_str(&checkpoint_line);
        text.push('\n');
        text.push_str(&verification_line);
        text.push('\n');
        text.push_str(&review_line);
        text.push('\n');
        match &pack_text {
            Some(pack) => {
                text.push_str(&format!(
                    "context pack: {pack_tokens_est} tokens est, {pack_items} item(s), {pack_omitted} omitted (budget {budget})\n"
                ));
                text.push_str(pack.trim_end());
                text.push('\n');
            }
            None if task.is_empty() => {
                text.push_str("context pack: none, because no task text was given\n");
            }
            None => {
                text.push_str(&format!("context pack: unavailable (budget {budget})\n"));
            }
        }
        if self.setting_bool("code.enabled") && self.setting_bool(crate::dependents::SETTING) {
            match self.dependents_note(project_id, &task) {
                Ok(Some(note)) => text.push_str(&format!("{note}\n")),
                Ok(None) => {}
                Err(e) => {
                    push_failed(&mut sections_failed, "code_index");
                    errors.push(("code_index".into(), safe_error(&e)));
                }
            }
        }
        if !errors.is_empty() {
            text.push_str("\nsection errors:\n");
            for (section, message) in &errors {
                text.push_str(&format!("- {section}: {message}\n"));
            }
        }
        text.push_str(
            "\nhint: end with one task action=finish: the check you ran, and items[] only for what the code does not show.",
        );

        Ok(TaskStartReport {
            text,
            project_id: project.id,
            root: root.to_string_lossy().to_string(),
            git_branch,
            git_dirty,
            pack_tokens_est,
            pack_items,
            pack_omitted,
            latest_checkpoint_id,
            latest_verification,
            pending_review,
            sections_failed,
        })
    }

    /// The newest open task memory with "done when" lines: its id, its title
    /// and, per line, a passing check since the start whose text mentions it.
    fn task_acceptance(
        &self,
        project_id: &str,
    ) -> Result<Option<(String, String, Vec<TaskAcceptanceItem>)>> {
        let found = self.with_shared_memory(project_id, |id| {
            let mut stmt = self.conn().prepare_cached(
                "SELECT id, title, json_extract(meta, '$.doneWhen') FROM nodes
                 WHERE project_id = ?1 AND kind = 'task' AND valid_to IS NULL
                   AND status IN ('open', 'in_progress', 'active')
                   AND json_extract(meta, '$.doneWhen.startedAt') IS NOT NULL
                 ORDER BY json_extract(meta, '$.doneWhen.startedAt') DESC, seq DESC LIMIT 1",
            )?;
            Ok(stmt
                .query_row([id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })
                .optional()?)
        })?;
        let Some((id, title, meta)) = found else {
            return Ok(None);
        };
        let done_when: DoneWhen = serde_json::from_str(&meta)?;
        let checks = self.list_verifications(project_id, 200)?;
        let passing: Vec<&Verification> = checks
            .iter()
            .filter(|v| v.result == "pass" && v.created_at >= done_when.started_at)
            .collect();
        let items = done_when
            .items
            .into_iter()
            .map(|item| {
                let matching_check = passing
                    .iter()
                    .find(|check| check_mentions_item(&item, &check_text(check)))
                    .map(|check| {
                        let seen = if crate::checks::was_observed(check) {
                            ""
                        } else {
                            " (reported, not seen by Cortex)"
                        };
                        format!("{} {}{seen}", check.id, safe_text(&check.name, 80))
                    });
                TaskAcceptanceItem {
                    item,
                    matching_check,
                }
            })
            .collect();
        Ok(Some((id, title, items)))
    }

    /// Run the composite task-finish loop: optional verification (with the
    /// existing auto-revert semantics), sequential memory batch respecting the
    /// review setting/capture flags, and a read-only hygiene scan.
    pub fn task_finish(
        &self,
        project_id: &str,
        opts: &TaskFinishOptions,
    ) -> Result<TaskFinishReport> {
        let project = self.require_project(project_id)?;

        let mut sections_failed: Vec<String> = Vec::new();
        let mut errors: Vec<(String, String)> = Vec::new();

        // --- verification ---------------------------------------------------
        let mut verification_id = None;
        let mut verification_result = None;
        let was_not_run = opts
            .result
            .as_deref()
            .is_some_and(|r| r.trim().eq_ignore_ascii_case(crate::checks::NOT_RUN));
        let verification_section = if was_not_run {
            format!(
                "verification: {}",
                self.note_not_run(project_id, opts.name.as_deref(), opts.command.as_deref())?
            )
        } else if let Some(result) = opts.result.as_deref() {
            // A result without a name is not worth another round trip.
            let given = |text: &Option<String>| {
                let text = collapse_ws(text.as_deref()?);
                (!text.is_empty()).then(|| truncate_chars(&text, 80))
            };
            let name = given(&opts.name)
                .or_else(|| given(&opts.command))
                .unwrap_or_else(|| "task check".into());
            match self.record_verification(
                project_id,
                opts.checkpoint_id.as_deref(),
                &name,
                opts.command.as_deref(),
                result,
                opts.notes.as_deref(),
                opts.auto_revert,
            ) {
                Ok(outcome) => {
                    let v = outcome.verification;
                    verification_id = Some(v.id.clone());
                    verification_result = Some(v.result.clone());
                    let mut section = format!(
                        "verification: {} — {} [{}]",
                        v.result,
                        safe_text(&v.name, 100),
                        v.id
                    );
                    if v.result == "pass" && !crate::checks::was_observed(&v) {
                        section.push_str(&format!("\n{}", crate::checks::UNSEEN_PASS));
                    }
                    if let Some(cp) = v
                        .checkpoint_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        section.push_str(&format!("\n  checkpoint: {cp}"));
                    }
                    if let Some(summary) = &v.rollback_summary {
                        section.push_str(&format!("\n  {}", safe_text(summary, 400)));
                    } else if v.result == crate::checks::NO_EVIDENCE {
                        section.push_str(&format!(
                            "\n  not a pass: {}",
                            safe_text(v.notes.as_deref().unwrap_or_default(), 300)
                        ));
                    } else if v.result != "pass" {
                        let has_checkpoint = opts
                            .checkpoint_id
                            .as_deref()
                            .map(str::trim)
                            .is_some_and(|s| !s.is_empty());
                        if opts.auto_revert == Some(false) {
                            section.push_str(
                                "\n  note: auto-revert disabled; workspace not rolled back",
                            );
                        } else if !has_checkpoint {
                            section.push_str(
                                "\n  warning: no checkpoint linked; workspace was not auto-rolled back",
                            );
                        }
                    }
                    section
                }
                Err(e) => {
                    push_failed(&mut sections_failed, "verification");
                    errors.push(("verification".into(), safe_error(&e)));
                    "verification: not recorded (see section errors)".to_string()
                }
            }
        } else {
            "verification: not recorded (no result provided)".to_string()
        };

        // --- memories (sequential, same review semantics as MCP remember) ---
        let mut remembered = 0usize;
        let mut remember_pending = 0usize;
        let mut remember_failed = 0usize;
        let mut memory_ids: Vec<String> = Vec::new();
        let mut memory_lines: Vec<String> = Vec::new();
        let review_setting = self.setting_bool("capture.review");
        for (idx, input) in opts.memories.iter().enumerate() {
            let mut item = input.clone();
            item.capture = review_setting || item.capture;
            match self.with_shared_memory(project_id, |id| self.remember(id, item)) {
                // A person refused this text before; it stays hidden.
                Ok(outcome) if outcome.review_state == "rejected" => {
                    remember_failed += 1;
                    let message = format!(
                        "item #{}: rejected in the review queue before ([{}]), so it stays hidden",
                        idx + 1,
                        outcome.node.id
                    );
                    errors.push(("remember".into(), message));
                }
                Ok(outcome) => {
                    remembered += 1;
                    if outcome.review_state == "pending" {
                        remember_pending += 1;
                    }
                    memory_ids.push(outcome.node.id.clone());
                    let mut line = format!(
                        "- [{}] {}/{} — {}",
                        outcome.node.id,
                        outcome.node.kind.as_str(),
                        outcome.node.status,
                        safe_text(&outcome.node.title, 100)
                    );
                    if outcome.deduped {
                        line.push_str(" (deduped)");
                    }
                    if outcome.review_state == "pending" {
                        line.push_str(" (pending review)");
                    }
                    memory_lines.push(line);
                }
                Err(e) => {
                    remember_failed += 1;
                    let message = format!("item #{}: {}", idx + 1, safe_error(&e));
                    errors.push(("remember".into(), message));
                }
            }
        }
        if remember_failed > 0 {
            push_failed(&mut sections_failed, "remember");
        }

        // --- read-only hygiene scan -----------------------------------------
        let mut hygiene_summary = None;
        let hygiene_section = if opts.skip_hygiene {
            "hygiene: skipped".to_string()
        } else {
            match self.hygiene_scan_split(project_id) {
                // Old findings elsewhere would come back after every task.
                Ok((report, older)) => {
                    let mut summary = if report.issues.is_empty() && older > 0 {
                        String::from("nothing in the changed files\n")
                    } else {
                        format_report_compact(&report)
                    };
                    if older > 0 {
                        summary.push_str(&format!(
                            "{older} finding(s) in unchanged files: `hygiene` action=scan\n"
                        ));
                    }
                    hygiene_summary = Some(summary.clone());
                    format!("hygiene:\n{}", summary.trim_end())
                }
                Err(e) => {
                    push_failed(&mut sections_failed, "hygiene");
                    errors.push(("hygiene".into(), safe_error(&e)));
                    "hygiene: unavailable (see section errors)".to_string()
                }
            }
        };

        // --- what changed, for the person ---------------------------------
        let summary = project_root(&project)
            .and_then(|root| self.plain_summary(project_id, &root, opts))
            .unwrap_or_else(|e| {
                push_failed(&mut sections_failed, "summary");
                errors.push(("summary".into(), safe_error(&e)));
                None
            });

        // --- "done when" lines of the open task ---------------------------
        let mut acceptance = Vec::new();
        let mut acceptance_section = String::new();
        match self.task_acceptance(project_id) {
            Ok(None) => {}
            Ok(Some((id, title, items))) => {
                acceptance_section = format!("done when ({}):\n", safe_text(&title, 80));
                for item in items.iter() {
                    let text = safe_text(&item.item, MAX_DONE_WHEN_CHARS);
                    if let Some(check) = &item.matching_check {
                        acceptance_section.push_str(&format!("- {text}: passing check {check}\n"));
                    }
                }
                // The agent wrote these lines itself: name them once, together.
                let open: Vec<String> = items
                    .iter()
                    .filter(|item| item.matching_check.is_none())
                    .map(|item| safe_text(&item.item, MAX_DONE_WHEN_CHARS))
                    .collect();
                if !open.is_empty() {
                    acceptance_section
                        .push_str(&format!("- no passing check covers: {}\n", open.join("; ")));
                }
                // Closed only when every line has a check; otherwise it stays
                // open and shows up at the next finish.
                if verification_result.as_deref() == Some("pass")
                    && items.iter().all(|item| item.matching_check.is_some())
                    && let Err(e) = self.with_shared_memory(project_id, |project| {
                        self.update_node(project, &id, None, None, Some("done"), None, None)
                    })
                {
                    push_failed(&mut sections_failed, "acceptance");
                    errors.push(("acceptance".into(), safe_error(&e)));
                }
                acceptance = items;
            }
            Err(e) => {
                push_failed(&mut sections_failed, "acceptance");
                errors.push(("acceptance".into(), safe_error(&e)));
            }
        }

        let nothing_to_do = opts.result.is_none()
            && opts.memories.is_empty()
            && opts.skip_hygiene
            && acceptance.is_empty();

        let text = if nothing_to_do {
            "Cortex task finish: nothing to do (no result, no memories, hygiene skipped)."
                .to_string()
        } else {
            let mut out = String::new();
            out.push_str("Cortex task finish\n");
            out.push_str(&verification_section);
            out.push('\n');
            if !acceptance_section.is_empty() {
                out.push_str(&acceptance_section);
                out.push('\n');
            }
            if opts.memories.is_empty() {
                out.push_str("remembered: none provided\n");
            } else {
                out.push_str(&format!(
                    "remembered: {remembered} ok ({remember_pending} pending review, {remember_failed} failed)\n"
                ));
                let shown = memory_lines.len().min(MAX_DISPLAY_LINES);
                for line in memory_lines.iter().take(shown) {
                    out.push_str(line);
                    out.push('\n');
                }
                if memory_lines.len() > shown {
                    out.push_str(&format!(
                        "… {} more item(s) not shown\n",
                        memory_lines.len() - shown
                    ));
                }
                if remember_pending > 0 {
                    out.push_str("pending review: captures stay hidden from recall until the user approves them; nothing for you to do\n");
                }
            }
            out.push_str(&hygiene_section);
            out.push('\n');
            if let Some(summary) = &summary {
                out.push_str(summary);
                out.push('\n');
            }
            if !errors.is_empty() {
                out.push_str("section errors:\n");
                let shown = errors.len().min(MAX_DISPLAY_LINES);
                for (section, message) in errors.iter().take(shown) {
                    out.push_str(&format!("- {section}: {message}\n"));
                }
                if errors.len() > shown {
                    out.push_str(&format!(
                        "… {} more error(s) not shown\n",
                        errors.len() - shown
                    ));
                }
            }
            out.trim_end().to_string()
        };

        Ok(TaskFinishReport {
            text,
            verification_id,
            verification_result,
            remembered,
            remember_pending,
            remember_failed,
            memory_ids,
            hygiene_summary,
            summary,
            acceptance,
            sections_failed,
        })
    }
}
