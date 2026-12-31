//! Markdown notes become memories: an earlier Cortex export, or notes of
//! another program with or without a head (`---`). What comes in waits for
//! review, unless a person says that they know it.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{CortexError, Result};
use crate::export::EXPORT_MARKER;
use crate::model::{NodeKind, RememberInput, validate_relation};
use crate::store::{MAX_CONTENT_CHARS, MAX_TITLE_CHARS, Store};
use crate::util::truncate_chars;

const MAX_FILES: usize = 500;
const MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_TAGS: usize = 16;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub applied: bool,
    /// Titles that come in, or came in.
    pub new: Vec<String>,
    /// Already there with the same text.
    pub known: usize,
    pub links: usize,
    /// File name and reason.
    pub skipped: Vec<(String, String)>,
}

#[derive(Debug, Default)]
struct Note {
    /// File name without its ending; links name it.
    stem: String,
    input: RememberInput,
    links: Vec<(String, String)>,
}

/// The head of a note: `key: value` lines, where a list may stand on lines of
/// its own (`- a`), and the text after it.
fn head(text: &str) -> (HashMap<String, Value>, &str) {
    let text = text.trim_start_matches('\u{feff}');
    let none = (HashMap::new(), text);
    let Some(rest) = text.strip_prefix("---\n") else {
        return none;
    };
    let Some(end) = rest.find("\n---") else {
        return none;
    };
    let mut out: HashMap<String, Value> = HashMap::new();
    let mut last = String::new();
    for line in rest[..end].lines() {
        if let Some(item) = line.trim_start().strip_prefix("- ") {
            let item = Value::from(plain(item));
            match out.get_mut(&last) {
                Some(Value::Array(list)) => list.push(item),
                Some(value) if *value == "" => *value = Value::Array(vec![item]),
                _ => {}
            }
        } else if let Some((key, value)) = line.split_once(':') {
            last = key.trim().to_lowercase();
            let value = value.trim();
            let value = serde_json::from_str(value).unwrap_or_else(|_| {
                match value.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
                    Some(list) => list.split(',').map(plain).collect(),
                    None => Value::from(plain(value)),
                }
            });
            out.insert(last.clone(), value);
        }
    }
    let body = &rest[end + 4..];
    (out, body.split_once('\n').map_or("", |(_, body)| body))
}

fn plain(text: &str) -> String {
    text.trim().trim_matches(['"', '\'']).to_string()
}

/// `- relates_to: [[other-n_1]]` lines below `## Related` at the end.
fn related(body: &str) -> (&str, Vec<(String, String)>) {
    let Some(at) = body.rfind("\n## Related\n") else {
        return (body, Vec::new());
    };
    let mut links = Vec::new();
    for line in body[at..].lines().skip(2).filter(|l| !l.trim().is_empty()) {
        let link = line.strip_prefix("- ").and_then(|l| l.split_once(": [["));
        let link = link.and_then(|(relation, to)| Some((relation, to.strip_suffix("]]")?)));
        match link {
            Some((relation, to)) => links.push((relation.to_string(), to.to_string())),
            // Written by a person: part of the text.
            None => return (body, Vec::new()),
        }
    }
    (&body[..at], links)
}

fn note(stem: &str, text: &str) -> std::result::Result<Note, String> {
    let text = text.replace("\r\n", "\n");
    let (head, body) = head(&text);
    let (body, links) = related(body);
    let mut body = body.trim();
    let word = |key: &str| head.get(key).and_then(Value::as_str).map(str::trim);
    let word = |key: &str| word(key).filter(|w| !w.is_empty());
    let mut title = word("title").map(str::to_string);
    // The title is not said twice.
    if let Some(rest) = body.strip_prefix("# ") {
        let (first, rest) = rest.split_once('\n').unwrap_or((rest, ""));
        if title.as_deref().is_none_or(|t| t == first.trim()) {
            title = Some(first.trim().to_string());
            body = rest.trim();
        }
    }
    let title = title.unwrap_or_else(|| stem.replace(['-', '_'], " "));
    if body.is_empty() {
        return Err("no text".into());
    }
    let length = body.chars().count();
    if length > MAX_CONTENT_CHARS {
        return Err(format!(
            "{length} characters, more than {MAX_CONTENT_CHARS}; a long text is found better as a file of the project"
        ));
    }
    let kind = word("kind").or_else(|| word("type"));
    let kind = kind.and_then(|k| NodeKind::parse(k).ok());
    let kind = kind.unwrap_or(NodeKind::Note);
    // The evidence did not come along, so what was verified is no longer.
    let status = word("status")
        .filter(|s| kind.allowed_statuses().contains(s))
        .filter(|s| !NodeKind::status_requires_evidence(s));
    let tags = match head.get("tags") {
        Some(Value::Array(list)) => list.iter().filter_map(Value::as_str).collect(),
        Some(Value::String(text)) => text.split([',', ' ']).collect(),
        _ => Vec::new(),
    };
    let tags = tags.iter().map(|t| t.trim().trim_start_matches('#'));
    let mut tags: Vec<String> = tags
        .filter(|t| !t.is_empty() && t.chars().count() <= 40)
        .map(str::to_string)
        .collect();
    tags.truncate(MAX_TAGS);
    Ok(Note {
        stem: stem.to_string(),
        input: RememberInput {
            kind: Some(kind.as_str().into()),
            title: truncate_chars(&title, MAX_TITLE_CHARS - 1),
            content: body.to_string(),
            status: Some(status.unwrap_or(kind.default_status()).into()),
            file_path: word("file").map(str::to_string),
            source_url: word("source")
                .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
                .map(str::to_string),
            tags,
            ..Default::default()
        },
        links,
    })
}

/// The Markdown files of a folder and the folders below it, or the one file.
fn files(path: &Path) -> Result<Vec<PathBuf>> {
    let is_note = |p: &Path| {
        let ending = p.extension().and_then(|e| e.to_str()).unwrap_or_default();
        matches!(ending.to_lowercase().as_str(), "md" | "markdown")
    };
    let meta = fs::metadata(path)?;
    if meta.is_file() {
        if !is_note(path) {
            return Err(CortexError::validation("only Markdown files (.md)"));
        }
        return Ok(vec![path.to_path_buf()]);
    }
    let is_export = path.join(EXPORT_MARKER).is_file();
    let mut out = Vec::new();
    let mut open = vec![path.to_path_buf()];
    while let Some(folder) = open.pop() {
        for entry in fs::read_dir(&folder)?.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name();
            // `.obsidian`, `.git`, and the table of contents of an export.
            let is_hidden = name.to_string_lossy().starts_with('.');
            if is_hidden || is_export && name == "index.md" {
                continue;
            }
            if kind.is_dir() {
                open.push(entry.path());
            } else if kind.is_file() && is_note(&entry.path()) {
                out.push(entry.path());
            }
            if out.len() > MAX_FILES || open.len() > MAX_FILES {
                return Err(CortexError::validation(format!(
                    "more than {MAX_FILES} notes; choose a smaller folder"
                )));
            }
        }
    }
    out.sort();
    Ok(out)
}

impl Store {
    /// Without `apply` nothing is written and the report says what would come
    /// in. `is_known`: a person knows the notes, so they need no review.
    pub fn import_notes(
        &self,
        project_id: &str,
        path: &Path,
        is_known: bool,
        apply: bool,
    ) -> Result<ImportReport> {
        self.require_project(project_id)?;
        let mut report = ImportReport {
            applied: apply,
            ..Default::default()
        };
        let mut notes = Vec::new();
        for file in files(path)? {
            let shown = file
                .strip_prefix(path)
                .ok()
                .filter(|p| p.iter().count() > 0);
            let shown = shown.unwrap_or(&file).to_string_lossy().into_owned();
            let shown = crate::redact::sanitize_line(&shown).0;
            let is_small = fs::metadata(&file).is_ok_and(|m| m.len() <= MAX_FILE_BYTES);
            let text = match is_small.then(|| fs::read_to_string(&file)) {
                Some(Ok(text)) => text,
                Some(Err(_)) => {
                    report.skipped.push((shown, "no readable text".into()));
                    continue;
                }
                None => {
                    report.skipped.push((shown, "larger than 1 MB".into()));
                    continue;
                }
            };
            let stem = file.file_stem().unwrap_or_default().to_string_lossy();
            match note(&stem, &text) {
                Ok(note) => notes.push((shown, note)),
                Err(why) => report.skipped.push((shown, why)),
            }
        }
        let mut ids: HashMap<String, String> = HashMap::new();
        let mut links = Vec::new();
        for (shown, note) in notes {
            let title = note.input.title.clone();
            if !apply {
                match self.has_text(project_id, &note.input)? {
                    true => report.known += 1,
                    false => report.new.push(title),
                }
                continue;
            }
            let input = RememberInput {
                capture: !is_known,
                ..note.input
            };
            match self.remember(project_id, input) {
                Ok(saved) => {
                    match saved.deduped {
                        true => report.known += 1,
                        false => report.new.push(title),
                    }
                    links.extend(note.links.into_iter().map(|l| (saved.node.id.clone(), l)));
                    ids.insert(note.stem, saved.node.id);
                }
                // One note that was refused does not stop the others.
                Err(why) => report.skipped.push((shown, why.to_string())),
            }
        }
        for (from, (relation, to)) in links {
            // An export names a link at both ends, without its direction.
            // Only links without one are safe to make again.
            let is_even = relation == "relates_to";
            if let Some(to) = ids.get(&to).filter(|to| is_even && **to > from)
                && validate_relation(&relation).is_ok()
                && self.link(project_id, &from, to, &relation, None).is_ok()
            {
                report.links += 1;
            }
        }
        Ok(report)
    }

    fn has_text(&self, project_id: &str, input: &RememberInput) -> Result<bool> {
        let (title, _) = crate::redact::redact_secrets(&crate::util::collapse_ws(&input.title));
        let (content, _) = crate::redact::redact_secrets(input.content.trim());
        let kind = input.kind.as_deref().unwrap_or_default();
        let hash = crate::store::node_content_hash(kind, &title, &content);
        let count: i64 = self.conn().query_row(
            "SELECT COUNT(*) FROM nodes WHERE project_id = ?1 AND content_hash = ?2",
            [project_id, &hash],
            |r| r.get(0),
        )?;
        Ok(count > 0)
    }
}
