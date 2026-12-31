//! What a new session should know about the project itself: the commands that
//! worked, which definitions changed since the last session, and a small map
//! when the project is new or was not opened for a long time.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::params;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::checks::{CheckKind, classify};
use crate::error::Result;
use crate::redact::{sanitize_line, sanitize_untrusted};
use crate::shell::{Call, program_name};
use crate::store::Store;
use crate::util::{now_ms, path_to_slash};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// After this long without a session the map is shown again.
const LONG_AWAY_MS: i64 = 30 * DAY_MS;
const MAX_COMPARED_FILES: usize = 40;
const MAX_COMMAND_CHARS: usize = 160;

const LOCK_FILES: &[&str] = &[
    "Cargo.lock",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "uv.lock",
    "poetry.lock",
    "requirements.txt",
    "go.sum",
    "Gemfile.lock",
    "composer.lock",
];

#[derive(Default, Serialize, Deserialize)]
struct Visit {
    head: String,
    at: i64,
    /// The map was shown at least once.
    mapped: bool,
}

#[derive(Serialize, Deserialize)]
struct Recipe {
    kind: CheckKind,
    command: String,
    /// Directory it ran in, below the project.
    dir: String,
    lock: String,
}

pub(crate) fn read_json<T: DeserializeOwned + Default>(path: &Path) -> T {
    fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub(crate) fn write_json<T: Serialize>(path: &Path, value: &T) {
    if let Ok(body) = serde_json::to_string(value) {
        crate::hooks::write_session_state(path, &body);
    }
}

/// Changes whenever a lock file next to the command or in the root does.
fn lock_state(root: &Path, dir: &str) -> String {
    let read = |base: &Path| -> Vec<u8> {
        LOCK_FILES
            .iter()
            .filter_map(|name| crate::imports::read(&base.join(name)))
            .flat_map(String::into_bytes)
            .collect()
    };
    let mut text = read(root);
    if dir.is_empty() {
        // Read once, hashed twice: known recipes keep their hash.
        text.extend_from_within(..);
    } else {
        text.extend(read(&root.join(dir)));
    }
    crate::ids::full_hash(&text)
}

/// The part of a command line that repeats the check: directory changes and
/// the check itself, without pipes and redirects.
fn repeatable(calls: &[Call]) -> Option<(CheckKind, String)> {
    let quote = |w: &String| {
        let plain = |c: char| c.is_alphanumeric() || "-_./=:@+,%".contains(c);
        if !w.is_empty() && w.chars().all(plain) {
            w.clone()
        } else {
            format!("'{}'", w.replace('\'', "'\\''"))
        }
    };
    let line = |c: &Call| c.words.iter().map(quote).collect::<Vec<_>>().join(" ");
    let mut parts = Vec::new();
    for call in calls {
        if let Some(check) = classify(call) {
            parts.push(line(call));
            return Some((check.kind, parts.join(" && ")));
        }
        if call.words.first().is_some_and(|w| program_name(w) == "cd") {
            parts.push(line(call));
        }
    }
    None
}

impl Store {
    pub(crate) fn project_note(&self, folder: &str, project_id: &str) -> PathBuf {
        self.paths()
            .root
            .join(folder)
            .join(format!("{project_id}.json"))
    }

    /// Remember a check that passed.
    pub(crate) fn learn_command(&self, project_id: &str, root: &Path, cwd: &Path, calls: &[Call]) {
        let Some((kind, command)) = repeatable(calls) else {
            return;
        };
        let cwd = crate::config::canonicalize_path(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        let Ok(dir) = cwd.strip_prefix(root).map(path_to_slash) else {
            return;
        };
        if command.chars().count() > MAX_COMMAND_CHARS
            || crate::redact::redact_secrets(&command).0 != command
        {
            return;
        }
        let path = self.project_note("recipes", project_id);
        let mut known: Vec<Recipe> = read_json(&path);
        let lock = lock_state(root, &dir);
        if let Some(old) = known.iter().find(|r| r.kind == kind && r.dir == dir) {
            // The shorter command is the more general one.
            if old.lock == lock && old.command.len() <= command.len() {
                return;
            }
        }
        known.retain(|r| r.kind != kind || r.dir != dir);
        known.push(Recipe {
            kind,
            command,
            dir,
            lock,
        });
        let extra = known.len().saturating_sub(12);
        known.drain(..extra);
        write_json(&path, &known);
    }

    fn command_lines(&self, project_id: &str, root: &Path) -> String {
        let known: Vec<Recipe> = read_json(&self.project_note("recipes", project_id));
        let mut out = String::new();
        let mut locks: HashMap<&str, String> = HashMap::new();
        for recipe in known.iter().rev().take(5) {
            let kind = match recipe.kind {
                CheckKind::Install => "install",
                CheckKind::Build => "build",
                CheckKind::Lint => "lint",
                CheckKind::Test => "test",
                CheckKind::Run => "run",
            };
            let dir = match recipe.dir.as_str() {
                "" => String::new(),
                dir => format!(" in {}", sanitize_line(dir).0),
            };
            let lock = locks
                .entry(&recipe.dir)
                .or_insert_with(|| lock_state(root, &recipe.dir));
            let stale = if *lock == recipe.lock {
                ""
            } else {
                " (a lock file changed since; dependencies may need installing)"
            };
            let command = sanitize_line(&recipe.command).0;
            out.push_str(&format!("  - {kind} `{command}`{dir}{stale}\n"));
        }
        if out.is_empty() {
            return out;
        }
        format!("- commands that worked here before:\n{out}")
    }

    /// Lines about the project for a session that starts. `new_session` is
    /// false when an old one continues: nothing is counted as seen then.
    pub(crate) fn project_lines(
        &self,
        project_id: &str,
        root: &Path,
        new_session: bool,
    ) -> Result<String> {
        let mut out = self.command_lines(project_id, root);
        if !new_session {
            return Ok(out);
        }
        let path = self.project_note("visits", project_id);
        let mut visit: Visit = read_json(&path);
        let away = (now_ms() - visit.at).max(0);
        let head = crate::hooks::git(root, &["rev-parse", "HEAD"]).unwrap_or_default();
        if !visit.head.is_empty()
            && !head.is_empty()
            && visit.head != head
            && let Some(changes) = changes_between(root, &visit.head, &head)
        {
            let age = match away / DAY_MS {
                0 => String::new(),
                1 => " (1 day ago)".to_string(),
                days => format!(" ({days} days ago)"),
            };
            out.push_str(&format!("- Since your last session{age}: {changes}"));
        }
        if !visit.mapped || away > LONG_AWAY_MS {
            let map = self.project_map(project_id)?;
            visit.mapped = !map.is_empty();
            out.push_str(&map);
        }
        visit.head = head;
        visit.at = now_ms();
        write_json(&path, &visit);
        Ok(out)
    }

    /// The commit the project was at when the current session began.
    pub(crate) fn session_commit(&self, project_id: &str) -> Option<String> {
        let visit: Visit = read_json(&self.project_note("visits", project_id));
        let commit = visit.head;
        (!commit.is_empty() && commit.chars().all(|c| c.is_ascii_hexdigit())).then_some(commit)
    }

    /// Languages, main folders, starting points and most used functions.
    /// Folders stand for subsystems; no clustering is needed for that.
    fn project_map(&self, project_id: &str) -> Result<String> {
        let mut files = self.conn().prepare(
            "SELECT path, lang, symbols_count FROM code_files WHERE project_id = ?1 ORDER BY path",
        )?;
        let files = files
            .query_map([project_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if files.is_empty() {
            return Ok(String::new());
        }
        let mut languages: BTreeMap<&str, usize> = BTreeMap::new();
        let mut folders: BTreeMap<String, (usize, i64)> = BTreeMap::new();
        let mut starts = Vec::new();
        for (path, lang, symbols) in &files {
            *languages.entry(lang).or_default() += 1;
            let dirs: Vec<&str> = path.split('/').collect();
            let folder = dirs[..dirs.len() - 1]
                .iter()
                .take(3)
                .copied()
                .collect::<Vec<_>>()
                .join("/");
            let folder = if folder.is_empty() {
                ".".to_string()
            } else {
                folder
            };
            let entry = folders.entry(folder).or_default();
            entry.0 += 1;
            entry.1 += symbols;
            let name = dirs[dirs.len() - 1];
            let stem = name.split('.').next().unwrap_or("");
            if matches!(
                stem,
                "main" | "app" | "App" | "server" | "cli" | "manage" | "__main__"
            ) && !crate::code_index::is_test_path(path)
            {
                starts.push((dirs.len(), path.as_str()));
            }
        }
        let clean = |t: &str| sanitize_untrusted(t).0;
        let mut languages: Vec<_> = languages.into_iter().collect();
        languages.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        let mut folders: Vec<_> = folders.into_iter().collect();
        folders.sort_by_key(|(_, (_, symbols))| std::cmp::Reverse(*symbols));
        starts.sort();
        let list = |items: Vec<String>| items.join(", ");
        let mut out = format!(
            "- Map of this project (from the code index): {} code files; {}\n  - main folders: {}\n",
            files.len(),
            list(
                languages
                    .iter()
                    .take(4)
                    .map(|(l, n)| format!("{l} {n}"))
                    .collect()
            ),
            list(
                folders
                    .iter()
                    .take(6)
                    .map(|(f, (n, s))| format!("{} ({n} files, {s} symbols)", clean(f)))
                    .collect()
            ),
        );
        if !starts.is_empty() {
            let starts = starts.iter().take(4).map(|(_, p)| clean(p)).collect();
            out.push_str(&format!("  - starting points: {}\n", list(starts)));
        }
        // Only names with one definition: calls are matched by name.
        let mut stmt = self.conn().prepare(
            // Counted before the join, which would otherwise multiply all calls
            // with all definitions.
            "WITH used AS (
                 SELECT to_name AS name, COUNT(*) AS n FROM code_edges
                 WHERE project_id = ?1 AND relation = 'calls' AND length(to_name) > 3
                 GROUP BY to_name),
             defined AS (
                 SELECT name, MIN(file_path) AS file_path FROM code_symbols
                 WHERE project_id = ?1 GROUP BY name HAVING COUNT(*) = 1)
             SELECT used.name, defined.file_path FROM used JOIN defined USING (name)
             ORDER BY used.n DESC, used.name LIMIT 300",
        )?;
        // `push` or `path` are mostly calls into libraries.
        let own = |name: &str| !crate::api::COMMON_CALL_NAMES.contains(&name);
        let used: Vec<String> = stmt
            .query_map(params![project_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .filter(|(name, _)| own(name))
            .take(5)
            .map(|(name, file)| format!("{name} ({file})"))
            .collect();
        if !used.is_empty() {
            let used = used.iter().map(|u| clean(u)).collect();
            out.push_str(&format!("  - most called: {}\n", list(used)));
        }
        Ok(out)
    }
}

/// Definitions added, changed and removed between two commits. `None` when
/// the old commit is gone or no code changed.
pub(crate) fn changes_between(root: &Path, old: &str, new: &str) -> Option<String> {
    let range = format!("{old}..{new}");
    let commits = crate::hooks::git(root, &["rev-list", "--count", &range])?;
    let raw = crate::hooks::git(
        root,
        &[
            "diff",
            "--name-only",
            "--relative",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "-z",
            old,
            new,
        ],
    )?;
    let files: Vec<&str> = raw.split('\0').filter(|f| !f.is_empty()).collect();
    let compared = &files[..files.len().min(MAX_COMPARED_FILES)];
    let objects: Vec<String> = [old, new]
        .iter()
        .flat_map(|commit| compared.iter().map(move |f| format!("{commit}:./{f}")))
        .collect();
    let mut before = crate::hooks::git_texts(root, &objects);
    let after = before.split_off(compared.len());
    let (added, changed, removed) = changed_definitions(
        compared
            .iter()
            .zip(before.into_iter().zip(after))
            .map(|(f, (old, new))| (f.to_string(), old, new)),
    );
    let plural = if commits == "1" { "" } else { "s" };
    let mut out = format!("{commits} commit{plural}, {} file(s)\n", files.len());
    for (label, names) in [("new", added), ("changed", changed), ("removed", removed)] {
        if names.is_empty() {
            continue;
        }
        let more = match names.len().saturating_sub(8) {
            0 => String::new(),
            n => format!(", +{n} more"),
        };
        let names: Vec<String> = names
            .iter()
            .take(8)
            .map(|n| sanitize_untrusted(n).0)
            .collect();
        out.push_str(&format!("  - {label}: {}{more}\n", names.join(", ")));
    }
    Some(out)
}

/// (added, changed, removed) definitions, each as `name (file)`, from files as
/// (path, old text, new text).
pub(crate) fn changed_definitions(
    files: impl Iterator<Item = (String, String, String)>,
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let (mut added, mut changed, mut removed) = (Vec::new(), Vec::new(), Vec::new());
    for (path, old, new) in files {
        if crate::code_index::is_test_path(&path) {
            continue;
        }
        let read = |text: &str| -> Vec<((String, Option<String>), String)> {
            crate::code_index::symbol_bodies(&path, text)
                .into_iter()
                .map(|(name, parent, body)| ((name, parent), body))
                .collect()
        };
        let (old, new) = (read(&old), read(&new));
        let old_by: HashMap<_, _> = old.iter().cloned().collect();
        let new_by: HashMap<_, _> = new.iter().cloned().collect();
        for (key, body) in &new {
            match old_by.get(key) {
                None => added.push(format!("{} ({path})", key.0)),
                Some(before) if before != body => changed.push(format!("{} ({path})", key.0)),
                Some(_) => {}
            }
        }
        for (key, _) in &old {
            if !new_by.contains_key(key) {
                removed.push(format!("{} ({path})", key.0));
            }
        }
    }
    for list in [&mut added, &mut changed, &mut removed] {
        list.dedup();
    }
    (added, changed, removed)
}
