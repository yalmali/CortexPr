//! Reasons written in the code: `WHY:`, `NOTE:`, `HACK:`, `FIXME:` and
//! references to decision records. They stay in the code, which is where they
//! are kept up to date; saving them as memory only proposes them for review.

use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;

use crate::error::Result;
use crate::model::{NodeKind, RememberInput};
use crate::store::Store;
use crate::util::{collapse_ws, truncate_words};

const MAX_REASONS: usize = 200;
const MAX_LINES: usize = 6;

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reason {
    pub file_path: String,
    pub line: usize,
    /// `why`, `note`, `hack`, `fixme` or `adr`.
    pub tag: String,
    pub text: String,
}

/// The text of a line that is only a comment.
fn comment(line: &str) -> Option<&str> {
    let t = line.trim();
    if t == "*/" {
        return None;
    }
    let body = ["///", "//!", "//", "/**", "/*", "#", "--", "*", ";;"]
        .iter()
        .find_map(|p| t.strip_prefix(p))?;
    Some(body.trim_end_matches("*/").trim())
}

fn reasons_in(file_path: &str, text: &str) -> Vec<Reason> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"^(?:(WHY|NOTE|HACK|FIXME)(?:\([^)]*\))?:\s*\S|.*\b(ADR[- ]?\d+)\b)")
            .expect("static regex")
    });
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<Reason> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let start = i;
        i += 1;
        let Some(c) = comment(lines[start]).and_then(|t| re.captures(t)) else {
            continue;
        };
        let mut body = vec![comment(lines[start]).unwrap_or_default()];
        // The comment goes on until a blank line, code or the next tag.
        while body.len() < MAX_LINES
            && let Some(next) = lines.get(i).and_then(|l| comment(l))
            && !next.is_empty()
            && !re.is_match(next)
        {
            body.push(next);
            i += 1;
        }
        let tag = c
            .get(1)
            .map_or("adr".to_string(), |m| m.as_str().to_lowercase());
        out.push(Reason {
            file_path: file_path.to_string(),
            line: start + 1,
            tag,
            text: truncate_words(
                &crate::redact::sanitize_untrusted(&collapse_ws(&body.join(" "))).0,
                300,
            ),
        });
    }
    out
}

impl Store {
    /// Reasons in the indexed files, or below `path`. Read from disk each time.
    pub fn code_reasons(&self, project_id: &str, path: Option<&str>) -> Result<Vec<Reason>> {
        let project = self.require_project(project_id)?;
        let root = crate::checkpoint::project_root(&project)?;
        let prefix = path.map(|p| p.trim().replace('\\', "/"));
        let prefix = prefix
            .as_deref()
            .map(|p| p.trim_start_matches("./").trim_end_matches('/'));
        let mut stmt = self
            .conn()
            .prepare("SELECT path FROM code_files WHERE project_id = ?1 ORDER BY path")?;
        let files = stmt
            .query_map([project_id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Vec::new();
        for file in files {
            if let Some(p) = prefix.filter(|p| !p.is_empty())
                && file != p
                && !file.starts_with(&format!("{p}/"))
            {
                continue;
            }
            out.extend(self.reasons_in_file(&root, &file));
            if out.len() >= MAX_REASONS {
                out.truncate(MAX_REASONS);
                break;
            }
        }
        Ok(out)
    }

    pub(crate) fn reasons_in_file(&self, root: &Path, file: &str) -> Vec<Reason> {
        crate::code_index::read_workspace_text(root, file, &self.paths().root)
            .map(|text| reasons_in(file, &text))
            .unwrap_or_default()
    }

    /// Put the reasons into the review queue. Returns how many were new.
    pub fn propose_code_reasons(&self, project_id: &str, reasons: &[Reason]) -> Result<usize> {
        let mut added = 0;
        for reason in reasons.iter().cloned() {
            let kind = match reason.tag.as_str() {
                "why" | "adr" => NodeKind::Decision,
                _ => NodeKind::Note,
            };
            let outcome = self.remember(
                project_id,
                RememberInput {
                    kind: Some(kind.as_str().to_string()),
                    title: truncate_words(&reason.text, 100),
                    content: reason.text,
                    file_path: Some(reason.file_path),
                    tags: vec!["from-code".into()],
                    capture: true,
                    ..Default::default()
                },
            )?;
            added += usize::from(!outcome.deduped);
        }
        Ok(added)
    }
}
