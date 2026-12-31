//! Earlier sessions of OpenCode, step by step: what was asked, said, run and
//! changed. Read from the records OpenCode keeps on this computer; nothing is
//! copied or kept.

use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;

use crate::error::{CortexError, Result};
use crate::redact::{redact_secrets, sanitize_line};
use crate::usage::{Filter, open_usage_db};
use crate::util::truncate_words;

/// Of a very long session the newest steps are shown.
const MAX_STEPS: usize = 2_000;
const LONGEST_TEXT: usize = 400;
const LONGEST_TITLE: usize = 90;

/// Where the records of the program are.
#[derive(Debug, Clone)]
pub struct Records {
    pub open_code: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Session {
    pub program: &'static str,
    pub id: String,
    pub title: String,
    /// Last change, in milliseconds since 1970.
    pub at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StepKind {
    Asked,
    Said,
    Ran,
    Changed,
    Read,
    Used,
    /// The conversation was shortened to a summary here.
    Compacted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Step {
    pub at: i64,
    pub kind: StepKind,
    pub text: String,
    pub failed: bool,
}

const OPEN_CODE: &str = "OpenCode";

fn shown(text: &str, longest: usize) -> String {
    let clean = redact_secrets(text).0;
    truncate_words(&sanitize_line(&clean).0, longest)
}

fn open_code_sessions(file: &Path, filter: &mut Filter, limit: usize) -> Result<Vec<Session>> {
    let conn = open_usage_db(file)?;
    let mut stmt = conn.prepare(
        "SELECT id, title, directory, time_updated FROM session WHERE parent_id IS NULL ORDER BY time_updated DESC",
    )?;
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let folder: String = row.get(2)?;
        if filter.matches(Some(&folder)) {
            out.push(Session {
                program: OPEN_CODE,
                id: row.get(0)?,
                title: shown(&row.get::<_, String>(1)?, LONGEST_TITLE),
                at: row.get(3)?,
            });
            if out.len() == limit {
                break;
            }
        }
    }
    Ok(out)
}

/// The latest sessions that began in `root`, the newest first.
pub fn sessions(from: &Records, root: &Path, limit: usize) -> Result<Vec<Session>> {
    let mut filter = Filter::new(root);
    let mut out = Vec::new();
    if let Some(file) = from.open_code.as_ref().filter(|f| f.is_file()) {
        out.extend(open_code_sessions(file, &mut filter, limit)?);
    }
    out.sort_by_key(|s| std::cmp::Reverse(s.at));
    out.truncate(limit);
    Ok(out)
}

/// What a tool did, told by its most telling field.
fn tool_step(name: &str, input: &Value) -> (StepKind, String) {
    let field = |names: &[&str]| names.iter().find_map(|n| input[*n].as_str());
    let lower = name.to_ascii_lowercase();
    let (kind, about) = match lower.as_str() {
        "bash" => (StepKind::Ran, field(&["command"])),
        "edit" | "multiedit" | "write" | "notebookedit" | "patch" => (
            StepKind::Changed,
            field(&["file_path", "filePath", "notebook_path"]),
        ),
        "read" => (StepKind::Read, field(&["file_path", "filePath"])),
        _ => (
            StepKind::Used,
            field(&[
                "description",
                "query",
                "pattern",
                "url",
                "skill",
                "name",
                "action",
                "title",
            ]),
        ),
    };
    let text = match (kind, about) {
        (StepKind::Used, Some(about)) => format!("{name}: {about}"),
        (StepKind::Used, None) => name.to_string(),
        (_, about) => about.unwrap_or(name).to_string(),
    };
    (kind, shown(&text, LONGEST_TEXT))
}

fn open_code_steps(file: &Path, id: &str) -> Result<Vec<Step>> {
    let conn = open_usage_db(file)?;
    let mut stmt = conn.prepare(
        "SELECT p.time_created, p.data, json_extract(m.data, '$.role')
         FROM part p JOIN message m ON m.id = p.message_id
         WHERE p.session_id = ?1 ORDER BY m.time_created, m.id, p.id",
    )?;
    let mut rows = stmt.query(params![id])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let part: Value = serde_json::from_str(&row.get::<_, String>(1)?).unwrap_or_default();
        let role: Option<String> = row.get(2)?;
        let mut failed = false;
        let (kind, text) = match part["type"].as_str() {
            Some("text") if part["synthetic"] != true => {
                let kind = match role.as_deref() {
                    Some("user") => StepKind::Asked,
                    _ => StepKind::Said,
                };
                let text = shown(part["text"].as_str().unwrap_or(""), LONGEST_TEXT);
                if text.is_empty() {
                    continue;
                }
                (kind, text)
            }
            Some("tool") => {
                failed = part["state"]["status"] == "error";
                let name = part["tool"].as_str().unwrap_or("tool");
                tool_step(name, &part["state"]["input"])
            }
            Some("compaction") => (StepKind::Compacted, String::new()),
            _ => continue,
        };
        out.push(Step {
            at: row.get(0)?,
            kind,
            text,
            failed,
        });
    }
    Ok(out)
}

/// The steps of one session of this project, the oldest first.
pub fn session_steps(from: &Records, root: &Path, id: &str) -> Result<Vec<Step>> {
    let unknown = || CortexError::NotFound("no session of this project has this id".into());
    // The id becomes a lookup value below.
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    if id.is_empty() || id.len() > 100 || !id.chars().all(plain) {
        return Err(unknown());
    }
    let mut filter = Filter::new(root);
    let Some(file) = from.open_code.as_ref().filter(|f| f.is_file()) else {
        return Err(unknown());
    };
    let folder: Option<String> = open_usage_db(file)?
        .query_row("SELECT directory FROM session WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .optional()?;
    if !filter.matches(folder.as_deref()) {
        return Err(unknown());
    }
    let mut steps = open_code_steps(file, id)?;
    let extra = steps.len().saturating_sub(MAX_STEPS);
    steps.drain(..extra);
    Ok(steps)
}
