//! Earlier sessions of the agents, step by step: what was asked, said, run and
//! changed. Read from the records that Claude Code and OpenCode keep on this
//! computer; nothing is copied or kept.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;

use crate::error::{CortexError, Result};
use crate::redact::{redact_secrets, sanitize_line};
use crate::transcript::{entries, parts};
use crate::usage::{Filter, collect_transcripts, open_usage_db};
use crate::util::{ms_from_iso, truncate_words};

/// Of a very long session the newest steps are shown.
const MAX_STEPS: usize = 2_000;
const LONGEST_TEXT: usize = 400;
const LONGEST_TITLE: usize = 90;
/// Lines looked at for the folder and the first request of a session.
const HEAD_LINES: usize = 60;

/// Where the records of the programs are.
#[derive(Debug, Clone)]
pub struct Records {
    pub claude: PathBuf,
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

const CLAUDE: &str = "Claude Code";
const OPEN_CODE: &str = "OpenCode";

fn shown(text: &str, longest: usize) -> String {
    let clean = redact_secrets(text).0;
    truncate_words(&sanitize_line(&clean).0, longest)
}

fn time_of(entry: &Value) -> i64 {
    let time = entry["timestamp"].as_str();
    time.and_then(ms_from_iso).unwrap_or(0)
}

/// Written by the person, without what the program adds by itself.
fn asked(entry: &Value) -> Option<String> {
    if entry["type"] != "user" || entry["isCompactSummary"] == true {
        return None;
    }
    let text = match entry.pointer("/message/content")? {
        Value::String(text) => text.clone(),
        _ => {
            let texts = parts(entry).iter().filter(|p| p["type"] == "text");
            let texts: Vec<&str> = texts.filter_map(|p| p["text"].as_str()).collect();
            texts.join("\n")
        }
    };
    let words = crate::hooks::user_words(&text).trim();
    (!words.is_empty()).then(|| words.to_string())
}

fn claude_sessions(folder: &Path, filter: &mut Filter, limit: usize) -> Vec<Session> {
    let mut files = Vec::new();
    collect_transcripts(folder, 0, &mut files);
    // Helpers of a session have records of their own in a folder below it.
    files.retain(|f| !f.components().any(|c| c.as_os_str() == "subagents"));
    let mut dated: Vec<(i64, PathBuf)> = files
        .into_iter()
        .filter_map(|file| {
            let changed = fs::metadata(&file).ok()?.modified().ok()?;
            let since = changed.duration_since(std::time::UNIX_EPOCH).ok()?;
            Some((since.as_millis() as i64, file))
        })
        .collect();
    dated.sort_by(|a, b| b.cmp(a));
    let mut out = Vec::new();
    for (at, file) in dated {
        let (mut place, mut title) = (None, None);
        for entry in crate::transcript::first_entries(&file).take(HEAD_LINES) {
            if place.is_none() {
                place = entry["cwd"].as_str().map(str::to_string);
            }
            title = title.or_else(|| asked(&entry));
            if place.is_some() && title.is_some() {
                break;
            }
        }
        let name = file.file_stem().and_then(|n| n.to_str());
        if let (Some(title), Some(id), true) = (title, name, filter.matches(place.as_deref())) {
            out.push(Session {
                program: CLAUDE,
                id: id.to_string(),
                title: shown(&title, LONGEST_TITLE),
                at,
            });
            if out.len() == limit {
                break;
            }
        }
    }
    out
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
    let mut out = claude_sessions(&from.claude, &mut filter, limit);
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

fn claude_steps(file: &Path) -> Vec<Step> {
    let mut out: Vec<Step> = Vec::new();
    let mut calls: HashMap<String, usize> = HashMap::new();
    for entry in entries(file).filter(|e| e["isSidechain"] != true) {
        let at = time_of(&entry);
        let mut add = |kind, text: String| {
            out.push(Step {
                at,
                kind,
                text,
                failed: false,
            });
            out.len() - 1
        };
        if entry["isCompactSummary"] == true {
            add(StepKind::Compacted, String::new());
            continue;
        }
        if let Some(words) = asked(&entry) {
            add(StepKind::Asked, shown(&words, LONGEST_TEXT));
        }
        for part in parts(&entry) {
            match part["type"].as_str() {
                Some("text") if entry["type"] == "assistant" => {
                    let text = shown(part["text"].as_str().unwrap_or(""), LONGEST_TEXT);
                    if !text.is_empty() {
                        add(StepKind::Said, text);
                    }
                }
                Some("tool_use") => {
                    let (kind, text) =
                        tool_step(part["name"].as_str().unwrap_or("tool"), &part["input"]);
                    let step = add(kind, text);
                    if let Some(id) = part["id"].as_str() {
                        calls.insert(id.to_string(), step);
                    }
                }
                _ => {}
            }
        }
        for part in parts(&entry) {
            if part["type"] == "tool_result"
                && part["is_error"] == true
                && let Some(step) = part["tool_use_id"].as_str().and_then(|id| calls.get(id))
            {
                out[*step].failed = true;
            }
        }
    }
    out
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
    // The id becomes a file name below.
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    if id.is_empty() || id.len() > 100 || !id.chars().all(plain) {
        return Err(unknown());
    }
    let mut filter = Filter::new(root);
    let mut files = Vec::new();
    collect_transcripts(&from.claude, 0, &mut files);
    let name = format!("{id}.jsonl");
    let file = files
        .into_iter()
        .find(|f| f.file_name().is_some_and(|n| n == name.as_str()));
    let mut steps = if let Some(file) = file {
        let mut heads = crate::transcript::first_entries(&file).take(HEAD_LINES);
        let place = heads.find_map(|e| e["cwd"].as_str().map(str::to_string));
        if !filter.matches(place.as_deref()) {
            return Err(unknown());
        }
        claude_steps(&file)
    } else {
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
        open_code_steps(file, id)?
    };
    let extra = steps.len().saturating_sub(MAX_STEPS);
    steps.drain(..extra);
    Ok(steps)
}
