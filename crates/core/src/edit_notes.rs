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
use crate::util::{path_to_slash, truncate_words};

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
    if store.setting_bool("hooks.related_tests")
        && !crate::code_index::is_test_path(&edit.rel)
        && let Some(note) = related_tests_note(store, project, &edit, input)?
    {
        return Ok(Some(note));
    }
    Ok(None)
}

/// Functions whose body changed between the old and new text of this edit.
fn changed_function_names(edit: &Edit) -> Vec<String> {
    let old = crate::code_index::function_bodies(&edit.rel, &edit.old);
    let new = crate::code_index::function_bodies(&edit.rel, &edit.new);
    let old_bodies: HashMap<(String, Option<String>), String> = old
        .into_iter()
        .map(|(name, parent, body)| ((name, parent), body))
        .collect();
    let mut out: Vec<String> = Vec::new();
    for (name, parent, body) in new {
        if old_bodies
            .get(&(name.clone(), parent))
            .is_some_and(|old| old != &body)
            && !out.contains(&name)
        {
            out.push(name);
        }
    }
    out
}

fn related_tests_note(
    store: &Store,
    project: &Project,
    edit: &Edit,
    input: &Value,
) -> Result<Option<String>> {
    let key = format!("tests {}", edit.rel);
    if !hints::open(store, input, &key) {
        return Ok(None);
    }
    let changed = changed_function_names(edit);
    if changed.is_empty() {
        return Ok(None);
    }
    let candidates = store.likely_tests_for_names(&project.id, &edit.rel, &changed)?;
    if candidates.is_empty() {
        return Ok(None);
    }
    if !hints::take(store, input, &key) {
        return Ok(None);
    }
    let mut names: Vec<String> = candidates
        .iter()
        .take(3)
        .map(|t| {
            let path = crate::redact::sanitize_line(&t.file_path).0;
            let name = crate::redact::sanitize_line(&t.name).0;
            format!("{path}::{name}")
        })
        .collect();
    names.dedup();
    let changed: Vec<String> = changed.iter().take(3).map(|n| clean(n)).collect();
    let line = format!(
        "Cortex: `{}` changed; likely tests: {}.",
        changed.join("`, `"),
        names.join(", ")
    );
    Ok(Some(crate::util::truncate_words(&line, 290)))
}

/// One decision or dead end recorded for the file just read or edited, once
/// per session and file. Off by default (`hooks.file_notes`).
pub(crate) fn post_tool_file_note(store: &Store, input: &Value) -> Result<Option<String>> {
    let Some(tool) = input.get("tool_name").and_then(Value::as_str) else {
        return Ok(None);
    };
    if !matches!(tool, "Read" | "Edit" | "MultiEdit" | "Write") {
        return Ok(None);
    }
    if !store.setting_bool("hooks.file_notes") {
        return Ok(None);
    }
    let Some(file_path) = input
        .pointer("/tool_input/file_path")
        .and_then(Value::as_str)
    else {
        return Ok(None);
    };
    let Some(cwd) = crate::hooks::hook_cwd(input) else {
        return Ok(None);
    };
    let path = Path::new(file_path);
    let full = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };
    let full = crate::config::canonicalize_path(&full).unwrap_or(full);
    let Some(dir) = full.parent() else {
        return Ok(None);
    };
    let Some(project) = crate::hooks::project_for_dir(store, dir)? else {
        return Ok(None);
    };
    let Ok(root) = crate::checkpoint::project_root(&project) else {
        return Ok(None);
    };
    let Ok(rel) = full.strip_prefix(&root) else {
        return Ok(None);
    };
    let rel = path_to_slash(rel);
    if rel.is_empty() {
        return Ok(None);
    }
    let Some((kind, title)) = file_memory(store, &project, &rel)? else {
        return Ok(None);
    };
    if !hints::take(store, input, &format!("file {}:{rel}", project.id)) {
        return Ok(None);
    }
    let label = if kind == "dead_end" {
        "dead end"
    } else {
        "decision"
    };
    let (rel, _) = crate::redact::sanitize_line(&rel);
    let (title, _) = crate::redact::sanitize_line(&title);
    Ok(Some(format!(
        "Cortex: {label} for `{}`: {}",
        truncate_words(&rel, 80),
        truncate_words(&title, 130)
    )))
}

fn file_memory(store: &Store, project: &Project, rel: &str) -> Result<Option<(String, String)>> {
    let rows = store.with_shared_memory(&project.id, |project_id| {
        let mut stmt = store.conn().prepare_cached(
            "SELECT n.kind, n.title, n.status, n.tags, n.file_fingerprint
             FROM nodes n
             WHERE n.project_id = ?1 AND n.file_path = ?2
               AND n.kind IN ('decision', 'dead_end')
               AND n.valid_to IS NULL
               AND n.status NOT IN ('superseded', 'refuted', 'rejected', 'missing', 'done', 'closed', 'completed')
               AND NOT EXISTS (SELECT 1 FROM review_items ri
                               WHERE ri.node_id = n.id AND ri.state <> 'approved')
             ORDER BY CASE n.kind WHEN 'dead_end' THEN 0 ELSE 1 END,
                      n.updated_at DESC, n.seq DESC
             LIMIT 50",
        )?;
        let rows = stmt.query_map(params![project_id, rel], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    })?;
    let root = project.root_path.as_deref();
    for (kind, title, status, tags_json, fingerprint) in rows {
        if crate::model::status_is_invalid(&status)
            || matches!(status.as_str(), "done" | "closed" | "completed")
        {
            continue;
        }
        let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
        if crate::model::tags_mark_secret(&tags) {
            continue;
        }
        if let Some(stored) = fingerprint.as_deref()
            && store.linked_file_changed(root, rel, stored)
        {
            continue;
        }
        return Ok(Some((kind, title)));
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
/// Most files read for them: the person waits for this hook.
const MAX_COPY_FILES: usize = 200;

/// `new` without the lines at its start and end that `old` has as well.
fn changed_part(old: &str, new: &str) -> String {
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let same = |a: &mut dyn Iterator<Item = (&&str, &&str)>| a.take_while(|(x, y)| x == y).count();
    let head = same(&mut old.iter().zip(&new));
    let room = old.len().min(new.len()) - head;
    let tail = same(&mut old.iter().rev().zip(new.iter().rev())).min(room);
    new[head..new.len() - tail].join("\n")
}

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
        // Parsing both versions is the slow part of this hook, and a small
        // change cannot hold a whole new function.
        if crate::util::estimate_tokens(&changed_part(&edit.old, &edit.new)) < MIN_COPY_TOKENS {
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
                if crate::code_index::is_test_path(&path)
                    || files.len() >= MAX_COPY_FILES && !files.contains_key(&path)
                {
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

#[cfg(test)]
mod tests {
    use super::changed_part;

    #[test]
    fn changed_part_is_the_middle() {
        assert_eq!(changed_part("a\nb\nc", "a\nX\nY\nc"), "X\nY");
        assert_eq!(changed_part("a\na\na", "a\na\na\na"), "a");
        assert_eq!(changed_part("a\nb", "a\nb"), "");
        assert_eq!(changed_part("a\nb\nc", "a"), "");
        assert_eq!(changed_part("", "a\nb"), "a\nb");
    }
}
