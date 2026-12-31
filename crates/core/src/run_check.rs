//! Checks a person allowed once, which Cortex then runs itself. An agent
//! names one and never gives a command. This is for programs whose runs
//! Cortex cannot see: what is recorded is what really came out.

use std::process::Command;
use std::time::Duration;

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::checkpoint::VerifyOutcome;
use crate::checks::{OBSERVED_PREFIX, observe};
use crate::error::{CortexError, Result};
use crate::redact::{sanitize_line, sanitize_untrusted};
use crate::store::Store;
use crate::util::{now_ms, truncate_chars};

const LONGEST_RUN: Duration = Duration::from_secs(10 * 60);
const MAX_CHECKS: usize = 20;
const MAX_COMMAND_CHARS: usize = 500;
/// Enough for the last failures and the summary of common test programs.
const SHOWN_CHARS: usize = 2_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllowedCheck {
    pub name: String,
    pub command: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CheckRun {
    #[serde(flatten)]
    pub outcome: VerifyOutcome,
    /// The end of what the command printed, when it did not pass.
    pub output: String,
}

fn settings_key(project_id: &str) -> String {
    format!("checks.{project_id}")
}

fn shell_command(command: &str) -> Command {
    let (shell, flag) = if cfg!(windows) {
        ("cmd", "/C")
    } else {
        ("sh", "-c")
    };
    let mut cmd = Command::new(shell);
    cmd.args([flag, command]);
    crate::config::hide_console_window(&mut cmd);
    cmd
}

/// The last `max` characters, from the start of a line where possible.
fn end_of(text: &str, max: usize) -> &str {
    let text = text.trim_end();
    let Some((at, _)) = text.char_indices().rev().nth(max.saturating_sub(1)) else {
        return text;
    };
    if at == 0 {
        return text;
    }
    let end = &text[at..];
    end.split_once('\n').map_or(end, |(_, rest)| rest)
}

impl Store {
    /// The checks a person allowed for this project. A linked worktree has
    /// those of its main checkout.
    pub fn allowed_checks(&self, project_id: &str) -> Result<Vec<AllowedCheck>> {
        self.with_shared_memory(project_id, |id| {
            let kept: Option<String> = self
                .conn()
                .query_row(
                    "SELECT value FROM settings WHERE key = ?1",
                    [settings_key(id)],
                    |row| row.get(0),
                )
                .optional()?;
            kept.map_or(Ok(Vec::new()), |text| Ok(serde_json::from_str(&text)?))
        })
    }

    fn keep_checks(&self, project_id: &str, checks: &[AllowedCheck]) -> Result<()> {
        let text = serde_json::to_string(checks)?;
        self.with_shared_memory(project_id, |id| {
            self.conn().execute(
                "INSERT INTO settings(key, value, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                params![settings_key(id), text, now_ms()],
            )?;
            Ok(())
        })
    }

    /// Only for a person's own press or terminal: never offered to agents.
    pub fn allow_check(&self, project_id: &str, name: &str, command: &str) -> Result<()> {
        self.require_project(project_id)?;
        let (name, command) = (name.trim(), command.trim());
        let plain = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ');
        if name.is_empty() || name.chars().count() > 40 || !name.chars().all(plain) {
            return Err(CortexError::validation(
                "a check's name has 1 to 40 letters, digits, spaces, '-', '_' or '.'",
            ));
        }
        if command.is_empty()
            || command.chars().count() > MAX_COMMAND_CHARS
            || command.contains(char::is_control)
        {
            return Err(CortexError::validation(format!(
                "a check's command is one line of at most {MAX_COMMAND_CHARS} characters"
            )));
        }
        if crate::redact::redact_secrets(command).1 {
            return Err(CortexError::security(
                "the command contains something that looks like a secret; read it from a file or the environment",
            ));
        }
        let mut checks = self.allowed_checks(project_id)?;
        checks.retain(|c| c.name != name);
        if checks.len() >= MAX_CHECKS {
            return Err(CortexError::validation(format!(
                "a project has at most {MAX_CHECKS} allowed checks"
            )));
        }
        checks.push(AllowedCheck {
            name: name.into(),
            command: command.into(),
        });
        self.keep_checks(project_id, &checks)
    }

    /// True when it was allowed before.
    pub fn forbid_check(&self, project_id: &str, name: &str) -> Result<bool> {
        let mut checks = self.allowed_checks(project_id)?;
        let before = checks.len();
        checks.retain(|c| c.name != name.trim());
        let found = checks.len() < before;
        if found {
            self.keep_checks(project_id, &checks)?;
        }
        Ok(found)
    }

    /// Run an allowed check in the project's folder and record its result.
    /// A failed one goes back to `checkpoint_id`, like a reported failure.
    pub fn run_check(
        &self,
        project_id: &str,
        name: &str,
        checkpoint_id: Option<&str>,
        auto_revert: Option<bool>,
    ) -> Result<CheckRun> {
        self.run_check_within(project_id, name, checkpoint_id, auto_revert, LONGEST_RUN)
    }

    fn run_check_within(
        &self,
        project_id: &str,
        name: &str,
        checkpoint_id: Option<&str>,
        auto_revert: Option<bool>,
        longest: Duration,
    ) -> Result<CheckRun> {
        let project = self.require_project(project_id)?;
        let root = crate::checkpoint::project_root(&project)?;
        let allowed = self.allowed_checks(project_id)?;
        let Some(check) = allowed.iter().find(|c| c.name == name.trim()) else {
            let names: Vec<&str> = allowed.iter().map(|c| c.name.as_str()).collect();
            let names = match names.is_empty() {
                true => "none".to_string(),
                false => names.join(", "),
            };
            return Err(CortexError::validation(format!(
                "no allowed check has this name (allowed: {names}). Run the command with your own tools and record what you saw; if you cannot, use result=not_run"
            )));
        };
        // An unknown checkpoint is told before minutes are spent.
        let checkpoint_id = checkpoint_id.map(str::trim).filter(|s| !s.is_empty());
        if let Some(id) = checkpoint_id {
            self.get_checkpoint(project_id, id)?;
        }
        let mut cmd = shell_command(&check.command);
        cmd.current_dir(&root);
        let (status, out, err) = crate::extensions::run_capture(&mut cmd, longest)?;
        let output = format!("{err}\n{out}");
        let calls = crate::shell::calls(&check.command);
        let mut revert = auto_revert;
        let (result, detail) = match status {
            None => {
                // Says nothing about the change, so nothing is taken back.
                revert = Some(false);
                let limit = longest.as_secs();
                ("error", format!("stopped after {limit} s without an end"))
            }
            Some(status) => {
                let failed = !status.success();
                match observe(&calls, &output, failed) {
                    Some(seen) => (seen.result, seen.detail),
                    None if failed => ("fail", format!("the command ended with {status}")),
                    None => ("pass", "the command succeeded".to_string()),
                }
            }
        };
        let outcome = self.record_check(
            project_id,
            checkpoint_id,
            // Under the tool's own name a later claim is held against it.
            &format!(
                "{OBSERVED_PREFIX}{}",
                crate::checks::main_check(&calls).map_or(check.name.clone(), |(_, c)| c.tool)
            ),
            Some(&check.command),
            result,
            Some(&detail),
            revert,
        )?;
        let output = match outcome.verification.result.as_str() {
            "pass" => String::new(),
            _ => sanitize_untrusted(end_of(&output, SHOWN_CHARS)).0,
        };
        Ok(CheckRun { outcome, output })
    }

    /// One line for a session brief, when there is something to run.
    pub(crate) fn allowed_checks_line(&self, project_id: &str) -> Result<String> {
        let checks = self.allowed_checks(project_id)?;
        if checks.is_empty() {
            return Ok(String::new());
        }
        let names: Vec<String> = checks.iter().map(|c| sanitize_line(&c.name).0).collect();
        Ok(format!(
            "- checks Cortex may run for you (`verify` with result=run and the name): {}\n",
            truncate_chars(&names.join(", "), 300)
        ))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::config::CorePaths;

    fn project() -> (tempfile::TempDir, Store, String) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
        let project = store.ensure_project_at(&root).unwrap();
        (dir, store, project.id)
    }

    #[test]
    fn only_an_allowed_check_runs_and_a_failed_one_goes_back() {
        let (dir, store, id) = project();
        let file = dir.path().join("project/a.txt");
        let why = store.run_check(&id, "same", None, None).unwrap_err();
        assert!(why.to_string().contains("allowed: none"), "{why}");
        store
            .allow_check(&id, "same", "echo looked at it; grep -q one a.txt")
            .unwrap();
        let saved = store.create_checkpoint(&id, None, "manual").unwrap();
        let run = store.run_check(&id, "same", None, None).unwrap();
        assert_eq!(run.outcome.verification.result, "pass");
        assert!(run.output.is_empty());

        std::fs::write(&file, "two\n").unwrap();
        let run = store.run_check(&id, "same", Some(&saved.id), None).unwrap();
        assert_eq!(run.outcome.verification.result, "fail");
        assert!(run.output.contains("looked at it"), "{}", run.output);
        assert!(run.outcome.verification.auto_reverted);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\n");

        assert!(store.forbid_check(&id, "same").unwrap());
        assert!(store.run_check(&id, "same", None, None).is_err());
    }

    #[test]
    fn a_run_without_an_end_is_stopped_and_takes_nothing_back() {
        let (dir, store, id) = project();
        let file = dir.path().join("project/a.txt");
        store.allow_check(&id, "long", "sleep 60").unwrap();
        let saved = store.create_checkpoint(&id, None, "manual").unwrap();
        std::fs::write(&file, "two\n").unwrap();
        let short = Duration::from_millis(200);
        let run = store
            .run_check_within(&id, "long", Some(&saved.id), None, short)
            .unwrap();
        assert_eq!(run.outcome.verification.result, "error");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "two\n");
    }

    #[test]
    fn the_counts_at_the_end_of_a_long_output_are_read() {
        let (_dir, store, id) = project();
        let long = "yes 0123456789 | head -c 600000; echo 'test result: FAILED. 3 passed; 1 failed;'; exit 1 # cargo test";
        store.allow_check(&id, "tests", long).unwrap();
        let run = store.run_check(&id, "tests", None, None).unwrap();
        assert!(run.output.contains("1 failed"), "{}", run.output);
        assert!(run.output.chars().count() <= SHOWN_CHARS + 200);
    }

    #[test]
    fn a_secret_or_a_second_line_is_not_kept() {
        let (_dir, store, id) = project();
        let key = format!("TOKEN=ghp_{} make", "a1B2".repeat(9));
        assert!(store.allow_check(&id, "x", &key).is_err());
        assert!(store.allow_check(&id, "x", "true\nfalse").is_err());
        assert!(store.allow_check(&id, "x\ny", "true").is_err());
        assert!(store.allowed_checks(&id).unwrap().is_empty());
    }
}
