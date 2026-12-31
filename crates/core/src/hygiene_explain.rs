//! What a workspace finding means and what to do about it, and the exceptions
//! written next to a finding: `cortex:allow <reason> [until=YYYY-MM-DD]`.

use crate::hygiene::HygieneReport;
use crate::redact::sanitize_line;

const MARK: &str = "cortex:allow";
const UNTIL: &str = "until=";

/// Why an exception on this line does not count, `Ok` when it does, `None`
/// when the line has none. `today` is `YYYY-MM-DD`.
pub(crate) fn exception(line: &str, today: &str) -> Option<Result<(), &'static str>> {
    let at = line.to_ascii_lowercase().find(MARK)?;
    let note = &line[at + MARK.len()..];
    let until = note.split_whitespace().find_map(|w| w.strip_prefix(UNTIL));
    if let Some(date) = until {
        if !is_date(date) {
            return Some(Err("exception_date_unreadable"));
        }
        if date < today {
            return Some(Err("exception_expired"));
        }
    }
    let letters = note
        .split_whitespace()
        .filter(|w| !w.starts_with(UNTIL))
        .flat_map(str::chars)
        .filter(|c| c.is_alphabetic())
        .count();
    Some(if letters < 3 {
        Err("exception_without_reason")
    } else {
        Ok(())
    })
}

fn is_date(text: &str) -> bool {
    let shaped = text.len() == 10
        && text.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        });
    if !shaped {
        return false;
    }
    let number = |range: std::ops::Range<usize>| text[range].parse::<u32>().unwrap_or(0);
    let (year, month, day) = (number(0..4), number(5..7), number(8..10));
    let last = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => 0,
    };
    (1..=last).contains(&day)
}

fn rule_meaning(rule: &str) -> &'static str {
    match rule {
        "private_key" => "the first line of a private key",
        "provider_token" => "the shape of an API key of a known service",
        "github_token" => "the shape of a GitHub token",
        "aws_access_key" => "the shape of an AWS access key id",
        "slack_token" => "the shape of a Slack token",
        "google_key" => "the shape of a Google API key",
        "jwt" => "a signed login token (JWT)",
        "bearer" => "a token after the word Bearer",
        "basic_auth" => "a user name and password in an Authorization header",
        "url_password" => "a password inside a web or database address",
        "generic_assign" => "a random-looking value given to a name such as api_key",
        "env_assign" => "a random-looking value given to a variable such as DB_PASSWORD",
        "exception_expired" => "the exception on this line is past its `until=` date",
        "exception_without_reason" => "the exception on this line gives no reason",
        "exception_date_unreadable" => "write the end date as until=YYYY-MM-DD",
        _ => "a rule of this scan",
    }
}

fn next_step(kind: &str) -> &'static str {
    match kind {
        "secret" => {
            "If it is real, replace the key at the service first: removing it here does not take it back. Then read it from the environment. If it is not a secret, write `cortex:allow <reason> until=YYYY-MM-DD` on the line; the date is optional."
        }
        "sensitive_file" => "Add the file to .gitignore, and check that it was never committed.",
        "junk" => {
            "An editor or the system left it behind. `cortex hygiene clean --yes` deletes it unless git tracks it."
        }
        "untracked" => "Git does not know this file: add it, ignore it or delete it.",
        "auto_run" => {
            "An editor or agent may run this by itself. Read it before you trust the folder."
        }
        "open_table" => {
            "Anyone with the public key can read this table. Turn on row level security."
        }
        _ => "Look at the file and decide.",
    }
}

/// Every finding with its meaning and the next step, for a person at the
/// command line. Values are never printed.
pub fn format_report_explained(report: &HygieneReport) -> String {
    if report.issues.is_empty() {
        return format!("{} files scanned, no issues found.\n", report.scanned_files);
    }
    let mut out = String::new();
    let mut told = Vec::new();
    for issue in &report.issues {
        let clean = |text: &str| sanitize_line(text).0;
        let (what, rules) = match issue.detail.split_once(" (rules: ") {
            Some((what, rules)) => (what, rules.trim_end_matches(')')),
            None => (issue.detail.as_str(), ""),
        };
        out.push_str(&format!(
            "[{}] {}\n  {}\n",
            issue.severity,
            clean(&issue.path),
            clean(what)
        ));
        for rule in rules.split(", ").filter(|r| !r.is_empty()) {
            out.push_str(&format!("  {rule}: {}\n", rule_meaning(rule)));
        }
        if !told.contains(&issue.kind) {
            out.push_str(&format!("  What to do: {}\n", next_step(&issue.kind)));
            told.push(issue.kind.clone());
        }
    }
    if report.truncated {
        out.push_str("The scan stopped at a limit; there may be more.\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exception_needs_a_reason_and_may_end() {
        let on = |line| exception(line, "2027-01-10");
        assert_eq!(on("KEY=1"), None);
        assert_eq!(on("KEY=1 # cortex:allow: test fixture"), Some(Ok(())));
        assert_eq!(
            on("k <!-- Cortex:Allow örnek until=2027-01-10 -->"),
            Some(Ok(()))
        );
        for (line, why) in [
            ("k // cortex:allow", "exception_without_reason"),
            (
                "k <!-- cortex:allow until=2027-02-01 -->",
                "exception_without_reason",
            ),
            (
                "k // cortex:allow demo until=2027-01-09",
                "exception_expired",
            ),
            (
                "k // cortex:allow demo until=soon",
                "exception_date_unreadable",
            ),
        ] {
            assert_eq!(on(line), Some(Err(why)), "{line}");
        }
    }
}
