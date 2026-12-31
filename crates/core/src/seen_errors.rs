//! Errors that a build or test printed in this project, and what was changed
//! before each was gone. When one comes back, the agent hears where it was
//! solved before. Only the error's own line and names of files are kept.

use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::redact::{redact_secrets, sanitize_line};
use crate::store::Store;
use crate::util::{now_ms, truncate_chars};
use crate::visit::{read_json, write_json};

const MAX_KEPT: usize = 100;
const LONGEST_LINE: usize = 200;
/// Changes in more files than this do not say what solved it.
const MAX_FILES: usize = 6;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Seen {
    /// The line without its numbers, so that a moved line is still the same.
    key: String,
    line: String,
    tool: String,
    /// When it last came up; it is open until the tool passes.
    at: i64,
    open: bool,
    /// Files changed between the last time and the pass after it.
    solved_in: Vec<String>,
    #[serde(default)]
    solved_at: i64,
}

/// The first line that names an error, as compilers and test programs print it.
fn first_error(output: &str) -> Option<String> {
    static RE: OnceLock<(Regex, Regex)> = OnceLock::new();
    let (ansi, error) = RE.get_or_init(|| {
        (
            Regex::new(r"\x1b\[[0-9;]*[A-Za-z]").expect("valid regex"),
            Regex::new(
                r"^(?:error(?:\[E\d+\])?: \S|npm (?:ERR!|error) \S|E\s{2,}\S|(?:Uncaught )?[A-Z]\w*(?:Error|Exception)\b[^:]{0,40}: \S|assertion .*failed|panic: \S)|: error (?:TS\d+)?: ?\S|: (?:fatal )?error: \S",
            )
            .expect("valid regex"),
        )
    });
    let output = ansi.replace_all(output, "");
    output
        .lines()
        .map(str::trim)
        // The last lines of cargo and npm only say that something failed.
        .filter(|l| {
            !l.starts_with("error: could not compile") && !l.starts_with("error: test failed")
        })
        .find(|l| error.is_match(l))
        .map(|l| truncate_chars(&sanitize_line(&redact_secrets(l).0).0, LONGEST_LINE))
}

fn key_of(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for c in line.chars() {
        match c.is_ascii_digit() {
            true if out.ends_with('#') => {}
            true => out.push('#'),
            false => out.push(c),
        }
    }
    out
}

impl Store {
    /// A run of `tool` failed. Returns what is known about its error when it
    /// was solved before.
    pub(crate) fn note_error(&self, project_id: &str, tool: &str, output: &str) -> Option<String> {
        let line = first_error(output)?;
        let key = key_of(&line);
        let path = self.project_note("errors", project_id);
        let mut known: Vec<Seen> = read_json(&path);
        let old = known.iter().position(|s| s.key == key && s.tool == tool);
        let old = old.map(|at| known.remove(at));
        let told = old
            .as_ref()
            .filter(|s| !s.open && !s.solved_in.is_empty())
            .map(|s| {
                format!(
                    "Cortex: this error came up before (last on {}) and was gone after a change in {}: {}",
                    crate::diag::utc_day(s.at),
                    s.solved_in.join(", "),
                    s.line
                )
            });
        let (solved_in, solved_at) = old.map(|s| (s.solved_in, s.solved_at)).unwrap_or_default();
        known.push(Seen {
            key,
            line,
            tool: tool.to_string(),
            at: now_ms(),
            open: true,
            solved_in,
            solved_at,
        });
        let extra = known.len().saturating_sub(MAX_KEPT);
        known.drain(..extra);
        write_json(&path, &known);
        told
    }

    /// `tool` passed: its open errors are solved, by what changed meanwhile.
    pub(crate) fn note_solved(&self, project_id: &str, tool: &str, root: &Path) {
        let path = self.project_note("errors", project_id);
        let mut known: Vec<Seen> = read_json(&path);
        let mut any = false;
        for one in known.iter_mut().filter(|s| s.open && s.tool == tool) {
            one.open = false;
            any = true;
            let files = self.files_changed_since(root, one.at, MAX_FILES + 1);
            // Without a change, or with many, an older answer is the better one.
            if (1..=MAX_FILES).contains(&files.len()) {
                one.solved_in = files;
                one.solved_at = now_ms();
            }
        }
        if any {
            write_json(&path, &known);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::CorePaths;

    #[test]
    fn the_line_that_says_what_is_wrong_is_found() {
        for (output, wanted) in [
            (
                "Compiling a\nerror[E0308]: mismatched types\n --> a.rs\nerror: could not compile `a`",
                "error[E0308]: mismatched types",
            ),
            (
                "src/a.ts(3,5): error TS2322: Type 'x'",
                "src/a.ts(3,5): error TS2322: Type 'x'",
            ),
            ("Traceback\nValueError: bad", "ValueError: bad"),
            (
                "a.c:3:1: error: expected ';'",
                "a.c:3:1: error: expected ';'",
            ),
        ] {
            assert_eq!(first_error(output).as_deref(), Some(wanted));
        }
        assert_eq!(first_error("2 errors were fixed\nall good"), None);
        assert_eq!(first_error("error: could not compile `a`"), None);
    }

    #[test]
    fn an_error_that_comes_back_names_the_file_that_solved_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
        let project = store.ensure_project_at(&root).unwrap();
        let id = &project.id;
        let first = "a.c:3:1: error: expected ';'";
        assert_eq!(store.note_error(id, "make", first), None);
        assert_eq!(store.note_error(id, "make", first), None, "not solved yet");
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(root.join("a.c"), "int a;").unwrap();
        // Another tool that passes says nothing about this one.
        store.note_solved(id, "cargo test", &root);
        store.note_solved(id, "make", &root);
        let told = store.note_error(id, "make", "a.c:99:1: error: expected ';'");
        let told = told.expect("solved before");
        assert!(told.contains("after a change in a.c"), "{told}");
        // Solved without a change: the older answer stays.
        store.note_solved(id, "make", &root);
        assert!(store.note_error(id, "make", first).is_some());
    }
}
