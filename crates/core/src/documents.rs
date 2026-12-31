//! Search in the written part of a project: Markdown by section, and the keys
//! of JSON, YAML and TOML files. The files are read when somebody asks, so an
//! answer is never older than the file, and nothing is stored.

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::code_names::{PromptWords, segments};
use crate::error::{CortexError, Result};
use crate::store::Store;
use crate::util::{estimate_tokens, path_to_slash, truncate_words};

const MAX_FILES: usize = 2000;
const MAX_TOTAL_BYTES: u64 = 24 * 1024 * 1024;
/// More keys than this are data, not settings: a word list, a recorded answer.
const MAX_KEYS: usize = 300;
const MAX_FROM_ONE_FILE: usize = 3;
const EXCERPT_CHARS: usize = 160;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentHit {
    pub file_path: String,
    /// The headings that lead to the section, or the key: `server.port`.
    pub title: String,
    pub start_line: u32,
    pub end_line: u32,
    pub tokens: usize,
    /// The line that fits best.
    pub excerpt: String,
}

#[derive(Debug, PartialEq)]
struct Section {
    title: String,
    /// First and last line, counted from 1.
    lines: (usize, usize),
}

fn kind_of(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next()?.to_lowercase();
    // Written by programs, long, and without an answer for anybody.
    let is_made = name.contains("-lock.") || name.contains(".lock.") || name.contains(".min.");
    if is_made || name == "npm-shrinkwrap.json" {
        return None;
    }
    match name.rsplit_once('.')?.1 {
        "md" | "mdx" | "markdown" => Some("markdown"),
        "json" | "jsonc" | "json5" => Some("json"),
        "yaml" | "yml" => Some("yaml"),
        "toml" => Some("toml"),
        _ => None,
    }
}

/// Turns the lines where something begins into sections up to the next one.
fn until_next(starts: Vec<(usize, String)>, last: usize) -> Vec<Section> {
    let ends: Vec<usize> = starts.iter().skip(1).map(|(line, _)| line - 1).collect();
    let ends = ends.into_iter().chain([last]);
    let sections = starts.into_iter().zip(ends);
    sections
        .map(|((start, title), end)| Section {
            title,
            lines: (start, end.max(start)),
        })
        .collect()
}

fn markdown(text: &str) -> Vec<Section> {
    let mut starts = vec![(1, String::new())];
    let mut above: Vec<(usize, String)> = Vec::new();
    let mut fence: Option<&str> = None;
    let mut lines = 0;
    for (at, line) in text.lines().enumerate() {
        lines = at + 1;
        let indent = line.len() - line.trim_start_matches(' ').len();
        let line = line.trim();
        let mark = ["```", "~~~"].into_iter().find(|m| line.starts_with(m));
        match (fence, mark) {
            (Some(open), Some(mark)) if open == mark => fence = None,
            (None, Some(mark)) => fence = Some(mark),
            _ => {}
        }
        let level = line.len() - line.trim_start_matches('#').len();
        let title = &line[level..];
        if fence.is_some()
            || indent > 3
            || !(1..=6).contains(&level)
            || !title.starts_with([' ', '\t'])
        {
            continue;
        }
        above.retain(|(l, _)| *l < level);
        above.push((level, title.trim().trim_end_matches('#').trim().to_string()));
        // The title of the whole document stands above every section.
        let from = usize::from(above.len() > 1 && above[0].0 == 1);
        let path: Vec<&str> = above[from..].iter().map(|(_, t)| t.as_str()).collect();
        starts.push((lines, path.join(" > ")));
    }
    if starts.get(1).is_some_and(|(line, _)| *line == 1) {
        starts.remove(0);
    }
    until_next(starts, lines)
}

/// Keys of the first two levels of an object, each with its line.
fn json(text: &str) -> Vec<Section> {
    let bytes = text.as_bytes();
    let (mut line, mut at) = (1, 0);
    // What is open: true for an object.
    let mut open: Vec<bool> = Vec::new();
    let mut first = String::new();
    let mut starts: Vec<(usize, String)> = Vec::new();
    while at < bytes.len() {
        match bytes[at] {
            b'\n' => line += 1,
            b'{' | b'[' => open.push(bytes[at] == b'{'),
            b'}' | b']' => _ = open.pop(),
            b'/' if bytes.get(at + 1) == Some(&b'/') => {
                while bytes.get(at + 1).is_some_and(|b| *b != b'\n') {
                    at += 1;
                }
            }
            b'"' => {
                let from = at + 1;
                at += 1;
                while at < bytes.len() && bytes[at] != b'"' {
                    line += usize::from(bytes[at] == b'\n');
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
                let rest = text.get(at + 1..).unwrap_or_default().trim_start();
                if let Some(key) = text.get(from..at)
                    && rest.starts_with(':')
                    && matches!(open[..], [true] | [true, true])
                {
                    if open.len() == 1 {
                        first = key.to_string();
                        starts.push((line, first.clone()));
                    } else {
                        starts.push((line, format!("{first}.{key}")));
                    }
                }
            }
            _ => {}
        }
        at += 1;
    }
    leaves(until_next(starts, text.lines().count()))
}

/// A key that only holds other keys says nothing that they do not say.
fn leaves(sections: Vec<Section>) -> Vec<Section> {
    let is_parent = |at: usize| {
        let next = sections.get(at + 1).map(|s| s.title.as_str());
        let below = next.and_then(|n| n.strip_prefix(sections[at].title.as_str()));
        below.is_some_and(|n| n.starts_with('.'))
    };
    let parents: Vec<bool> = (0..sections.len()).map(is_parent).collect();
    let both = sections.into_iter().zip(parents);
    both.filter(|(_, is_parent)| !is_parent)
        .map(|(section, _)| section)
        .collect()
}

fn yaml(text: &str) -> Vec<Section> {
    let mut starts: Vec<(usize, String)> = Vec::new();
    let mut first = String::new();
    // Column of the second level below the current first key.
    let mut second: Option<usize> = None;
    for (at, line) in text.lines().enumerate() {
        let indent = line.len() - line.trim_start_matches(' ').len();
        let line = line.trim_start();
        if line.is_empty() || line.starts_with(['#', '-', '%']) {
            continue;
        }
        if indent > 0 && *second.get_or_insert(indent) != indent {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().trim_matches(['"', '\'']);
        let is_key = !key.is_empty() && (value.is_empty() || value.starts_with([' ', '\t']));
        if !is_key || key.contains([' ', '{', '"']) {
            continue;
        }
        if indent == 0 {
            // The lines below a text block (`|`) are no keys.
            let is_text = value.trim_start().starts_with(['|', '>']);
            second = is_text.then_some(usize::MAX);
            first = key.to_string();
            starts.push((at + 1, first.clone()));
        } else if !first.is_empty() {
            starts.push((at + 1, format!("{first}.{key}")));
        }
    }
    leaves(until_next(starts, text.lines().count()))
}

fn toml(text: &str) -> Vec<Section> {
    let mut starts: Vec<(usize, String)> = Vec::new();
    let mut table = String::new();
    let mut open = 0i32;
    for (at, line) in text.lines().enumerate() {
        let line = line.split(" #").next().unwrap_or_default().trim();
        // Inside a list that goes over several lines.
        let was_open = open > 0;
        if !line.starts_with('[') || was_open {
            let brackets = |c| line.matches(c).count() as i32;
            open += brackets('[') - brackets(']');
        }
        if was_open || line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            table = line.trim_matches(['[', ']']).trim().to_string();
            starts.push((at + 1, table.clone()));
        } else if let Some((key, _)) = line.split_once('=') {
            let key = key.trim().trim_matches('"');
            let dot = if table.is_empty() { "" } else { "." };
            starts.push((at + 1, format!("{table}{dot}{key}")));
        }
    }
    leaves(until_next(starts, text.lines().count()))
}

fn sections(kind: &str, text: &str) -> Vec<Section> {
    let found = match kind {
        "markdown" => return markdown(text),
        "json" => json(text),
        "yaml" => yaml(text),
        _ => toml(text),
    };
    match found.len() {
        ..=MAX_KEYS => found,
        _ => Vec::new(),
    }
}

/// A section that shares a word with the question.
struct Found {
    path: String,
    section: Section,
    text: String,
    in_title: HashSet<usize>,
    in_text: HashSet<usize>,
    words: usize,
}

impl Store {
    /// Sections of the project's documents and settings files that answer a
    /// question, best first. One shared word is enough only when the question
    /// has no other.
    pub fn search_documents(
        &self,
        project_id: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<DocumentHit>> {
        let query = query.trim();
        if query.is_empty() {
            return Err(CortexError::invalid("query must not be empty"));
        }
        let project = self.require_project(project_id)?;
        let root = crate::checkpoint::project_root(&project)?;
        let Some(asked) = PromptWords::new(query) else {
            return Ok(Vec::new());
        };
        let max_bytes = (self.setting_int("code.max_file_kb").clamp(16, 2048) as u64) * 1024;
        let data = &self.paths().root;
        let files =
            crate::checkpoint::list_workspace_files_excluding(&root, std::slice::from_ref(data));
        let (mut count, mut bytes) = (0, 0);
        let (mut total, mut total_words) = (0usize, 0usize);
        let mut found: Vec<Found> = Vec::new();
        let mut seen_in = vec![0usize; asked.len()];
        for file in files {
            let Ok(rel) = file.strip_prefix(&root) else {
                continue;
            };
            let path = path_to_slash(rel);
            let Some(kind) = kind_of(&path) else { continue };
            let size = std::fs::symlink_metadata(&file).map_or(u64::MAX, |m| m.len());
            if size > max_bytes || path.chars().any(char::is_control) {
                continue;
            }
            count += 1;
            bytes += size;
            if count > MAX_FILES || bytes > MAX_TOTAL_BYTES {
                break;
            }
            let Ok(text) = crate::code_index::read_workspace_text(&root, &path, data) else {
                continue;
            };
            let lines: Vec<&str> = text.lines().collect();
            for section in sections(kind, &text) {
                let (from, to) = section.lines;
                let body = lines[from - 1..to.min(lines.len())].join("\n");
                let parts = segments(&body);
                total += 1;
                total_words += parts.len();
                let in_text = asked.used_in(&parts);
                // The name of the file belongs to what a section is about.
                let stem = Path::new(&path).file_stem().unwrap_or_default();
                let title = format!("{} {}", stem.to_string_lossy(), section.title);
                let in_title = asked.used_in(&segments(&title));
                for at in in_text.union(&in_title) {
                    seen_in[*at] += 1;
                }
                if !in_text.is_empty() || !in_title.is_empty() {
                    found.push(Found {
                        path: path.clone(),
                        section,
                        text: body,
                        in_title,
                        in_text,
                        words: parts.len(),
                    });
                }
            }
        }
        let needed = asked.len().min(2);
        found.retain(|f| f.in_text.union(&f.in_title).count() >= needed);
        let average = (total_words as f32 / total.max(1) as f32).max(1.0);
        let weight = |at: &usize| {
            let seen = seen_in[*at] as f32;
            (1.0 + (total as f32 - seen + 0.5) / (seen + 0.5)).ln()
        };
        let score = |f: &Found| {
            let length = 0.5 + 0.5 * f.words as f32 / average;
            let text: f32 = f.in_text.iter().map(weight).sum();
            let title: f32 = f.in_title.iter().map(weight).sum();
            // Many words of the question count for more than one rare word.
            let part = f.in_text.union(&f.in_title).count() as f32 / asked.len() as f32;
            (2.0 * text / (1.0 + length) + 1.5 * title) * (0.5 + part)
        };
        let mut found: Vec<(f32, Found)> = found.into_iter().map(|f| (score(&f), f)).collect();
        found.sort_by(|(a, x), (b, y)| {
            b.total_cmp(a)
                .then_with(|| x.path.cmp(&y.path))
                .then_with(|| x.section.lines.cmp(&y.section.lines))
        });
        let mut out: Vec<DocumentHit> = Vec::new();
        for (_, f) in found {
            if out.len() >= limit.clamp(1, 25) {
                break;
            }
            if out.iter().filter(|h| h.file_path == f.path).count() >= MAX_FROM_ONE_FILE {
                continue;
            }
            let fits = |line: &&str| asked.used_in(&segments(line)).len();
            // The heading is shown already.
            let body = f.text.lines().filter(|l| !l.trim().is_empty());
            let body = body.filter(|l| !l.starts_with('#'));
            let best = body.rev().max_by_key(fits).unwrap_or_default();
            let clean = |text: &str| {
                let (text, _) = crate::redact::redact_secrets(text);
                crate::redact::sanitize_line(&text).0
            };
            out.push(DocumentHit {
                title: truncate_words(&clean(&f.section.title), EXCERPT_CHARS),
                start_line: f.section.lines.0 as u32,
                end_line: f.section.lines.1 as u32,
                tokens: estimate_tokens(&f.text),
                excerpt: truncate_words(&clean(best.trim()), EXCERPT_CHARS),
                file_path: f.path,
            });
        }
        Ok(out)
    }
}

/// One line for each section; the agent reads the lines it needs itself.
pub fn format_documents(hits: &[DocumentHit]) -> String {
    let lines = hits.iter().map(|h| {
        let title = if h.title.is_empty() { "" } else { " " };
        let (path, from, to) = (&h.file_path, h.start_line, h.end_line);
        format!(
            "- {path}:{from}-{to}{title}{} (~{} tokens): {}",
            h.title, h.tokens, h.excerpt
        )
    });
    lines.collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(kind: &str, text: &str) -> Vec<String> {
        sections(kind, text)
            .iter()
            .map(|s| format!("{}-{} {}", s.lines.0, s.lines.1, s.title))
            .collect()
    }

    #[test]
    fn a_document_is_cut_at_its_headings() {
        let text = "intro\n# A\none\n## B ##\n```sh\n# no heading\n```\n## C\n### D\n#tag\n";
        assert_eq!(
            seen("markdown", text),
            ["1-1 ", "2-3 A", "4-7 B", "8-8 C", "9-10 C > D"]
        );
        assert_eq!(seen("markdown", "# Only\n"), ["1-1 Only"]);
        assert_eq!(seen("markdown", "").len(), 1);
    }

    #[test]
    fn settings_are_found_by_their_keys() {
        let text = "{\n  \"name\": \"a:b\",\n  \"scripts\": {\n    \"dev\": \"x \\\" y\",\n    \"deep\": { \"no\": [ { \"n\": 1 } ] }\n  }\n}";
        assert_eq!(
            seen("json", text),
            ["2-2 name", "4-4 scripts.dev", "5-7 scripts.deep"]
        );
        let text = "# c\nserver:\n  port: 80\n  hosts:\n    - a: 1\nrun: |\n  echo: no\nlast: 1\n";
        assert_eq!(
            seen("yaml", text),
            ["3-3 server.port", "4-5 server.hosts", "6-7 run", "8-8 last"]
        );
        let text =
            "a = 1\n[server]\nport = 80 # why\nlist = [\n  \"x = 1\",\n]\n[[bin]]\nname = \"n\"\n";
        assert_eq!(
            seen("toml", text),
            [
                "1-1 a",
                "3-3 server.port",
                "4-6 server.list",
                "8-8 bin.name"
            ]
        );
        let many: String = (0..400).map(|i| format!("k{i}: 1\n")).collect();
        assert!(seen("yaml", &many).is_empty());
    }

    #[test]
    fn broken_files_end_quietly() {
        for text in ["{\"a", "{\"a\\", "}}]]", "\"", "[[[", "ı: \"\\", "{\"ı\":"] {
            for kind in ["json", "yaml", "toml", "markdown"] {
                sections(kind, text);
            }
        }
    }
}
