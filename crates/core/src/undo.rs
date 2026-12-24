//! Undo for destructive shell commands. Hosts can rewind their own edits but
//! not what a shell command did. Before a command that can lose files, the
//! hook saves what it may touch; after it, only the difference is kept, so an
//! undo reverts that one command and nothing that came later.
//!
//! This is a safety net, not a sandbox: a command is recognised by its text,
//! and a program or script that deletes files on its own is not.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use ignore::overrides::OverrideBuilder;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::checkpoint::{
    FileEntry, RestoreState, capture_file, ensure_not_data_root, ensure_safe_workspace_root,
    is_vcs_internal, list_workspace_files_excluding, path_has_symlink, project_root, restore_file,
    validate_rel_path,
};
use crate::error::{CortexError, Result};
use crate::ids::full_hash;
use crate::shell::{Call, program_name};
use crate::store::Store;
use crate::util::{now_ms, path_to_slash, truncate_chars};

const MAX_RECORDS: usize = 20;
/// Limits for files a command names that the ordinary walk leaves out, such
/// as build output. Beyond them the target is reported as not saved.
const MAX_EXTRA_FILES: usize = 2_000;
const MAX_EXTRA_BYTES: u64 = 64 * 1024 * 1024;

/// What one command changed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoRecord {
    pub id: String,
    pub command: String,
    pub created_at: i64,
    /// Files that existed before the command: all candidates until the command
    /// has finished, then only those it changed or deleted.
    before: Vec<FileEntry>,
    /// Content hash of the changed files after the command; `None` = deleted.
    after: HashMap<String, Option<String>>,
    /// Files the command created, with their hash.
    created: HashMap<String, String>,
    /// Every file that was there before the command, until it finishes. Only a
    /// file missing here can have been created by it.
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    existing: HashSet<String>,
    finished: bool,
    /// Targets that could not be backed up, with the reason.
    pub not_saved: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoOutcome {
    pub id: String,
    pub command: String,
    pub applied: bool,
    pub restored: Vec<String>,
    pub removed: Vec<String>,
    /// Files left alone, with the reason.
    pub conflicts: Vec<String>,
    pub not_saved: Vec<String>,
    pub recovery_checkpoint_id: Option<String>,
}

/// Files a command line may destroy.
#[derive(Debug, Default, PartialEq, Eq)]
struct Danger {
    /// The targets are not spelled out: save every workspace file.
    whole: bool,
    /// Also files git ignores (`git clean -x`).
    ignored: bool,
    /// Named files, directories and globs with the directory they are relative to.
    targets: Vec<(PathBuf, String)>,
}

fn flag(words: &[String], short: char, long: &str) -> bool {
    words.iter().any(|w| {
        w == long || (w.starts_with('-') && !w.starts_with("--") && w[1..].contains(short))
    })
}

fn danger(calls: &[Call], cwd: &Path) -> Danger {
    let mut out = Danger::default();
    let mut dir = cwd.to_path_buf();
    for call in calls {
        let program = call.words.first().map(|w| program_name(w));
        let args = call.words.get(1..).unwrap_or_default();
        let files: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
        let mut named: Vec<&String> = call.writes.iter().collect();
        match program.as_deref().unwrap_or("") {
            "cd" | "pushd" => {
                if let Some(to) = files.first() {
                    if to.contains(['$', '`']) {
                        // Later relative paths are unknown.
                        out.whole |= calls.iter().any(destroys);
                    }
                    dir = dir.join(to);
                }
            }
            "rm" | "unlink" | "shred" | "truncate" | "rmdir" | "mv" | "tee" | "del" | "rd"
            | "Remove-Item" => named.extend(files),
            "cp" | "install" => named.extend(files.last()),
            "sed" | "perl" if flag(args, 'i', "--in-place") => named.extend(files),
            "git" => {
                let mut rest = args;
                // `git -C dir reset --hard`
                while let Some(first) = rest.first().filter(|w| w.starts_with('-')) {
                    let takes_value = matches!(first.as_str(), "-C" | "-c");
                    rest = rest.get(1 + usize::from(takes_value)..).unwrap_or_default();
                }
                let sub = rest.first().map(String::as_str).unwrap_or("");
                match sub {
                    "reset" => out.whole |= rest.iter().any(|w| w == "--hard" || w == "--merge"),
                    "restore" | "rm" => out.whole = true,
                    "checkout" | "switch" => {
                        let plain = rest.get(1..).unwrap_or_default();
                        out.whole |= flag(plain, 'f', "--force")
                            || plain.iter().any(|w| {
                                w == "--"
                                    || w == "."
                                    || w == "--discard-changes"
                                    || dir.join(w).exists()
                            });
                    }
                    "clean" if !flag(rest, 'n', "--dry-run") => {
                        out.whole = true;
                        out.ignored |= rest.iter().any(|w| {
                            w.starts_with('-') && !w.starts_with("--") && w.contains(['x', 'X'])
                        });
                    }
                    "stash" => {
                        out.whole |= !matches!(
                            rest.get(1).map(String::as_str),
                            Some("list" | "show" | "drop" | "clear" | "apply" | "branch")
                        );
                    }
                    _ => {}
                }
            }
            "find" => {
                out.whole |= args.iter().any(|a| a == "-delete")
                    || args.windows(2).any(|w| {
                        matches!(w[0].as_str(), "-exec" | "-execdir" | "-ok") && destructive(&w[1])
                    });
            }
            "xargs" => out.whole |= args.iter().any(|a| destructive(a)),
            _ => {}
        }
        for target in named {
            if target.contains(['$', '`']) {
                out.whole = true;
            } else {
                out.targets.push((dir.clone(), target.clone()));
            }
        }
    }
    out
}

fn destructive(program: &str) -> bool {
    matches!(
        program_name(program).as_str(),
        "rm" | "unlink" | "shred" | "truncate" | "mv" | "sed" | "sh" | "bash"
    )
}

fn destroys(call: &Call) -> bool {
    !call.writes.is_empty() || call.words.first().is_some_and(|w| destructive(w))
}

/// `dir/target` as a workspace-relative path, without touching the disk.
/// `None` when it lies outside the workspace.
fn relative(root: &Path, dir: &Path, target: &str) -> Option<String> {
    let full = dir.join(target.trim_end_matches('/'));
    let mut clean = PathBuf::new();
    for part in full.components() {
        match part {
            Component::ParentDir => {
                clean.pop();
            }
            Component::CurDir => {}
            other => clean.push(other),
        }
    }
    clean.strip_prefix(root).ok().map(path_to_slash)
}

impl Store {
    fn undo_dir(&self, project_id: &str) -> PathBuf {
        self.paths().root.join("undo").join(project_id)
    }

    fn undo_path(&self, project_id: &str, id: &str) -> PathBuf {
        self.undo_dir(project_id).join(format!("{id}.json"))
    }

    fn write_undo(&self, project_id: &str, record: &UndoRecord) -> Result<()> {
        fs::create_dir_all(self.undo_dir(project_id))?;
        crate::config::atomic_replace(
            &self.undo_path(project_id, &record.id),
            serde_json::to_string(record)?.as_bytes(),
            Some(0o600),
        )
    }

    /// Commands that can be undone, newest first.
    pub fn list_undos(&self, project_id: &str) -> Result<Vec<UndoRecord>> {
        self.require_project(project_id)?;
        let mut out: Vec<UndoRecord> = fs::read_dir(self.undo_dir(project_id))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| serde_json::from_str(&fs::read_to_string(e.path()).ok()?).ok())
            .collect();
        out.sort_by(|a, b| (b.created_at, &b.id).cmp(&(a.created_at, &a.id)));
        Ok(out)
    }

    /// Save what `command` may destroy. Returns false when it looks harmless.
    pub(crate) fn save_before_command(
        &self,
        project_id: &str,
        cwd: &Path,
        command: &str,
        key: &str,
    ) -> Result<bool> {
        let project = self.require_project(project_id)?;
        let root = project_root(&project)?;
        ensure_not_data_root(&root, &self.paths().root)?;
        ensure_safe_workspace_root(&root)?;
        let cwd = crate::config::canonicalize_path(cwd)?;
        let danger = danger(&crate::shell::calls(command), &cwd);
        if !danger.whole && danger.targets.is_empty() {
            return Ok(false);
        }
        let mut not_saved = Vec::new();
        let mut paths = Vec::new();
        if danger.whole {
            let data = std::slice::from_ref(&self.paths().root);
            paths = list_workspace_files_excluding(&root, data);
        }
        let mut seen: HashSet<PathBuf> = paths.iter().cloned().collect();
        let mut extra = |target: &str, base: &Path, globs: Option<&str>| -> Result<()> {
            let files = match files_below(&root, base, globs, &self.paths().root)? {
                Some(files) => files,
                None => {
                    not_saved.push(format!(
                        "{target}: ignored files (more than {MAX_EXTRA_FILES} files or 64 MiB)"
                    ));
                    // Sources are always saved, whatever their number.
                    list_workspace_files_excluding(&root, std::slice::from_ref(&self.paths().root))
                        .into_iter()
                        .filter(|f| f.starts_with(base))
                        .collect()
                }
            };
            paths.extend(files.into_iter().filter(|f| seen.insert(f.clone())));
            Ok(())
        };
        if danger.ignored {
            for entry in fs::read_dir(&root)?.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                extra(&name, &entry.path(), None)?;
            }
        }
        let mut outside = Vec::new();
        for (dir, target) in &danger.targets {
            let glob_at = target.find(['*', '?', '[', '{']);
            let fixed = match glob_at {
                Some(at) => target[..at].rsplit_once('/').map_or("", |(d, _)| d),
                None => target.as_str(),
            };
            // "/tmp/*" has an empty fixed part but is absolute.
            let fixed = if fixed.is_empty() && target.starts_with('/') {
                "/"
            } else {
                fixed
            };
            match relative(&root, dir, fixed) {
                Some(rel) if is_vcs_internal(&rel) => {
                    outside.push(format!("{target}: version control data"));
                }
                Some(rel) => {
                    let pattern = glob_at
                        .and_then(|_| relative(&root, dir, target))
                        .map(|p| format!("/{p}"));
                    extra(target, &root.join(rel), pattern.as_deref())?;
                }
                None if dir.join(target).starts_with("/dev") => {}
                None => outside.push(format!("{target}: outside the project")),
            }
        }
        not_saved.extend(outside);
        let mut before = Vec::new();
        for path in paths {
            let Ok(rel) = path.strip_prefix(&root) else {
                continue;
            };
            let rel = path_to_slash(rel);
            match capture_file(&root, &self.paths().blobs_dir, &rel) {
                Ok(Some(entry)) => before.push(entry),
                Ok(None) => {}
                Err(e) => not_saved.push(truncate_chars(&format!("{rel}: {e}"), 200)),
            }
        }
        if before.is_empty() {
            return Ok(false);
        }
        not_saved.truncate(50);
        let record = UndoRecord {
            id: record_id(key),
            command: truncate_chars(&crate::redact::redact_secrets(command).0, 500),
            created_at: now_ms(),
            before,
            after: HashMap::new(),
            created: HashMap::new(),
            existing: self.file_names(&root),
            finished: false,
            not_saved,
        };
        self.write_undo(project_id, &record)?;
        for old in self.list_undos(project_id)?.iter().skip(MAX_RECORDS) {
            let _ = fs::remove_file(self.undo_path(project_id, &old.id));
        }
        Ok(true)
    }

    /// The command finished: keep only what it changed. Returns the number of
    /// files it changed or deleted; without any effect the record is dropped.
    pub(crate) fn settle_after_command(&self, project_id: &str, key: &str) -> Result<usize> {
        let path = self.undo_path(project_id, &record_id(key));
        let Ok(text) = fs::read_to_string(&path) else {
            return Ok(0);
        };
        let mut record: UndoRecord = serde_json::from_str(&text)?;
        if record.finished {
            return Ok(0);
        }
        let project = self.require_project(project_id)?;
        self.compare(&project_root(&project)?, &mut record)?;
        if record.before.is_empty() && record.created.is_empty() {
            let _ = fs::remove_file(&path);
            return Ok(0);
        }
        self.write_undo(project_id, &record)?;
        Ok(record.before.len())
    }

    fn file_names(&self, root: &Path) -> HashSet<String> {
        list_workspace_files_excluding(root, std::slice::from_ref(&self.paths().root))
            .iter()
            .filter_map(|p| Some(path_to_slash(p.strip_prefix(root).ok()?)))
            .collect()
    }

    fn compare(&self, root: &Path, record: &mut UndoRecord) -> Result<()> {
        let known: HashSet<String> = record.before.iter().map(|e| e.rel_path.clone()).collect();
        let mut after = HashMap::new();
        record.before.retain(|entry| {
            let now = current_hash(root, &entry.rel_path);
            let changed = now.as_deref() != Some(entry.blob_hash.as_str());
            if changed {
                after.insert(entry.rel_path.clone(), now);
            }
            changed
        });
        record.after = after;
        // A file that appeared while the command ran. Its change time, not its
        // modification time, decides: `mv` keeps the latter.
        let existing = std::mem::take(&mut record.existing);
        for rel in self.file_names(root) {
            if known.contains(&rel)
                || existing.contains(&rel)
                || !changed_since(&root.join(&rel), record.created_at)
            {
                continue;
            }
            if let Some(hash) = current_hash(root, &rel) {
                record.created.insert(rel, hash);
            }
        }
        record.finished = true;
        Ok(())
    }

    /// Undo one command (the newest without `id`): restore the files it changed
    /// or deleted and remove those it created. Files that changed again since
    /// are left alone and reported. Nothing is written unless `apply`.
    pub fn undo_command(
        &self,
        project_id: &str,
        id: Option<&str>,
        apply: bool,
    ) -> Result<UndoOutcome> {
        let project = self.require_project(project_id)?;
        let root = project_root(&project)?;
        let mut record = self
            .list_undos(project_id)?
            .into_iter()
            .find(|r| id.is_none_or(|id| r.id == id))
            .ok_or_else(|| {
                CortexError::NotFound("no recorded command to undo in this project".into())
            })?;
        if !record.finished {
            // The host never reported the end; the present is the best guess.
            self.compare(&root, &mut record)?;
        }
        record.before.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        let mut out = UndoOutcome {
            id: record.id.clone(),
            command: record.command.clone(),
            applied: apply,
            restored: Vec::new(),
            removed: Vec::new(),
            conflicts: Vec::new(),
            not_saved: record.not_saved.clone(),
            recovery_checkpoint_id: None,
        };
        let mut restore = Vec::new();
        for entry in &record.before {
            let rel = &entry.rel_path;
            let now = current_hash(&root, rel);
            if is_vcs_internal(rel) || path_has_symlink(&root, &root.join(validate_rel_path(rel)?))
            {
                out.conflicts.push(format!("{rel}: a link is in the way"));
            } else if Some(&now) != record.after.get(rel) {
                if now.as_deref() != Some(entry.blob_hash.as_str()) {
                    out.conflicts
                        .push(format!("{rel}: changed again after the command"));
                }
            } else {
                restore.push(entry);
            }
        }
        let mut remove = Vec::new();
        for (rel, hash) in &record.created {
            match current_hash(&root, rel) {
                Some(now) if now == *hash => remove.push(rel.clone()),
                Some(_) => out
                    .conflicts
                    .push(format!("{rel}: created by the command, then changed")),
                None => {}
            }
        }
        remove.sort();
        if !apply {
            out.restored = restore.iter().map(|e| e.rel_path.clone()).collect();
            out.removed = remove;
            return Ok(out);
        }
        if restore.is_empty() && remove.is_empty() {
            return Ok(out);
        }
        // The undo itself must be reversible.
        let touched: Vec<String> = restore
            .iter()
            .map(|e| e.rel_path.clone())
            .chain(remove.iter().cloned())
            .collect();
        let recovery =
            self.create_checkpoint_for(project_id, Some("before undo"), "undo-recovery", &touched)?;
        out.recovery_checkpoint_id = Some(recovery.id);
        for entry in restore {
            let rel = &entry.rel_path;
            let expected = record.after.get(rel).cloned().flatten();
            match restore_file(
                &root,
                &root.join(validate_rel_path(rel)?),
                &entry.blob_hash,
                entry.size,
                entry.mode,
                expected.as_deref(),
                &self.paths().blobs_dir,
            ) {
                Ok(RestoreState::Skipped(why)) => out.conflicts.push(format!("{rel}: {why}")),
                Ok(_) => out.restored.push(rel.clone()),
                Err(e) => out.conflicts.push(format!("{rel}: {e}")),
            }
        }
        for rel in remove {
            let path = root.join(validate_rel_path(&rel)?);
            if current_hash(&root, &rel).as_ref() == record.created.get(&rel)
                && fs::remove_file(&path).is_ok()
            {
                out.removed.push(rel);
            } else {
                out.conflicts.push(format!("{rel}: could not be removed"));
            }
        }
        let _ = fs::remove_file(self.undo_path(project_id, &record.id));
        Ok(out)
    }
}

/// File name safe id for the host's tool call id.
fn record_id(key: &str) -> String {
    format!("u_{}", &full_hash(key.as_bytes())[..12])
}

/// Hash of a regular file inside the workspace; links are never followed.
fn current_hash(root: &Path, rel: &str) -> Option<String> {
    let path = root.join(validate_rel_path(rel).ok()?);
    if path_has_symlink(root, &path) || !path.is_file() {
        return None;
    }
    crate::ids::file_hash(&path).ok()
}

fn changed_since(path: &Path, since_ms: i64) -> bool {
    fs::symlink_metadata(path)
        .ok()
        .and_then(|m| crate::checkpoint::last_change_ms(&m))
        .is_some_and(|t| t >= since_ms)
}

/// Every regular file at or below `base`, ignored or not, without following
/// links. `None` when there are too many to back up.
fn files_below(
    root: &Path,
    base: &Path,
    glob: Option<&str>,
    data_root: &Path,
) -> Result<Option<Vec<PathBuf>>> {
    if path_has_symlink(root, base) || !base.exists() {
        return Ok(Some(Vec::new()));
    }
    let matcher = match glob {
        Some(pattern) => {
            let mut builder = OverrideBuilder::new(root);
            // An unreadable pattern saves the whole directory instead.
            builder.add(pattern).ok().and_then(|b| b.build().ok())
        }
        None => None,
    };
    let mut out = Vec::new();
    let mut bytes = 0u64;
    let walk = walkdir::WalkDir::new(base).into_iter().filter_entry(|e| {
        e.path() != data_root
            && !(e.depth() > 0 && matches!(e.file_name().to_str(), Some(".git" | ".hg" | ".svn")))
    });
    for entry in walk.flatten().filter(|e| e.file_type().is_file()) {
        if let Some(m) = &matcher
            && !entry
                .path()
                .ancestors()
                .take_while(|p| p.starts_with(root) && *p != root)
                .any(|p| m.matched(p, p.is_dir()).is_whitelist())
        {
            continue;
        }
        bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
        out.push(entry.into_path());
        if out.len() > MAX_EXTRA_FILES || bytes > MAX_EXTRA_BYTES {
            return Ok(None);
        }
    }
    Ok(Some(out))
}

/// The host's id for this tool call; without one, the command itself.
pub(crate) fn call_key(input: &Value, command: &str) -> String {
    let get = |k: &str| input.get(k).and_then(Value::as_str).unwrap_or("");
    match get("tool_use_id") {
        "" => format!("{}\0{command}", get("session_id")),
        id => id.to_string(),
    }
}
