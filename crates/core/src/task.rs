//! Composite task loop core: `task start` (project briefing + budgeted context
//! pack) and `task finish` (verification + memory batch + read-only hygiene).
//!
//! Every section is isolated: one failing section is reported in
//! `sections_failed` and as a redacted error line, yet the remaining sections
//! still run. Outputs stay bounded, local-only and deterministic.

use std::path::Path;
use std::process::Output;

use serde::{Deserialize, Serialize};

use crate::checkpoint::{Verification, project_root};
use crate::context::{
    ContextPackOptions, DEFAULT_CONTEXT_BUDGET, MAX_CONTEXT_BUDGET, MIN_CONTEXT_BUDGET,
};
use crate::error::{CortexError, Result};
use crate::hygiene::format_report_compact;
use crate::model::RememberInput;
use crate::redact::{redact_secrets, sanitize_untrusted, strip_control_chars};
use crate::store::Store;
use crate::util::{truncate_chars, truncate_words};

const PENDING_REVIEW_LIMIT: usize = 500;
const MAX_ERROR_CHARS: usize = 240;
const MAX_GIT_LOG_LINES: usize = 3;
const MAX_DISPLAY_LINES: usize = 24;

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
        if task.is_empty() {
            return Err(CortexError::invalid("task must not be empty"));
        }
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

        // --- context pack ---------------------------------------------------
        let mut pack_tokens_est = 0usize;
        let mut pack_items = 0usize;
        let mut pack_omitted = 0usize;
        let mut pack_text: Option<String> = None;
        let pack_opts = ContextPackOptions {
            record: !opts.preview,
            ..Default::default()
        };
        match self.with_shared_memory(project_id, |id| {
            self.build_context_pack_with(id, &task, budget, &opts.focus_files, &pack_opts)
        }) {
            Ok(pack) => {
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
        let review_line = match self.with_shared_memory(project_id, |id| {
            self.review_queue(id, Some("pending"), None, PENDING_REVIEW_LIMIT)
        }) {
            Ok(items) => {
                pending_review = items.len();
                if pending_review >= PENDING_REVIEW_LIMIT {
                    format!("pending review: {pending_review} (capped at {PENDING_REVIEW_LIMIT})")
                } else {
                    format!("pending review: {pending_review}")
                }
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
            None => {
                text.push_str(&format!("context pack: unavailable (budget {budget})\n"));
            }
        }
        if !errors.is_empty() {
            text.push_str("\nsection errors:\n");
            for (section, message) in &errors {
                text.push_str(&format!("- {section}: {message}\n"));
            }
        }
        text.push_str("\nhint: use code action=plan, then edit and verify, then task finish.");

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
        let verification_section = if let Some(result) = opts.result.as_deref() {
            let name = opts.name.as_deref().unwrap_or("");
            match self.record_verification(
                project_id,
                opts.checkpoint_id.as_deref(),
                name,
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
            match self.hygiene_scan(project_id) {
                Ok(mut report) => {
                    // Old findings elsewhere would come back after every task.
                    let all = report.issues.len();
                    if let Some(changed) = project_root(&project)
                        .ok()
                        .and_then(|r| crate::hooks::changed_files(&r))
                    {
                        report.issues.retain(|i| changed.contains(&i.path));
                    }
                    let older = all - report.issues.len();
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

        let nothing_to_do = opts.result.is_none() && opts.memories.is_empty() && opts.skip_hygiene;
        let text = if nothing_to_do {
            "Cortex task finish: nothing to do (no result, no memories, hygiene skipped)."
                .to_string()
        } else {
            let mut out = String::new();
            out.push_str("Cortex task finish\n");
            out.push_str(&verification_section);
            out.push('\n');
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
                    out.push_str("pending review: captures are hidden from recall until a human approves them (cortex review approve <id> --reason ... --evidence test --ref ...)\n");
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
            sections_failed,
        })
    }
}
