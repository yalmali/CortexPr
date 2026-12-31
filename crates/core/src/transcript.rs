//! The host's own record of a session. After compaction the summary is all an
//! agent has left; the original messages are still on disk and can be searched.
//! Nothing is copied from it, only its path is kept.

use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::store::Store;
use crate::util::path_to_slash;

/// Only the end of a very long session is read.
const MAX_BYTES: u64 = 48 * 1024 * 1024;
const MAX_LISTED_FILES: usize = 25;

#[derive(Default, Serialize, Deserialize)]
struct Compacted {
    path: PathBuf,
}

pub(crate) struct Message {
    pub role: &'static str,
    pub time: String,
    pub text: String,
}

fn transcript_path(input: &Value) -> Option<PathBuf> {
    let path = PathBuf::from(input.get("transcript_path")?.as_str()?);
    is_transcript(&path).then_some(path)
}

fn is_transcript(path: &Path) -> bool {
    path.is_absolute()
        && path.extension().is_some_and(|x| x == "jsonl")
        && fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}

pub(crate) fn entries(path: &Path) -> impl Iterator<Item = Value> {
    let open = || {
        let mut file = fs::File::open(path).ok()?;
        let skip = file.metadata().ok()?.len().saturating_sub(MAX_BYTES);
        file.seek(SeekFrom::Start(skip)).ok()?;
        Some(BufReader::new(file))
    };
    open()
        .into_iter()
        .flat_map(|r| r.split(b'\n').map_while(|l| l.ok()))
        .filter_map(|line| serde_json::from_slice::<Value>(&line).ok())
        .filter(|v| v["isMeta"] != true)
}

pub(crate) fn parts(entry: &Value) -> &[Value] {
    entry
        .pointer("/message/content")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// From the beginning, however long the session is.
pub(crate) fn first_entries(path: &Path) -> impl Iterator<Item = Value> {
    let file = fs::File::open(path).ok();
    file.into_iter()
        .flat_map(|f| BufReader::new(f).split(b'\n').map_while(|l| l.ok()))
        .filter_map(|line| serde_json::from_slice::<Value>(&line).ok())
        .filter(|v| v["isMeta"] != true)
}

/// What people and the agent wrote; tool calls and their output are left out.
fn messages(path: &Path) -> impl Iterator<Item = Message> {
    entries(path).filter_map(|entry| {
        let role = match entry["type"].as_str()? {
            "user" => "user",
            "assistant" => "assistant",
            _ => return None,
        };
        let text = match entry.pointer("/message/content")? {
            Value::String(s) => s.clone(),
            _ => parts(&entry)
                .iter()
                .filter(|p| p["type"] == "text")
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        };
        (!text.trim().is_empty()).then(|| Message {
            role,
            time: entry["timestamp"]
                .as_str()
                .unwrap_or("")
                .chars()
                .take(16)
                .collect(),
            text,
        })
    })
}

/// (changed, read) files of the whole session, newest first, below `root`.
pub(crate) fn touched_files(input: &Value, root: &Path) -> (Vec<String>, Vec<String>) {
    let Some(path) = transcript_path(input) else {
        return Default::default();
    };
    let (mut changed, mut read) = (Vec::new(), Vec::new());
    for entry in entries(&path) {
        for part in parts(&entry).iter().filter(|p| p["type"] == "tool_use") {
            let list = match part["name"].as_str() {
                Some("Edit" | "MultiEdit" | "Write" | "NotebookEdit") => &mut changed,
                Some("Read") => &mut read,
                _ => continue,
            };
            let file = part.pointer("/input/file_path").and_then(Value::as_str);
            if let Some(rel) = file.and_then(|f| Path::new(f).strip_prefix(root).ok()) {
                list.push(path_to_slash(rel));
            }
        }
    }
    let newest = |list: Vec<String>, skip: &HashSet<String>| {
        let mut seen = skip.clone();
        list.into_iter()
            .rev()
            .filter(|f| seen.insert(f.clone()))
            .take(MAX_LISTED_FILES)
            .collect::<Vec<_>>()
    };
    let changed = newest(changed, &HashSet::new());
    let read = newest(read, &changed.iter().cloned().collect());
    (changed, read)
}

impl Store {
    fn compacted_path(&self, project_id: &str) -> PathBuf {
        self.paths()
            .root
            .join("transcripts")
            .join(format!("{project_id}.json"))
    }

    /// Remember where the messages of a compacted session are.
    pub(crate) fn note_compacted(&self, project_id: &str, input: &Value) -> bool {
        let Some(path) = transcript_path(input) else {
            return false;
        };
        let Ok(body) = serde_json::to_string(&Compacted { path }) else {
            return false;
        };
        crate::hooks::write_session_state(&self.compacted_path(project_id), &body)
    }

    /// Messages of the project's last compacted session that contain most of
    /// the query's words, best first. `None` when no session was compacted.
    pub(crate) fn search_messages(
        &self,
        project_id: &str,
        query: &str,
        limit: usize,
    ) -> Option<Vec<(Message, String)>> {
        let text = fs::read_to_string(self.compacted_path(project_id)).ok()?;
        let path = serde_json::from_str::<Compacted>(&text).ok()?.path;
        if !is_transcript(&path) {
            return None;
        }
        let words: Vec<String> = crate::store::query_tokens(query)
            .iter()
            .map(|w| crate::skill_route::fold_ascii(w))
            .collect();
        let mut hits: Vec<(usize, usize, Message, String)> = Vec::new();
        for (at, message) in messages(&path).enumerate() {
            let folded = crate::skill_route::fold_ascii(&message.text);
            let found = words.iter().filter(|w| folded.contains(w.as_str())).count();
            if found == 0 || found * 2 < words.len() {
                continue;
            }
            // Redact the whole message first: a cut could split a key.
            let clean = crate::redact::redact_secrets(&message.text).0;
            let clean = crate::redact::sanitize_untrusted(&clean).0;
            let excerpt = crate::snippet::select_snippet(&clean, query, 400);
            hits.push((found, at, message, excerpt));
        }
        hits.sort_by_key(|(found, at, ..)| std::cmp::Reverse((*found, *at)));
        hits.truncate(limit);
        Some(
            hits.into_iter()
                .map(|(_, _, m, excerpt)| (m, excerpt))
                .collect(),
        )
    }
}
