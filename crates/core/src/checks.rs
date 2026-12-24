//! What a test, build or lint command really did, read from its own output.
//! An agent's word is not evidence, and neither is a run without tests.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::checkpoint::Verification;
use crate::error::Result;
use crate::shell::{Call, program_name};
use crate::store::Store;
use crate::util::now_ms;

/// Reported result of a check that proves nothing. Stored as `error` with
/// [`NO_EVIDENCE_PREFIX`] in the notes, because the table's schema knows only
/// pass, fail and error.
pub(crate) const NO_EVIDENCE: &str = "no_evidence";
pub(crate) const NO_EVIDENCE_PREFIX: &str = "no evidence: ";
/// Name prefix of results the host's hook recorded.
pub(crate) const OBSERVED_PREFIX: &str = "observed: ";
/// How long an observed run can contradict or confirm a claim.
const OBSERVED_WINDOW_MS: i64 = 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CheckKind {
    Install,
    Build,
    Lint,
    Test,
    Run,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Check {
    pub kind: CheckKind,
    /// Short name that identifies the tool, such as `cargo test`.
    pub tool: String,
}

/// What kind of project command this call is, if any.
pub(crate) fn classify(call: &Call) -> Option<Check> {
    use CheckKind::{Build, Install, Lint, Run, Test};
    let mut words: Vec<&str> = call.words.iter().map(String::as_str).collect();
    let mut program = program_name(words.first()?);
    // `npx vitest`, `uv run pytest`, `python -m pytest`, `bundle exec rspec`
    let skip = match (program.as_str(), words.get(1).copied()) {
        ("npx" | "bunx" | "uvx", _) => 1,
        ("uv" | "poetry" | "pipenv", Some("run")) => 2,
        ("pnpm" | "yarn" | "bun" | "bundle", Some("exec" | "dlx" | "x")) => 2,
        ("python" | "python3" | "py", Some("-m")) => 2,
        _ => 0,
    };
    words.drain(..skip.min(words.len()));
    while skip > 0 && words.first().is_some_and(|w| w.starts_with('-')) {
        words.remove(0);
    }
    if skip > 0 {
        program = program_name(words.first()?);
    }
    let sub = words
        .iter()
        .skip(1)
        .find(|w| !w.starts_with(['-', '+']))
        .copied()
        .unwrap_or("");
    let named = |kind: CheckKind, tool: &str| {
        Some(Check {
            kind,
            tool: tool.to_string(),
        })
    };
    // Asked for help, a list or a build only: nothing was checked.
    if words.iter().any(|w| {
        matches!(
            *w,
            "--help" | "--version" | "--no-run" | "--list" | "--collect-only" | "--listTests"
        )
    }) {
        return None;
    }
    match program.as_str() {
        "npm" | "pnpm" | "yarn" | "bun" => {
            let script = if matches!(sub, "run" | "run-script") {
                words
                    .iter()
                    .skip_while(|w| !w.starts_with("run"))
                    .skip(1)
                    .find(|w| !w.starts_with('-'))
                    .copied()
                    .unwrap_or("")
            } else {
                sub
            };
            let kind = match script {
                "" if program == "yarn" => Install,
                "install" | "ci" | "i" | "add" => Install,
                "dev" | "start" | "serve" | "preview" => Run,
                s if s.starts_with("test") || s.starts_with("e2e") => Test,
                s if s.starts_with("build") => Build,
                s if s.starts_with("lint") || s.starts_with("typecheck") || s == "check" => Lint,
                _ => return None,
            };
            let script = if script.is_empty() { "install" } else { script };
            named(kind, &format!("{program} {script}"))
        }
        "cargo" => {
            let kind = match sub {
                "test" | "nextest" | "t" => Test,
                "build" | "b" => Build,
                "check" | "clippy" | "fmt" => Lint,
                "run" | "r" => Run,
                "fetch" => Install,
                _ => return None,
            };
            named(kind, &format!("cargo {sub}"))
        }
        "go" => match sub {
            "test" => named(Test, "go test"),
            "build" => named(Build, "go build"),
            "vet" => named(Lint, "go vet"),
            _ => None,
        },
        "dotnet" | "mvn" | "mvnw" | "gradle" | "gradlew" | "make" | "just" | "deno" => {
            let kind = match sub {
                "test" | "verify" => Test,
                "check" | "lint" => Lint,
                "build" | "package" | "compile" | "" => Build,
                "restore" | "install" => Install,
                "run" | "dev" => Run,
                _ => return None,
            };
            let sub = if sub.is_empty() { "build" } else { sub };
            named(kind, &format!("{program} {sub}"))
        }
        "vitest" | "jest" | "mocha" | "ava" | "pytest" | "rspec" | "phpunit" | "tox"
        | "unittest" | "ctest" => named(Test, &program),
        "playwright" | "cypress" if matches!(sub, "test" | "run") => named(Test, &program),
        "python" | "python3" | "py"
            if sub == "test" && words.iter().any(|w| w.ends_with("manage.py"))
                || sub.ends_with("manage.py") && words.contains(&"test") =>
        {
            named(Test, "manage.py test")
        }
        "node" if words.contains(&"--test") => named(Test, "node --test"),
        "tsc" | "eslint" | "biome" | "ruff" | "mypy" | "pyright" | "flake8" | "shellcheck"
        | "prettier" | "golangci-lint" => named(Lint, &program),
        "vite" if sub == "build" => named(Build, "vite build"),
        "pip" | "pip3" | "uv" | "poetry" | "bundle" | "composer"
            if matches!(sub, "install" | "sync") =>
        {
            named(Install, &format!("{program} {sub}"))
        }
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub passed: u64,
    pub failed: u64,
    pub skipped: u64,
}

impl Counts {
    pub(crate) fn describe(self) -> String {
        let mut out = format!("{} passed, {} failed", self.passed, self.failed);
        if self.skipped > 0 {
            out.push_str(&format!(", {} skipped", self.skipped));
        }
        out
    }

    fn result(self) -> &'static str {
        if self.failed > 0 {
            "fail"
        } else if self.passed == 0 {
            NO_EVIDENCE
        } else {
            "pass"
        }
    }
}

struct Patterns {
    ansi: Regex,
    /// A summary line starts with counts; prose that merely has a number in
    /// front of "failed" does not match.
    summary: Regex,
    item: Regex,
    labelled: Regex,
    node: Regex,
    other: Regex,
    none: Regex,
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| {
        let re = |s: &str| Regex::new(s).expect("static regex");
        Patterns {
            ansi: re("\u{1b}\\[[0-9;]*[A-Za-z]"),
            summary: re(
                r"(?i)^[^\w]*(?:test result: \w+\. |tests?:?\s+)?\d+ (?:tests? )?(?:passed|passing|failed|failing|errors?|skipped|deselected|ignored|pending|todo)\b\s*(?:$|[,;(|=]| in \d)",
            ),
            item: re(r"(?i)\b(\d+) (?:tests? )?(passed|passing|failed|failing|errors?|skipped|deselected|ignored|pending|todo)\b"),
            labelled: re(r"(?i)\b(passed|failed|failures|errors|skipped|tests run):\s*(\d+)"),
            node: re(r"^(?:#|ℹ) (pass|fail|skipped) (\d+)$"),
            other: re(
                r"^(?:(\d+) examples?, (\d+) failures?|OK \((\d+) tests?,|Ran (\d+) tests? in|(ok)\s+\S+\s+(?:[\d.]+s|\(cached\))|(--- FAIL:|FAIL\s))",
            ),
            none: re(
                r"(?im)^\W*(?:no tests? (?:ran|found|to run|collected)|no test files|collected 0 items|0 tests?(?:\W*$| ran| collected| executed)|.*no tests to run|.*\[no test files\])",
            ),
        }
    })
}

/// Test counts printed by the common runners. `None` when the text has none.
pub(crate) fn parse_counts(text: &str) -> Option<Counts> {
    let p = patterns();
    let text = p.ansi.replace_all(text, "");
    let mut total = Counts::default();
    let mut seen = false;
    for line in text.lines().map(str::trim) {
        // Files or suites, not tests.
        if line.starts_with("Test Suites:") || line.starts_with("Test Files") {
            continue;
        }
        if let Some(c) = p.node.captures(line) {
            seen = true;
            let n = c[2].parse().unwrap_or(0);
            match &c[1] {
                "pass" => total.passed += n,
                "fail" => total.failed += n,
                _ => total.skipped += n,
            }
        } else if p.summary.is_match(line) {
            seen = true;
            for c in p.item.captures_iter(line) {
                let n: u64 = c[1].parse().unwrap_or(0);
                match c[2].to_ascii_lowercase().as_str() {
                    "passed" | "passing" => total.passed += n,
                    "failed" | "failing" | "error" | "errors" => total.failed += n,
                    _ => total.skipped += n,
                }
            }
        } else if p.labelled.find_iter(line).count() >= 3 {
            // dotnet, Maven: "Tests run: 12, Failures: 0, Errors: 0, Skipped: 1"
            let (mut run, mut passed, mut bad, mut skipped) = (0, None, 0, 0);
            for c in p.labelled.captures_iter(line) {
                let n: u64 = c[2].parse().unwrap_or(0);
                match c[1].to_ascii_lowercase().as_str() {
                    "passed" => passed = Some(n),
                    "tests run" => run = n,
                    "skipped" => skipped = n,
                    _ => bad += n,
                }
            }
            // Maven repeats every class in a total line without a time.
            if passed.is_some() || !line.contains("Time elapsed") {
                seen = true;
                total.passed += passed.unwrap_or(run.saturating_sub(bad + skipped));
                total.failed += bad;
                total.skipped += skipped;
            }
        } else if let Some(c) = p.other.captures(line) {
            let n = |i: usize| c.get(i).and_then(|m| m.as_str().parse::<u64>().ok());
            if line.contains("[no tests to run]") {
                continue;
            }
            seen = true;
            if let (Some(all), Some(bad)) = (n(1), n(2)) {
                total.passed += all.saturating_sub(bad);
                total.failed += bad;
            } else if let Some(all) = n(3).or(n(4)) {
                total.passed += all;
            } else if c.get(5).is_some() {
                total.passed += 1;
            } else {
                total.failed += 1;
            }
        } else if line.starts_with("FAILED (") {
            seen = true;
            total.failed += 1;
        }
    }
    if seen {
        Some(total)
    } else {
        p.none.is_match(&text).then_some(total)
    }
}

/// All text a tool answered with, whatever its shape.
pub(crate) fn response_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(response_text)
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(map) => ["stdout", "stderr", "output", "text", "content", "error"]
            .iter()
            .filter_map(|k| map.get(*k))
            .map(response_text)
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// A check the hook saw, with the result its output supports.
pub(crate) struct Observed {
    pub check: Check,
    pub result: &'static str,
    pub detail: String,
}

/// Read a finished command line. `failed` is the host's own verdict. Nothing
/// is returned when neither the output nor the exit code settles the result.
pub(crate) fn observe(calls: &[Call], output: &str, failed: bool) -> Option<Observed> {
    let mut found = calls
        .iter()
        .filter_map(|c| Some((c, classify(c)?)))
        .filter(|(_, check)| !matches!(check.kind, CheckKind::Run));
    let tests = found
        .clone()
        .rfind(|(_, check)| check.kind == CheckKind::Test);
    let (call, check) = tests.clone().or_else(|| found.next_back())?;
    if tests.is_some()
        && let Some(counts) = parse_counts(output)
    {
        // Green counts and a red exit code: something else in the line failed,
        // or the runner did. Neither is a pass.
        let result = match counts.result() {
            "pass" if failed => return None,
            result => result,
        };
        return Some(Observed {
            check,
            result,
            detail: counts.describe(),
        });
    }
    if failed {
        // Which program failed is only certain when there is one candidate.
        let others = calls
            .iter()
            .filter(|c| {
                let program = c.words.first().map(|w| program_name(w));
                !matches!(
                    program.as_deref(),
                    None | Some(
                        "cd" | "echo" | "export" | "set" | "source" | "tail" | "head" | "tee"
                    )
                )
            })
            .count();
        return (others == 1).then(|| Observed {
            check,
            result: "fail",
            detail: "the command failed".into(),
        });
    }
    (!call.exit_hidden).then(|| Observed {
        check,
        result: "pass",
        detail: "the command succeeded; no test counts in its output".into(),
    })
}

impl Store {
    /// The newest observed run of the same tool, if it is recent.
    fn observed_run(&self, project_id: &str, tool: &str) -> Result<Option<Verification>> {
        let name = format!("{OBSERVED_PREFIX}{tool}");
        let since = now_ms() - OBSERVED_WINDOW_MS;
        Ok(self
            .list_verifications(project_id, 50)?
            .into_iter()
            .find(|v| v.name == name && v.created_at >= since))
    }

    /// Hold a claimed pass against its own notes and against what the hook
    /// saw. Returns the result to record and the notes that explain it.
    pub(crate) fn weigh_claimed_pass(
        &self,
        project_id: &str,
        command: Option<&str>,
        notes: Option<&str>,
    ) -> Result<(&'static str, Option<String>)> {
        let own = notes.map(str::to_string);
        let with = |text: String| match notes {
            Some(n) if !n.trim().is_empty() => Some(format!("{text}; {n}")),
            _ => Some(text),
        };
        if let Some(counts) = notes.and_then(parse_counts) {
            if counts.failed > 0 {
                let text = format!("{NO_EVIDENCE_PREFIX}the notes say {}", counts.describe());
                return Ok((NO_EVIDENCE, with(text)));
            }
            if counts.passed == 0 {
                let text = format!("{NO_EVIDENCE_PREFIX}no test ran ({})", counts.describe());
                return Ok((NO_EVIDENCE, with(text)));
            }
        }
        let tool = command
            .map(crate::shell::calls)
            .unwrap_or_default()
            .iter()
            .filter_map(classify)
            .next_back()
            .map(|c| c.tool);
        let Some(seen) = tool
            .map(|t| self.observed_run(project_id, &t))
            .transpose()?
            .flatten()
        else {
            return Ok(("pass", own));
        };
        let detail = seen.notes.unwrap_or_default();
        if seen.result == "pass" {
            return Ok(("pass", with(format!("observed by the hook: {detail}"))));
        }
        let detail = detail.trim_start_matches(NO_EVIDENCE_PREFIX);
        Ok((
            NO_EVIDENCE,
            with(format!(
                "{NO_EVIDENCE_PREFIX}the last run Cortex saw says otherwise ({detail})"
            )),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(text: &str) -> Option<(u64, u64, u64)> {
        parse_counts(text).map(|c| (c.passed, c.failed, c.skipped))
    }

    #[test]
    fn reads_the_summaries_of_common_runners() {
        for (text, want) in [
            (
                "test result: ok. 3 passed; 0 failed; 1 ignored; 0 measured",
                (3, 0, 1),
            ),
            (
                "Test Suites: 3 passed, 3 total\nTests:       1 failed, 9 passed, 10 total",
                (9, 1, 0),
            ),
            (
                " Test Files  2 passed (2)\n      Tests  9 passed | 1 skipped (10)",
                (9, 0, 1),
            ),
            (
                "====== 2 failed, 3 passed, 1 skipped in 0.12s ======",
                (3, 2, 1),
            ),
            ("  21 passed (5.1s)", (21, 0, 0)),
            ("  12 passing (30ms)\n  1 failing", (12, 1, 0)),
            (
                "ok  \texample.com/a\t0.2s\n--- FAIL: TestX (0.00s)",
                (1, 1, 0),
            ),
            ("ok  \texample.com/a\t0.2s [no tests to run]", (0, 0, 0)),
            ("?   \texample.com/a\t[no test files]", (0, 0, 0)),
            (
                "Tests run: 12, Failures: 1, Errors: 0, Skipped: 1",
                (10, 1, 1),
            ),
            (
                "Passed!  - Failed:     0, Passed:    12, Skipped:     0, Total:    12",
                (12, 0, 0),
            ),
            ("Ran 4 tests in 0.1s\n\nOK", (4, 0, 0)),
            ("# pass 5\n# fail 0", (5, 0, 0)),
            ("7 examples, 2 failures", (5, 2, 0)),
            ("OK (12 tests, 30 assertions)", (12, 0, 0)),
            ("\u{1b}[32m3 passed\u{1b}[0m in 1.2s", (3, 0, 0)),
            ("No tests found, exiting with code 1", (0, 0, 0)),
        ] {
            assert_eq!(counts(text), Some(want), "{text}");
        }
    }

    #[test]
    fn prose_and_logs_are_not_summaries() {
        for text in [
            "looks good",
            "3 failed login attempts were rejected",
            "warning: 2 errors were ignored by the parser",
            "Compiling cortex v0.1.0",
        ] {
            assert_eq!(counts(text), None, "{text}");
        }
    }

    #[test]
    fn classifies_project_commands_only() {
        let kind = |line: &str| {
            crate::shell::calls(line)
                .iter()
                .find_map(classify)
                .map(|c| (c.kind, c.tool))
        };
        use CheckKind::*;
        for (line, want, tool) in [
            ("cargo +nightly test -p x", Test, "cargo test"),
            ("npm run test:unit -- --run", Test, "npm test:unit"),
            ("npx --yes vitest run", Test, "vitest"),
            ("python3 -m pytest -q", Test, "pytest"),
            ("uv run pytest", Test, "pytest"),
            ("npm ci", Install, "npm ci"),
            ("pnpm build", Build, "pnpm build"),
            ("./node_modules/.bin/tsc --noEmit", Lint, "tsc"),
            ("npm run dev", Run, "npm dev"),
        ] {
            assert_eq!(kind(line), Some((want, tool.to_string())), "{line}");
        }
        for line in [
            "echo cargo test",
            "ls",
            "git commit -m 'npm test'",
            "npm view x",
        ] {
            assert_eq!(kind(line), None, "{line}");
        }
    }

    #[test]
    fn a_hidden_exit_code_proves_nothing() {
        let see = |line: &str, out: &str, failed| {
            observe(&crate::shell::calls(line), out, failed).map(|o| o.result)
        };
        assert_eq!(see("npm run build", "done", false), Some("pass"));
        assert_eq!(see("npm run build | tail -3", "done", false), None);
        assert_eq!(see("npm run build || true", "boom", false), None);
        assert_eq!(see("cargo clippy", "error", true), Some("fail"));
        assert_eq!(see("cp a b && cargo clippy", "error", true), None);
        assert_eq!(
            see(
                "cargo test && false",
                "test result: ok. 2 passed; 0 failed",
                true
            ),
            None
        );
    }
}
