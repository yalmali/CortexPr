//! Uses of a name read from the files themselves.
//!
//! The stored call graph only knows `name(` inside a function and keeps a
//! limited number of calls for each. This scan runs when somebody asks for
//! references, so it finds the rest without a larger index: imports under
//! another name, functions passed as values and calls outside any function.

use regex::Regex;
use rusqlite::params;

use crate::checkpoint::project_root;
use crate::error::Result;
use crate::store::Store;

/// The indexed definition a use sits in.
#[derive(Debug, Clone)]
pub(crate) struct Enclosing {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub start_line: u32,
    end_line: u32,
}

#[derive(Debug, Clone)]
pub(crate) struct NameUse {
    pub file_path: String,
    pub file_sha: String,
    pub line: u32,
    pub text: String,
    pub from: Option<Enclosing>,
}

fn word(name: &str) -> Option<Regex> {
    // `$` is part of a JavaScript name, but no word character for `\b`.
    Regex::new(&format!(r"(?:^|[^\w$]){}(?:$|[^\w$])", regex::escape(name))).ok()
}

fn is_comment(line: &str, lang: &str) -> bool {
    let line = line.trim_start();
    if lang == "python" {
        return line.starts_with('#');
    }
    line.starts_with("//") || line.starts_with("/*") || line.starts_with("* ") || line == "*"
}

impl Store {
    /// Places in the indexed files that use one of `names`, a list for each
    /// name: at most one place for each enclosing definition and imports apart.
    /// A definition of the name itself and comment lines do not count.
    pub(crate) fn name_uses(&self, project_id: &str, names: &[&str]) -> Result<Vec<Vec<NameUse>>> {
        let project = self.require_project(project_id)?;
        let root = project_root(&project)?;
        let mut out = vec![Vec::new(); names.len()];
        let searches: Vec<(Regex, Option<Regex>)> = names
            .iter()
            .filter_map(|name| {
                let alias = format!(r"\b{}\s+as\s+([A-Za-z_]\w*)", regex::escape(name));
                Some((word(name)?, Regex::new(&alias).ok()))
            })
            .collect();
        let mut files = self.conn().prepare_cached(
            "SELECT path, sha, lang FROM code_files WHERE project_id = ?1 ORDER BY path",
        )?;
        let files = files
            .query_map(params![project_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<rusqlite::Result<Vec<(String, String, String)>>>()?;
        for (path, sha, lang) in files {
            // Unreadable files are left out; the index reports them.
            let Ok(text) = crate::code_index::read_workspace_text(&root, &path, &self.paths().root)
            else {
                continue;
            };
            let mut indexed: Option<(String, Vec<Enclosing>)> = None;
            for ((name, (name_re, alias_re)), found) in names.iter().zip(&searches).zip(&mut out) {
                if !text.contains(name) {
                    continue;
                }
                let alias = alias_re
                    .as_ref()
                    .and_then(|re| re.captures(&text))
                    .and_then(|c| word(&c[1]));
                let mut seen: Vec<String> = Vec::new();
                for (i, line) in text.lines().enumerate() {
                    let hit = |re: &Regex| re.is_match(line);
                    if !(hit(name_re) || alias.as_ref().is_some_and(hit)) || is_comment(line, &lang)
                    {
                        continue;
                    }
                    let (now, symbols) = match &mut indexed {
                        Some(known) => known,
                        None => {
                            let now = crate::ids::full_hash(text.as_bytes());
                            // Edited since it was indexed: the stored lines are old.
                            let symbols = if now == sha {
                                self.enclosing_symbols(project_id, &path)?
                            } else {
                                Vec::new()
                            };
                            indexed.insert((now, symbols))
                        }
                    };
                    let number = i as u32 + 1;
                    let from = symbols
                        .iter()
                        .filter(|s| s.start_line <= number && number <= s.end_line)
                        .min_by_key(|s| s.end_line - s.start_line);
                    if from.is_some_and(|s| s.name == *name || seen.contains(&s.id)) {
                        continue;
                    }
                    if let Some(s) = from {
                        seen.push(s.id.clone());
                    }
                    found.push(NameUse {
                        file_path: path.clone(),
                        file_sha: now.clone(),
                        line: number,
                        text: line.trim().to_string(),
                        from: from.cloned(),
                    });
                }
            }
        }
        Ok(out)
    }

    fn enclosing_symbols(&self, project_id: &str, path: &str) -> Result<Vec<Enclosing>> {
        let mut stmt = self.conn().prepare_cached(
            "SELECT id, kind, name, start_line, end_line FROM code_symbols
             WHERE project_id = ?1 AND file_path = ?2",
        )?;
        let rows = stmt.query_map(params![project_id, path], |r| {
            Ok(Enclosing {
                id: r.get(0)?,
                kind: r.get(1)?,
                name: r.get(2)?,
                start_line: r.get(3)?,
                end_line: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
