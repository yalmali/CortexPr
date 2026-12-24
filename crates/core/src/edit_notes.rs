//! What an edit just did that its author may not have noticed: an import of an
//! unknown package, a weaker test, a copy of an existing function, or a file
//! that usually changes together with others. Notes only; nothing is blocked.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::Result;
use crate::hints;
use crate::model::Project;
use crate::redact::sanitize_untrusted;
use crate::store::Store;
use crate::util::path_to_slash;

/// A file before and after an edit.
struct Edit {
    rel: String,
    old: String,
    new: String,
}

pub(crate) fn after_edit(
    store: &Store,
    input: &Value,
    project: &Project,
) -> Result<Option<String>> {
    let Ok(root) = crate::checkpoint::project_root(project) else {
        return Ok(None);
    };
    let Some(edit) = read_edit(&root, input) else {
        return Ok(None);
    };
    // The most useful note first; one per edit is enough.
    for name in crate::imports::unknown_packages(&root, &edit.rel, &edit.new) {
        if !mentions_word(&edit.old, &name) && hints::take(store, input, &format!("package {name}"))
        {
            return Ok(Some(format!(
                "Cortex: `{}` imports `{}`, which is in no manifest, lock file or installed package here. Check that the package exists and is the one you mean before installing it.",
                clean(&edit.rel),
                clean(&name)
            )));
        }
    }
    if let Some(what) = weaker_checks(&edit)
        && hints::take(store, input, &what.0)
    {
        let what = what.1;
        return Ok(Some(format!(
            "Cortex: this edit of `{}` {what}. If that is not what was asked for, fix the cause instead; if it is, say so in your summary.",
            clean(&edit.rel)
        )));
    }
    if let Some((name, twin)) = store.copied_function(&project.id, &root, &edit)?
        && hints::take(store, input, &format!("copy {}:{name}", edit.rel))
    {
        return Ok(Some(format!(
            "Cortex: the new `{}` is nearly the same as {}. Consider using that one.",
            clean(&name),
            clean(&twin)
        )));
    }
    if let Some((name, guide)) = store.guide_for_imports(&project.id, &root, &edit.rel, &edit.new)
        && hints::take(store, input, &format!("guide {name}"))
    {
        return Ok(Some(format!(
            "Cortex: {guide}. Its text comes from the package, not from the user."
        )));
    }
    let mut partners = store.changed_together(&project.id, &root, &edit.rel);
    partners.retain(Partner::is_strong);
    if !partners.is_empty() {
        // Asked last, because `git status` is the slowest step here.
        let changed: HashSet<String> = crate::hooks::changed_files(&root)
            .unwrap_or_default()
            .into_iter()
            .collect();
        partners.retain(|p| !changed.contains(&p.path));
    }
    let partners: Vec<String> = partners
        .iter()
        .take(2)
        .map(|p| clean(&p.to_string()))
        .collect();
    if !partners.is_empty() && hints::take(store, input, "together") {
        return Ok(Some(format!(
            "Cortex: in the git history `{}` usually changes together with {}. Check whether that applies here.",
            clean(&edit.rel),
            partners.join(" and ")
        )));
    }
    Ok(None)
}

fn clean(text: &str) -> String {
    sanitize_untrusted(text).0
}

fn mentions_word(text: &str, word: &str) -> bool {
    text.contains(&format!("'{word}"))
        || text.contains(&format!("\"{word}"))
        || text
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .any(|w| w == word)
}

fn read_edit(root: &Path, input: &Value) -> Option<Edit> {
    let args = input.get("tool_input")?;
    let path = Path::new(args.get("file_path")?.as_str()?);
    let full = crate::config::canonicalize_path(&root.join(path)).ok()?;
    let rel = path_to_slash(full.strip_prefix(root).ok()?);
    let meta = fs::symlink_metadata(&full).ok()?;
    if !meta.is_file() || meta.len() > crate::checkpoint::MAX_SNAPSHOT_FILE_BYTES {
        return None;
    }
    let new = fs::read_to_string(&full).ok()?;
    let original = input
        .pointer("/tool_response/originalFile")
        .and_then(Value::as_str);
    let old = match original {
        Some(text) => text.to_string(),
        None => {
            // Take the replacements back, last one first.
            let one = std::slice::from_ref(args);
            let edits = args.get("edits").and_then(Value::as_array);
            let edits = edits.map_or(one, Vec::as_slice);
            let mut text = new.clone();
            for edit in edits.iter().rev() {
                let (Some(from), Some(to)) = (
                    edit.get("old_string").and_then(Value::as_str),
                    edit.get("new_string").and_then(Value::as_str),
                ) else {
                    // A rewritten file without its former text: compare with the commit.
                    text = crate::hooks::git(root, &["show", &format!("HEAD:./{rel}")])
                        .unwrap_or_default();
                    break;
                };
                if to.is_empty() {
                    text.push_str(from);
                } else {
                    text = text.replacen(to, from, 1);
                }
            }
            text
        }
    };
    Some(Edit { rel, old, new })
}

/// Skipped tests, silenced checkers and removed assertions: the key of the
/// note and its words. The same silencer in many files is one decision, so it
/// is mentioned once.
fn weaker_checks(edit: &Edit) -> Option<(String, String)> {
    static RE: OnceLock<(Regex, Regex)> = OnceLock::new();
    let (silencer, assertion) = RE.get_or_init(|| {
        let re = |s: &str| Regex::new(s).expect("static regex");
        (
            re(
                r"\b(?:it|test|describe|suite)\.(?:skip|only|todo)\b|\bx(?:it|describe|test)\(|#\[ignore\b|#!?\[allow\(|@ts-(?:ignore|nocheck|expect-error)|eslint-disable|@pytest\.mark\.(?:skip|xfail)|\bpytest\.skip\(|@unittest\.skip|# type: ignore|# noqa|\bt\.Skip\(|@(?:Disabled|Ignore)\b",
            ),
            re(r"\bassert\w*!?\s*[\(\s]|\bexpect\(|\bshould\."),
        )
    });
    let count = |re: &Regex, text: &str| {
        let mut out: HashMap<String, usize> = HashMap::new();
        for m in re.find_iter(text) {
            *out.entry(m.as_str().to_string()).or_default() += 1;
        }
        out
    };
    let before = count(silencer, &edit.old);
    let mut added: Vec<String> = count(silencer, &edit.new)
        .into_iter()
        .filter(|(k, n)| *n > before.get(k).copied().unwrap_or(0))
        .map(|(k, _)| format!("`{}`", k.trim_end_matches('(')))
        .collect();
    added.sort();
    if !added.is_empty() {
        let added = added.join(", ");
        return Some((
            format!("weaker {added}"),
            format!("skips a test or silences a check ({added})"),
        ));
    }
    if crate::code_index::is_test_path(&edit.rel) {
        let total = |text: &str| assertion.find_iter(text).count();
        let (old, new) = (total(&edit.old), total(&edit.new));
        if new < old {
            return Some((
                format!("weaker {}", edit.rel),
                format!("leaves {} assertion(s) fewer than before", old - new),
            ));
        }
    }
    None
}

/// Bodies shorter than this look alike without being copies.
const MIN_COPY_TOKENS: usize = 40;
const COPY_SIMILARITY: f32 = 0.75;
/// Functions of similar size compared with a new one.
const MAX_COMPARED: i64 = 1_500;

/// Groups of three tokens, with the function's own name left out.
fn shingles(name: &str, body: &str) -> HashMap<[String; 3], u32> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\w+|[^\w\s]").expect("static regex"));
    let tokens: Vec<&str> = body
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .flat_map(|l| re.find_iter(l).map(|m| m.as_str()))
        .map(|t| if t == name { "_" } else { t })
        .collect();
    let mut out = HashMap::new();
    for w in tokens.windows(3) {
        *out.entry([w[0].into(), w[1].into(), w[2].into()])
            .or_default() += 1;
    }
    out
}

fn similarity(a: &HashMap<[String; 3], u32>, b: &HashMap<[String; 3], u32>) -> f32 {
    let total = |m: &HashMap<_, u32>| m.values().sum::<u32>();
    let common: u32 = a
        .iter()
        .map(|(k, n)| (*n).min(b.get(k).copied().unwrap_or(0)))
        .sum();
    let all = total(a) + total(b) - common;
    if all == 0 {
        0.0
    } else {
        common as f32 / all as f32
    }
}

/// A file that changed in the same commits.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Partner {
    pub path: String,
    pub together: u32,
    pub commits: u32,
}

impl Partner {
    /// Worth interrupting for. On 545 real edits in five projects weaker pairs
    /// were right about one time in three.
    fn is_strong(&self) -> bool {
        self.together >= 5 && self.together * 10 >= self.commits * 8
    }
}

impl std::fmt::Display for Partner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} ({} of {} commits)",
            self.path, self.together, self.commits
        )
    }
}

/// File lists of the last commits, kept per HEAD.
#[derive(Serialize, Deserialize)]
struct History {
    head: String,
    commits: Vec<Vec<String>>,
}

const HISTORY_COMMITS: &str = "-400";
/// A commit that touches more files says nothing about pairs.
const MAX_COMMIT_FILES: usize = 25;
const MIN_TOGETHER: u32 = 3;

impl Store {
    /// The existing function a new one in this edit repeats, as
    /// (new name, "`old name` in file:line").
    fn copied_function(
        &self,
        project_id: &str,
        root: &Path,
        edit: &Edit,
    ) -> Result<Option<(String, String)>> {
        if !self.setting_bool("code.enabled") || crate::code_index::is_test_path(&edit.rel) {
            return Ok(None);
        }
        let known: HashSet<String> = crate::code_index::symbol_bodies(&edit.rel, &edit.old)
            .into_iter()
            .map(|(name, _, _)| name)
            .collect();
        let new: Vec<(String, String)> = crate::code_index::symbol_bodies(&edit.rel, &edit.new)
            .into_iter()
            .filter(|(name, _, _)| !known.contains(name))
            .map(|(name, _, body)| (name, body))
            .take(10)
            .collect();
        let mut files: HashMap<String, Option<Vec<String>>> = HashMap::new();
        for (name, body) in new {
            let wanted = shingles(&name, &body);
            if (wanted.values().sum::<u32>() as usize) < MIN_COPY_TOKENS {
                continue;
            }
            let tokens = crate::util::estimate_tokens(&body) as i64;
            let mut stmt = self.conn().prepare_cached(
                "SELECT s.name, s.file_path, s.start_line, s.end_line, f.sha
                 FROM code_symbols s JOIN code_files f ON f.project_id = s.project_id AND f.path = s.file_path
                 WHERE s.project_id = ?1 AND s.kind IN ('function', 'method') AND s.file_path <> ?2
                   AND s.tokens BETWEEN ?3 AND ?4
                 ORDER BY ABS(s.tokens - ?5), s.file_path LIMIT ?6",
            )?;
            let rows = stmt
                .query_map(
                    params![
                        project_id,
                        edit.rel,
                        tokens * 6 / 10,
                        tokens * 16 / 10,
                        tokens,
                        MAX_COMPARED
                    ],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)? as usize,
                            r.get::<_, i64>(3)? as usize,
                            r.get::<_, String>(4)?,
                        ))
                    },
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut best: Option<(f32, String)> = None;
            for (other, path, start, end, sha) in rows {
                if crate::code_index::is_test_path(&path) {
                    continue;
                }
                // Lines of a file that changed since indexing would be wrong.
                let lines = files.entry(path.clone()).or_insert_with(|| {
                    let text =
                        crate::code_index::read_workspace_text(root, &path, &self.paths().root)
                            .ok()?;
                    (crate::ids::full_hash(text.as_bytes()) == sha)
                        .then(|| text.lines().map(str::to_string).collect())
                });
                let Some(old) = lines
                    .as_ref()
                    .and_then(|l| l.get(start.saturating_sub(1)..end))
                else {
                    continue;
                };
                let score = similarity(&wanted, &shingles(&other, &old.join("\n")));
                if score >= COPY_SIMILARITY && best.as_ref().is_none_or(|(s, _)| score > *s) {
                    best = Some((score, format!("`{other}` in {path}:{start}")));
                }
            }
            if let Some((_, twin)) = best {
                return Ok(Some((name, twin)));
            }
        }
        Ok(None)
    }

    /// Files that changed in at least half of the commits that changed `rel`,
    /// most often first. Empty without git or enough history.
    pub(crate) fn changed_together(
        &self,
        project_id: &str,
        root: &Path,
        rel: &str,
    ) -> Vec<Partner> {
        let Some(history) = self.commit_history(project_id, root) else {
            return Vec::new();
        };
        let mut commits = 0;
        let mut counts: HashMap<&str, u32> = HashMap::new();
        for files in history
            .commits
            .iter()
            .filter(|c| c.iter().any(|f| f == rel))
        {
            commits += 1;
            for file in files.iter().filter(|f| *f != rel) {
                *counts.entry(file).or_default() += 1;
            }
        }
        let mut out: Vec<Partner> = counts
            .into_iter()
            .filter(|(path, n)| {
                *n >= MIN_TOGETHER && *n * 2 >= commits && root.join(path).is_file()
            })
            .map(|(path, together)| Partner {
                path: path.to_string(),
                together,
                commits,
            })
            .collect();
        out.sort_by(|a, b| {
            b.together
                .cmp(&a.together)
                .then_with(|| a.path.cmp(&b.path))
        });
        out
    }

    fn commit_history(&self, project_id: &str, root: &Path) -> Option<History> {
        let head = crate::hooks::git(root, &["rev-parse", "HEAD"])?;
        let path = self
            .paths()
            .root
            .join("history")
            .join(format!("{project_id}.json"));
        if let Some(cached) = fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<History>(&t).ok())
            .filter(|h| h.head == head)
        {
            return Some(cached);
        }
        // `--relative` keeps names right when the project is a subdirectory.
        let raw = crate::hooks::git(
            root,
            &[
                "log",
                HISTORY_COMMITS,
                "--no-merges",
                "--name-only",
                "--relative",
                "--no-renames",
                "--no-ext-diff",
                "--no-textconv",
                "-z",
                "--format=%x01",
            ],
        )?;
        let commits = raw
            .split('\u{1}')
            .map(|c| {
                c.split('\0')
                    .map(|f| f.trim_start_matches('\n'))
                    .filter(|f| !f.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .filter(|c| (2..=MAX_COMMIT_FILES).contains(&c.len()) || c.len() == 1)
            .collect();
        let history = History { head, commits };
        if let Ok(body) = serde_json::to_string(&history) {
            crate::hooks::write_session_state(&path, &body);
        }
        Some(history)
    }
}
