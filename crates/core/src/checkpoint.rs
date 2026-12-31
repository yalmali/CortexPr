use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use ignore::WalkBuilder;
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::checks::{NO_EVIDENCE, NO_EVIDENCE_PREFIX, OBSERVED_PREFIX};
use crate::config::{atomic_replace, canonicalize_path};
use crate::error::{CortexError, Result};
use crate::ids::{full_hash, new_id};
use crate::redact::redact_secrets;
use crate::store::Store;
use crate::util::{now_ms, path_to_slash, truncate_chars};

/// Directories skipped by checkpoints and hygiene walks. They are either VCS
/// internals, dependency caches or build outputs; source rollback never needs them.
pub const EXCLUDED_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".turbo",
    ".parcel-cache",
    ".cache",
    ".venv",
    "venv",
    ".tox",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".gradle",
    ".terraform",
    "coverage",
];

pub const MAX_SNAPSHOT_FILES: usize = 50_000;
pub const MAX_SNAPSHOT_FILE_BYTES: u64 = 2 * 1024 * 1024; // 2 MiB per file
/// Upper bound for a file Cortex itself is about to change. Such files are
/// captured even when git-ignored or larger than the ordinary snapshot limit;
/// anything bigger cannot be backed up, so the change is refused instead.
pub const MAX_TOUCHED_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// `checkpoints.meta` key: touched paths that did not exist at capture time.
const ABSENT_PATHS_KEY: &str = "absentPaths";
/// `checkpoints.meta` key: touched files the regular snapshot leaves out.
const CAPTURED_PATHS_KEY: &str = "capturedPaths";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointInfo {
    pub id: String,
    pub project_id: String,
    pub label: String,
    pub kind: String,
    pub created_at: i64,
    pub file_count: i64,
    pub byte_count: i64,
    pub meta: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RollbackOutcome {
    pub checkpoint_id: String,
    pub status: RollbackStatus,
    pub recovery_checkpoint_id: String,
    pub restored_count: usize,
    pub unchanged_count: usize,
    pub removed_created_count: usize,
    pub removed_created_paths: Vec<String>,
    pub skipped_count: usize,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RollbackStatus {
    Complete,
    Incomplete,
    Failed,
}

impl RollbackStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Incomplete => "incomplete",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Verification {
    pub id: String,
    pub project_id: String,
    pub checkpoint_id: Option<String>,
    pub name: String,
    pub command: Option<String>,
    pub result: String,
    pub notes: Option<String>,
    pub auto_reverted: bool,
    pub rollback_summary: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyOutcome {
    pub verification: Verification,
    pub rollback: Option<RollbackOutcome>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct FileEntry {
    pub rel_path: String,
    pub blob_hash: String,
    pub size: i64,
    pub mode: Option<i64>,
}

const NEW_FILES_KEY: &str = "newFiles";
const NEW_BYTES_KEY: &str = "newBytes";

struct SnapshotScan {
    entries: Vec<FileEntry>,
    skipped_large: usize,
    skipped_paths: Vec<String>,
    truncated: bool,
    total_bytes: i64,
    /// Copies this snapshot had to write; the rest were there already.
    written: Written,
}

/// Copies written to disk, with their compressed size.
#[derive(Default, Clone, Copy)]
pub(crate) struct Written {
    files: usize,
    bytes: u64,
}

impl Written {
    fn add(&mut self, size: Option<u64>) {
        self.files += usize::from(size.is_some());
        self.bytes += size.unwrap_or(0);
    }
}

/// Refuse to operate when the workspace root is the Cortex data directory
/// itself: snapshots/cleanup would otherwise touch the live database and blobs.
pub fn ensure_not_data_root(root: &Path, data_root: &Path) -> Result<()> {
    let r = canonicalize_path(root).unwrap_or_else(|_| root.to_path_buf());
    let d = canonicalize_path(data_root).unwrap_or_else(|_| data_root.to_path_buf());
    let blobs = d.join("blobs");
    let checkpoints = d.join("checkpoints");
    if r == d || r.starts_with(&blobs) || r.starts_with(&checkpoints) {
        return Err(CortexError::security(
            "the workspace root must not be Cortex's data, blob, or checkpoint directory; open a project folder or set CORTEX_HOME elsewhere",
        ));
    }
    Ok(())
}

/// Refuse workspace roots that are far too broad to snapshot or roll back:
/// the filesystem/drive root, the user's home folder, or any folder that
/// contains the home folder. An MCP host launched from the wrong directory
/// (often `~` or `/`) would otherwise let a failed `verify` delete unrelated
/// personal files created after the checkpoint.
pub fn ensure_safe_workspace_root(root: &Path) -> Result<()> {
    let r = canonicalize_path(root).unwrap_or_else(|_| root.to_path_buf());
    if r.parent().is_none() {
        return Err(CortexError::security(
            "the workspace root is the filesystem root; open a project folder instead (checkpoints and rollback are disabled here)",
        ));
    }
    let home = crate::config::home_dir();
    if home.as_os_str() != "."
        && let Ok(h) = canonicalize_path(&home)
    {
        if r == h {
            return Err(CortexError::security(
                "the workspace root is your home folder; open a project folder instead (checkpoints and rollback are disabled here)",
            ));
        }
        if h.starts_with(&r) {
            return Err(CortexError::security(
                "the workspace root contains your home folder; open a project folder instead (checkpoints and rollback are disabled here)",
            ));
        }
    }
    Ok(())
}

/// Latest time (ms since epoch) at which this file's content or identity
/// changed. On Unix this includes ctime, which cannot be set back by tools
/// that preserve mtime (cp -p, tar, unzip), so a file whose change time is
/// older than a checkpoint provably existed when the checkpoint was taken.
pub(crate) fn last_change_ms(meta: &fs::Metadata) -> Option<i64> {
    fn ms(t: std::io::Result<std::time::SystemTime>) -> Option<i64> {
        let d = t.ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
        i64::try_from(d.as_millis()).ok()
    }
    let mut latest = ms(meta.modified());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let ctime = meta.ctime().saturating_mul(1000) + meta.ctime_nsec() / 1_000_000;
        latest = Some(latest.map_or(ctime, |m| m.max(ctime)));
    }
    #[cfg(not(unix))]
    {
        if let Some(created) = ms(meta.created()) {
            latest = Some(latest.map_or(created, |m| m.max(created)));
        }
    }
    latest
}

/// Clock tolerance when deciding whether a file appeared after a checkpoint
/// (coarse filesystem timestamps, e.g. FAT's 2 s resolution).
const NEW_FILE_TIME_TOLERANCE_MS: i64 = 2_000;

/// What a rollback would do, computed without touching the workspace.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RollbackPreview {
    pub checkpoint_id: String,
    pub would_restore: Vec<String>,
    pub would_remove: Vec<String>,
    pub retained: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointPruneReport {
    pub applied: bool,
    pub checkpoints: Vec<CheckpointInfo>,
    pub blob_count: usize,
    pub blob_bytes: u64,
}

enum NewFileVerdict {
    Remove,
    Retain(String),
    Ignore,
}

/// Decide whether a file found in the workspace but absent from the
/// checkpoint manifest really was created after the checkpoint and may be
/// deleted. Everything uncertain is retained.
fn classify_new_file(
    root: &Path,
    path: &Path,
    rel_slash: &str,
    protected: &HashSet<String>,
    checkpoint_created_at: i64,
) -> NewFileVerdict {
    if protected.contains(rel_slash) {
        return NewFileVerdict::Ignore;
    }
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(_) => return NewFileVerdict::Ignore,
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return NewFileVerdict::Ignore;
    }
    // Never delete files larger than the snapshot limit: they may have
    // existed before the snapshot and were skipped due to size.
    if meta.len() > MAX_SNAPSHOT_FILE_BYTES {
        return NewFileVerdict::Ignore;
    }
    if validate_rel_path(rel_slash).is_err() || path_has_symlink(root, path) {
        return NewFileVerdict::Ignore;
    }
    // A file whose last change predates the checkpoint existed already; it
    // was only missing from the manifest (e.g. git-ignored at the time).
    match last_change_ms(&meta) {
        Some(t) if t + NEW_FILE_TIME_TOLERANCE_MS >= checkpoint_created_at => {
            NewFileVerdict::Remove
        }
        Some(_) => NewFileVerdict::Retain(format!(
            "{rel_slash}: existed before the checkpoint but was not captured (e.g. previously git-ignored), retained"
        )),
        None => NewFileVerdict::Retain(format!("{rel_slash}: creation time unknown, retained")),
    }
}

impl Store {
    // ---------------------------------------------------------------------
    // Snapshots / checkpoints
    // ---------------------------------------------------------------------

    pub fn create_checkpoint(
        &self,
        project_id: &str,
        label: Option<&str>,
        kind: &str,
    ) -> Result<CheckpointInfo> {
        self.create_checkpoint_scoped(project_id, label, kind, TouchedPaths::None)
    }

    /// Checkpoint taken right before Cortex changes `touched` (workspace
    /// relative paths). Those files are always captured, whatever `.gitignore`
    /// or the snapshot size limit say, and paths that do not exist yet are
    /// recorded so a rollback can remove them again. Fails when a touched file
    /// cannot be captured.
    pub fn create_checkpoint_for(
        &self,
        project_id: &str,
        label: Option<&str>,
        kind: &str,
        touched: &[String],
    ) -> Result<CheckpointInfo> {
        self.create_checkpoint_scoped(project_id, label, kind, TouchedPaths::Required(touched))
    }

    fn create_checkpoint_scoped(
        &self,
        project_id: &str,
        label: Option<&str>,
        kind: &str,
        touched: TouchedPaths<'_>,
    ) -> Result<CheckpointInfo> {
        let project = self.require_project(project_id)?;
        let root = project_root(&project)?;
        ensure_not_data_root(&root, &self.paths.root)?;
        ensure_safe_workspace_root(&root)?;
        let label = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                let (clean, _) = crate::redact::sanitize_line(s);
                truncate_chars(&clean, 120)
            })
            .unwrap_or_else(|| "checkpoint".to_string());
        // Held until the rows that name the blobs are committed.
        let _blobs_in_use = share_blobs(&self.paths.blobs_dir)?;
        let mut scan = scan_workspace(&root, &self.paths.blobs_dir, &self.paths.root)?;
        let scanned = scan.entries.len();
        let absent = capture_touched(&root, &self.paths.blobs_dir, &mut scan, touched)?;
        let id = new_id("c")?;
        let now = now_ms();
        let mut meta = serde_json::json!({
            "skippedLarge": scan.skipped_large,
            "truncated": scan.truncated,
        });
        meta[NEW_FILES_KEY] = scan.written.files.into();
        meta[NEW_BYTES_KEY] = scan.written.bytes.into();
        if !absent.is_empty() {
            meta[ABSENT_PATHS_KEY] = serde_json::json!(absent);
        }
        if scan.entries.len() > scanned {
            meta[CAPTURED_PATHS_KEY] = scan.entries[scanned..]
                .iter()
                .map(|e| e.rel_path.as_str())
                .collect();
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO checkpoints(id, project_id, label, kind, created_at, file_count, byte_count, meta)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                id,
                project_id,
                label,
                kind,
                now,
                scan.entries.len() as i64,
                scan.total_bytes,
                meta.to_string()
            ],
        )?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO checkpoint_files(checkpoint_id, rel_path, blob_hash, size, mode) VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for e in &scan.entries {
                stmt.execute(params![id, e.rel_path, e.blob_hash, e.size, e.mode])?;
            }
            let mut skipped_stmt = tx.prepare(
                "INSERT OR IGNORE INTO checkpoint_skipped_files(checkpoint_id, rel_path) VALUES (?1, ?2)",
            )?;
            for p in &scan.skipped_paths {
                skipped_stmt.execute(params![id, p])?;
            }
        }
        tx.commit()?;
        self.touch_project(project_id)?;
        self.get_checkpoint(project_id, &id)
    }

    pub fn get_checkpoint(&self, project_id: &str, id: &str) -> Result<CheckpointInfo> {
        let cp = self
            .conn
            .query_row(
                "SELECT id, project_id, label, kind, created_at, file_count, byte_count, meta
                 FROM checkpoints WHERE id = ?1 AND project_id = ?2",
                params![id, project_id],
                row_to_checkpoint,
            )
            .optional()?
            .ok_or_else(|| CortexError::NotFound(format!("checkpoint {id}")))?;
        Ok(cp)
    }

    pub fn list_checkpoints(&self, project_id: &str, limit: usize) -> Result<Vec<CheckpointInfo>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, project_id, label, kind, created_at, file_count, byte_count, meta
             FROM checkpoints WHERE project_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(
            params![project_id, limit.clamp(1, 200) as i64],
            row_to_checkpoint,
        )?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Bytes on disk of all file copies, of every project in this data folder.
    pub fn copies_on_disk(&self) -> u64 {
        fs::read_dir(&self.paths.blobs_dir)
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok()?.metadata().ok())
            .filter(fs::Metadata::is_file)
            .map(|meta| meta.len())
            .sum()
    }

    /// Delete old checkpoints and the blobs only they used. Always keeps the
    /// newest checkpoint, checkpoints an undo record or verification refers
    /// to, and every blob still used by another checkpoint or undo record.
    pub fn prune_checkpoints(
        &self,
        project_id: &str,
        keep: Option<usize>,
        older_than_days: Option<u64>,
        apply: bool,
    ) -> Result<CheckpointPruneReport> {
        self.require_project(project_id)?;
        if keep.is_none() && older_than_days.is_none() {
            return Err(CortexError::validation(
                "checkpoint prune needs --keep N or --older-than DAYS",
            ));
        }
        if keep == Some(0) {
            return Err(CortexError::validation("--keep must be at least 1"));
        }
        // From reading what is in use to the last deletion no other program
        // may start to rely on a blob that is about to go.
        let _blobs_locked = apply
            .then(|| -> Result<fs::File> {
                let lock = open_blob_lock(&self.paths.blobs_dir)?;
                lock.lock()?;
                Ok(lock)
            })
            .transpose()?;
        let mut stmt = self.conn.prepare(
            "SELECT id, project_id, label, kind, created_at, file_count, byte_count, meta
             FROM checkpoints WHERE project_id = ?1 ORDER BY created_at DESC, rowid DESC",
        )?;
        let all = stmt
            .query_map(params![project_id], row_to_checkpoint)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        if all.is_empty() {
            return Ok(CheckpointPruneReport {
                applied: apply,
                checkpoints: Vec::new(),
                blob_count: 0,
                blob_bytes: 0,
            });
        }
        let mut referenced: HashSet<String> = HashSet::new();
        let mut vstmt = self.conn.prepare(
            "SELECT DISTINCT checkpoint_id FROM verifications WHERE checkpoint_id IS NOT NULL",
        )?;
        for row in vstmt.query_map([], |r| r.get::<_, String>(0))? {
            referenced.insert(row?);
        }
        drop(vstmt);
        let (undo_checkpoints, undo_blobs) = self.undo_references()?;
        referenced.extend(undo_checkpoints);
        let cutoff = older_than_days.map(|days| {
            let ms = i64::try_from(days.saturating_mul(86_400_000)).unwrap_or(i64::MAX);
            now_ms().saturating_sub(ms)
        });
        let mut candidates: Vec<CheckpointInfo> = Vec::new();
        for (index, cp) in all.iter().enumerate() {
            if index == 0
                || keep.is_some_and(|n| index < n)
                || referenced.contains(&cp.id)
                || cutoff.is_some_and(|c| cp.created_at > c)
            {
                continue;
            }
            candidates.push(cp.clone());
        }
        if candidates.is_empty() {
            return Ok(CheckpointPruneReport {
                applied: apply,
                checkpoints: Vec::new(),
                blob_count: 0,
                blob_bytes: 0,
            });
        }
        let candidate_ids: HashSet<&str> = candidates.iter().map(|c| c.id.as_str()).collect();
        let mut candidate_blobs: HashSet<String> = HashSet::new();
        let mut remaining_refs: HashSet<String> = HashSet::new();
        let mut fstmt = self
            .conn
            .prepare("SELECT checkpoint_id, blob_hash FROM checkpoint_files")?;
        for row in fstmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (checkpoint_id, hash) = row?;
            if candidate_ids.contains(checkpoint_id.as_str()) {
                candidate_blobs.insert(hash);
            } else {
                remaining_refs.insert(hash);
            }
        }
        drop(fstmt);
        drop(candidate_ids);
        let mut blobs: Vec<(String, u64)> = Vec::new();
        for hash in candidate_blobs {
            if remaining_refs.contains(&hash) || undo_blobs.contains(&hash) {
                continue;
            }
            if hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
                continue;
            }
            let path = self.paths.blobs_dir.join(format!("{hash}.zst"));
            match fs::metadata(&path) {
                Ok(meta) if meta.is_file() => blobs.push((hash, meta.len())),
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        let blob_bytes: u64 = blobs.iter().map(|(_, bytes)| bytes).sum();
        if apply {
            let tx = self.conn.unchecked_transaction()?;
            for cp in &candidates {
                tx.execute(
                    "DELETE FROM checkpoint_skipped_files WHERE checkpoint_id = ?1",
                    params![cp.id],
                )?;
                tx.execute(
                    "DELETE FROM checkpoint_files WHERE checkpoint_id = ?1",
                    params![cp.id],
                )?;
                tx.execute(
                    "DELETE FROM checkpoints WHERE id = ?1 AND project_id = ?2",
                    params![cp.id, project_id],
                )?;
            }
            tx.commit()?;
            for (hash, _) in &blobs {
                let path = self.paths.blobs_dir.join(format!("{hash}.zst"));
                match fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
        }
        Ok(CheckpointPruneReport {
            applied: apply,
            checkpoints: candidates,
            blob_count: blobs.len(),
            blob_bytes,
        })
    }

    fn checkpoint_entries(&self, checkpoint_id: &str) -> Result<Vec<FileEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT rel_path, blob_hash, size, mode FROM checkpoint_files WHERE checkpoint_id = ?1 ORDER BY rel_path",
        )?;
        let rows = stmt.query_map(params![checkpoint_id], |r| {
            Ok(FileEntry {
                rel_path: r.get(0)?,
                blob_hash: r.get(1)?,
                size: r.get(2)?,
                mode: r.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    fn checkpoint_skipped_paths(&self, checkpoint_id: &str) -> Result<HashSet<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT rel_path FROM checkpoint_skipped_files WHERE checkpoint_id = ?1")?;
        let rows = stmt.query_map(params![checkpoint_id], |r| r.get::<_, String>(0))?;
        let mut out = HashSet::new();
        for r in rows {
            out.insert(r?);
        }
        Ok(out)
    }

    /// Files to restore and paths to remove for a rollback to `target`. Its own
    /// snapshot does not hold ignored or large files, so those come from the
    /// first later checkpoint that captured one because Cortex was about to
    /// change it.
    fn rollback_state(&self, target: &CheckpointInfo) -> Result<(Vec<FileEntry>, Vec<String>)> {
        let mut files = self.checkpoint_entries(&target.id)?;
        let mut absent = meta_paths(&target.meta, ABSENT_PATHS_KEY);
        let mut known: HashSet<String> = files.iter().map(|f| f.rel_path.clone()).collect();
        known.extend(absent.iter().cloned());
        // rowid is creation order; timestamps can tie.
        let mut stmt = self.conn.prepare(
            "SELECT id, meta FROM checkpoints
             WHERE project_id = ?1 AND rowid > (SELECT rowid FROM checkpoints WHERE id = ?2)
             ORDER BY rowid",
        )?;
        let later = stmt
            .query_map(params![target.project_id, target.id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, meta) in later {
            let meta: Value = serde_json::from_str(&meta).unwrap_or(Value::Null);
            let mut captured = meta_paths(&meta, CAPTURED_PATHS_KEY);
            captured.retain(|p| known.insert(p.clone()));
            if !captured.is_empty() {
                let entries = self.checkpoint_entries(&id)?;
                files.extend(
                    entries
                        .into_iter()
                        .filter(|e| captured.contains(&e.rel_path)),
                );
            }
            let mut gone = meta_paths(&meta, ABSENT_PATHS_KEY);
            gone.retain(|p| known.insert(p.clone()));
            absent.extend(gone);
        }
        Ok((files, absent))
    }

    /// Dry run of [`Store::rollback_checkpoint`]: which files would be
    /// restored and which newly created files would be removed. Nothing in the
    /// workspace or the database is changed.
    pub fn preview_rollback(
        &self,
        project_id: &str,
        checkpoint_id: &str,
    ) -> Result<RollbackPreview> {
        let project = self.require_project(project_id)?;
        let root = project_root(&project)?;
        ensure_not_data_root(&root, &self.paths.root)?;
        ensure_safe_workspace_root(&root)?;
        let target = self.get_checkpoint(project_id, checkpoint_id)?;
        let (target_files, absent) = self.rollback_state(&target)?;
        let mut protected: HashSet<String> =
            target_files.iter().map(|f| f.rel_path.clone()).collect();
        let skipped = self.checkpoint_skipped_paths(checkpoint_id)?;
        let not_captured = target.meta["skippedLarge"].as_i64().unwrap_or(0) > skipped.len() as i64
            || target.meta["truncated"].as_bool().unwrap_or(false);
        protected.extend(skipped);
        let mut would_restore = Vec::new();
        let mut would_remove = Vec::new();
        let mut retained = Vec::new();
        for entry in &target_files {
            let Ok(rel) = validate_rel_path(&entry.rel_path) else {
                continue;
            };
            let full = root.join(rel);
            if path_has_symlink(&root, &full) {
                retained.push(format!("{}: symlink in path", entry.rel_path));
                continue;
            }
            let current = fs::read(&full).ok().map(|b| full_hash(&b));
            if current.as_deref() != Some(entry.blob_hash.as_str())
                || mode_differs(&full, entry.mode)
            {
                would_restore.push(entry.rel_path.clone());
            }
        }
        for path in list_workspace_files_excluding(&root, std::slice::from_ref(&self.paths.root)) {
            let Ok(rel) = path.strip_prefix(&root) else {
                continue;
            };
            let rel_slash = path_to_slash(rel);
            match classify_new_file(&root, &path, &rel_slash, &protected, target.created_at) {
                NewFileVerdict::Remove => would_remove.push(rel_slash),
                NewFileVerdict::Retain(reason) => retained.push(reason),
                NewFileVerdict::Ignore => {}
            }
        }
        if not_captured {
            // The rollback cannot tell these from files that were there before.
            retained.extend(
                would_remove
                    .drain(..)
                    .map(|rel| format!("{rel}: the checkpoint did not capture every file")),
            );
        }
        for rel in absent {
            if !would_remove.contains(&rel)
                && !protected.contains(&rel)
                && validate_rel_path(&rel).is_ok_and(|p| {
                    let full = root.join(p);
                    !path_has_symlink(&root, &full) && full.is_file()
                })
            {
                retained.retain(|r: &String| !r.starts_with(&format!("{rel}: ")));
                would_remove.push(rel);
            }
        }
        would_remove.sort();
        for p in would_restore.iter_mut().chain(would_remove.iter_mut()) {
            let cleaned = crate::redact::sanitize_line(p.as_str()).0;
            *p = cleaned;
        }
        for reason in &mut retained {
            let cleaned = crate::redact::sanitize_line(reason.as_str()).0;
            *reason = cleaned;
        }
        Ok(RollbackPreview {
            checkpoint_id: checkpoint_id.to_string(),
            would_restore,
            would_remove,
            retained,
        })
    }

    /// What going back to a checkpoint would do to one file, as changed lines:
    /// `-` is there now, `+` comes back. Empty when only the permissions
    /// differ, None for a file that is not text.
    pub fn preview_rollback_file(
        &self,
        project_id: &str,
        checkpoint_id: &str,
        rel_path: &str,
    ) -> Result<Option<String>> {
        const MAX_LINES: usize = 2000;
        let project = self.require_project(project_id)?;
        let root = project_root(&project)?;
        let full = root.join(validate_rel_path(rel_path)?);
        if path_has_symlink(&root, &full) {
            return Err(CortexError::security("symlink in path"));
        }
        let target = self.get_checkpoint(project_id, checkpoint_id)?;
        let (files, _) = self.rollback_state(&target)?;
        let then = match files.iter().find(|f| f.rel_path == rel_path) {
            Some(entry) => read_blob(&self.paths.blobs_dir, &entry.blob_hash)?,
            // A file that was made afterwards.
            None => Vec::new(),
        };
        let now = match fs::metadata(&full) {
            Ok(meta) if !meta.is_file() || meta.len() > MAX_TOUCHED_FILE_BYTES => return Ok(None),
            Ok(_) => fs::read(&full)?,
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(why) => return Err(why.into()),
        };
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).ok().filter(|t| !t.contains('\0'));
        let (Some(now), Some(then)) = (text(now), text(then)) else {
            return Ok(None);
        };
        if now == then {
            return Ok(Some(String::new()));
        }
        Ok(Some(crate::integrations::make_diff_preview(
            &now, &then, MAX_LINES,
        )))
    }

    /// Restore the workspace to a checkpoint. Before touching anything, a
    /// recovery snapshot of the current state is created so rollback itself is
    /// reversible. Files created after the checkpoint are removed when
    /// `remove_created` is true; their content is preserved in the recovery snapshot.
    pub fn rollback_checkpoint(
        &self,
        project_id: &str,
        checkpoint_id: &str,
        remove_created: bool,
    ) -> Result<RollbackOutcome> {
        let project = self.require_project(project_id)?;
        let root = project_root(&project)?;
        ensure_not_data_root(&root, &self.paths.root)?;
        ensure_safe_workspace_root(&root)?;
        let target = self.get_checkpoint(project_id, checkpoint_id)?;
        let (target_files, absent) = self.rollback_state(&target)?;
        let target_manifest: HashSet<String> =
            target_files.iter().map(|f| f.rel_path.clone()).collect();
        let target_skipped = self.checkpoint_skipped_paths(checkpoint_id)?;
        let target_skipped_meta = target
            .meta
            .get("skippedLarge")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);

        // Recovery snapshot first (also validates workspace accessibility).
        // Files the target knows about are captured too when they are now
        // git-ignored or large, otherwise they could not be restored safely.
        let known: Vec<String> = target_files
            .iter()
            .map(|f| f.rel_path.clone())
            .chain(absent.iter().cloned())
            .collect();
        let recovery = self.create_checkpoint_scoped(
            project_id,
            Some(&format!("before rollback {}", short_id(checkpoint_id))),
            "rollback-recovery",
            TouchedPaths::BestEffort(&known),
        )?;
        let recovery_skipped = self.checkpoint_skipped_paths(&recovery.id)?;
        let recovery_skipped_meta = recovery
            .meta
            .get("skippedLarge")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        // Legacy v1 checkpoints only have the skippedLarge count, not the paths.
        // When the manifest is incomplete we cannot tell which shrunken files
        // pre-existed, so new-file removal must be disabled entirely.
        let skipped_manifest_incomplete = target_skipped_meta > target_skipped.len() as i64
            || recovery_skipped_meta > recovery_skipped.len() as i64;
        // Paths that existed at snapshot time but were skipped for size must never
        // be treated as "created after the checkpoint" and deleted, even if they
        // have shrunk since then. Recovery-skipped paths are protected as well.
        let mut protected_paths = target_manifest.clone();
        protected_paths.extend(target_skipped.iter().cloned());
        protected_paths.extend(recovery_skipped.iter().cloned());
        let recovery_files: std::collections::HashMap<_, _> = self
            .checkpoint_entries(&recovery.id)?
            .into_iter()
            .map(|f| (f.rel_path, f.blob_hash))
            .collect();

        let mut restored = 0usize;
        let mut unchanged = 0usize;
        let mut skipped = 0usize;
        let mut errors: Vec<String> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();
        let skipped_large_total = target
            .meta
            .get("skippedLarge")
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
            + recovery
                .meta
                .get("skippedLarge")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
        if skipped_large_total > 0 {
            warnings.push(format!(
                "{skipped_large_total} file(s) were over the 2 MiB snapshot limit or unreadable and were not captured/restored; their paths were protected from deletion"
            ));
        }

        for entry in &target_files {
            let rel = match validate_rel_path(&entry.rel_path) {
                Ok(r) => r,
                Err(e) => {
                    skipped += 1;
                    errors.push(format!("unsafe path in manifest skipped: {e}"));
                    continue;
                }
            };
            let dest = root.join(&rel);
            if recovery_skipped.contains(&entry.rel_path) {
                skipped += 1;
                if errors.len() < 10 {
                    errors.push(format!(
                        "{}: current file exceeds recovery snapshot limit",
                        entry.rel_path
                    ));
                }
                continue;
            }
            match restore_file(
                &root,
                &dest,
                &entry.blob_hash,
                entry.size,
                entry.mode,
                recovery_files.get(&entry.rel_path).map(String::as_str),
                &self.paths.blobs_dir,
            ) {
                Ok(RestoreState::Restored) => restored += 1,
                Ok(RestoreState::Unchanged) => unchanged += 1,
                Ok(RestoreState::Skipped(reason)) => {
                    skipped += 1;
                    if errors.len() < 10 {
                        errors.push(format!("{}: {reason}", entry.rel_path));
                    }
                }
                Err(e) => {
                    skipped += 1;
                    if errors.len() < 10 {
                        errors.push(format!("{}: {e}", entry.rel_path));
                    }
                }
            }
        }

        let mut removed_count = 0usize;
        let mut removed_paths = Vec::new();
        let truncated_snapshot = target
            .meta
            .get("truncated")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let recovery_truncated = recovery
            .meta
            .get("truncated")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if truncated_snapshot {
            warnings.push(
                "the target checkpoint hit the file-count limit; some files were not captured"
                    .into(),
            );
        }
        if remove_created && (skipped > 0 || !errors.is_empty()) {
            warnings.push("incomplete restore: retained newly created files".into());
        } else if remove_created {
            // Paths Cortex created itself: known to be absent at capture
            // time, so ignore rules, the size limit and an incomplete snapshot do
            // not matter.
            for rel_slash in &absent {
                let Ok(rel) = validate_rel_path(rel_slash) else {
                    continue;
                };
                let path = root.join(rel);
                if path_has_symlink(&root, &path)
                    || !path.is_file()
                    || protected_paths.contains(rel_slash)
                {
                    continue;
                }
                let saved = recovery_files.get(rel_slash).is_some_and(|hash| {
                    fs::read(&path).is_ok_and(|bytes| full_hash(&bytes) == *hash)
                });
                if !saved {
                    skipped += 1;
                    if warnings.len() < 10 {
                        warnings.push(format!(
                            "{rel_slash}: not captured or changed during rollback, retained"
                        ));
                    }
                    continue;
                }
                match crate::beneath::remove(&root, &path) {
                    Ok(()) => {
                        removed_count += 1;
                        if removed_paths.len() < 50 {
                            removed_paths.push(rel_slash.clone());
                        }
                    }
                    Err(e) => {
                        if errors.len() < 10 {
                            errors.push(format!("could not remove new file {rel_slash}: {e}"));
                        }
                    }
                }
            }
            if skipped_manifest_incomplete {
                errors.push(
                    "checkpoint skipped-file manifest is incomplete (legacy snapshot); new-file removal skipped for safety".into(),
                );
            } else if truncated_snapshot || recovery_truncated {
                errors.push(
                    "snapshot or recovery snapshot hit the file-count limit; new-file removal skipped for safety".into(),
                );
            } else {
                let current =
                    list_workspace_files_excluding(&root, std::slice::from_ref(&self.paths.root));
                for path in current {
                    let Ok(rel) = path.strip_prefix(&root) else {
                        continue;
                    };
                    let rel_slash = path_to_slash(rel);
                    match classify_new_file(
                        &root,
                        &path,
                        &rel_slash,
                        &protected_paths,
                        target.created_at,
                    ) {
                        NewFileVerdict::Remove => {}
                        NewFileVerdict::Ignore => continue,
                        NewFileVerdict::Retain(reason) => {
                            if warnings.len() < 10 {
                                warnings.push(reason);
                            }
                            continue;
                        }
                    }
                    // Never delete a file created or modified after the recovery snapshot.
                    let saved = recovery_files.get(&rel_slash);
                    if !saved.is_some_and(|hash| {
                        fs::read(&path).is_ok_and(|bytes| full_hash(&bytes) == *hash)
                    }) {
                        skipped += 1;
                        if warnings.len() < 10 {
                            warnings.push(format!(
                                "{rel_slash}: not captured or changed during rollback, retained"
                            ));
                        }
                        continue;
                    }
                    match crate::beneath::remove(&root, &path) {
                        Ok(()) => {
                            removed_count += 1;
                            if removed_paths.len() < 50 {
                                removed_paths.push(rel_slash);
                            }
                        }
                        Err(e) => {
                            if errors.len() < 10 {
                                errors.push(format!("could not remove new file {rel_slash}: {e}"));
                            }
                        }
                    }
                }
            }
        }

        let status = if errors.is_empty() && skipped == 0 && warnings.is_empty() {
            RollbackStatus::Complete
        } else if !errors.is_empty() && restored == 0 && unchanged == 0 && removed_count == 0 {
            RollbackStatus::Failed
        } else {
            RollbackStatus::Incomplete
        };
        for p in &mut removed_paths {
            let cleaned = crate::redact::sanitize_line(p.as_str()).0;
            *p = cleaned;
        }
        for message in errors.iter_mut().chain(warnings.iter_mut()) {
            let cleaned = crate::redact::sanitize_line(message.as_str()).0;
            *message = cleaned;
        }
        Ok(RollbackOutcome {
            checkpoint_id: checkpoint_id.to_string(),
            status,
            recovery_checkpoint_id: recovery.id,
            restored_count: restored,
            unchanged_count: unchanged,
            removed_created_count: removed_count,
            removed_created_paths: removed_paths,
            skipped_count: skipped,
            errors,
            warnings,
        })
    }

    // ---------------------------------------------------------------------
    // Verification records (with optional auto-rollback on failure)
    // ---------------------------------------------------------------------

    /// A check reported by an agent or a person.
    #[allow(clippy::too_many_arguments)]
    pub fn record_verification(
        &self,
        project_id: &str,
        checkpoint_id: Option<&str>,
        name: &str,
        command: Option<&str>,
        result: &str,
        notes: Option<&str>,
        auto_revert: Option<bool>,
    ) -> Result<VerifyOutcome> {
        // Only the hook may say that it saw a run.
        let mut name = name.trim();
        while let Some(rest) = name.strip_prefix(OBSERVED_PREFIX.trim_end()) {
            name = rest.trim_start();
        }
        self.record_check(
            project_id,
            checkpoint_id,
            name,
            command,
            result,
            notes,
            auto_revert,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_check(
        &self,
        project_id: &str,
        checkpoint_id: Option<&str>,
        name: &str,
        command: Option<&str>,
        result: &str,
        notes: Option<&str>,
        auto_revert: Option<bool>,
    ) -> Result<VerifyOutcome> {
        self.require_project(project_id)?;
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 200 {
            return Err(CortexError::validation("name is required (1-200 chars)"));
        }
        let (name, _) = redact_secrets(name);
        let name = name.as_str();
        let mut result_l = result.trim().to_ascii_lowercase();
        // Only the hook reports `no_evidence` itself; agents claim a pass.
        let observed = result_l == NO_EVIDENCE && name.starts_with(OBSERVED_PREFIX);
        if !observed && !matches!(result_l.as_str(), "pass" | "fail" | "error") {
            return Err(CortexError::validation(
                "result must be 'pass', 'fail' or 'error', or 'not_run' for a check you could not run",
            ));
        }
        let checkpoint_id = checkpoint_id.map(str::trim).filter(|s| !s.is_empty());
        if let Some(cid) = checkpoint_id {
            self.get_checkpoint(project_id, cid)?;
        }
        let command_clean = command.map(str::trim).filter(|s| !s.is_empty()).map(|s| {
            let (clean, _) = redact_secrets(s);
            truncate_chars(&clean, 1000)
        });
        let mut notes = notes.map(str::to_string);
        if observed {
            notes = Some(format!("{NO_EVIDENCE_PREFIX}{}", notes.unwrap_or_default()));
        } else if result_l == "pass" && !name.starts_with(OBSERVED_PREFIX) {
            let (weighed, explained) =
                self.weigh_claimed_pass(project_id, command, notes.as_deref())?;
            result_l = weighed.to_string();
            notes = explained;
        }
        let notes_clean = notes
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                let (clean, _) = redact_secrets(s);
                truncate_chars(&clean, 4000)
            });

        let mut rollback: Option<RollbackOutcome> = None;
        let mut rollback_summary: Option<String> = None;
        let mut auto_reverted = false;
        if !matches!(result_l.as_str(), "pass" | NO_EVIDENCE)
            && let Some(cid) = checkpoint_id
            && auto_revert.unwrap_or(true)
        {
            match self.rollback_checkpoint(project_id, cid, true) {
                Ok(outcome) => {
                    let complete = outcome.status == RollbackStatus::Complete;
                    auto_reverted = complete;
                    let mut summary = if complete {
                        format!(
                            "auto-rolled back {}: restored {}, unchanged {}, removed {} new file(s); recovery {}",
                            cid,
                            outcome.restored_count,
                            outcome.unchanged_count,
                            outcome.removed_created_count,
                            outcome.recovery_checkpoint_id
                        )
                    } else {
                        format!(
                            "auto-rollback {} for {}: restored {}, skipped {}, removed {}; recovery {}; manual review required",
                            outcome.status.as_str().to_ascii_uppercase(),
                            cid,
                            outcome.restored_count,
                            outcome.skipped_count,
                            outcome.removed_created_count,
                            outcome.recovery_checkpoint_id
                        )
                    };
                    if !outcome.errors.is_empty() {
                        summary.push_str(&format!("; errors: {}", outcome.errors.join(" | ")));
                    }
                    if !outcome.warnings.is_empty() {
                        summary.push_str(&format!("; warnings: {}", outcome.warnings.join(" | ")));
                    }
                    rollback_summary = Some(summary);
                    rollback = Some(outcome);
                }
                Err(e) => {
                    rollback_summary = Some(format!("auto-rollback failed: {e}"));
                }
            }
        }

        let id = new_id("v")?;
        let now = now_ms();
        self.conn.execute(
            "INSERT INTO verifications(id, project_id, checkpoint_id, name, command, result, notes, auto_reverted, rollback_summary, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                id,
                project_id,
                checkpoint_id,
                name,
                command_clean,
                // The table's CHECK constraint has no `no_evidence`.
                if result_l == NO_EVIDENCE { "error" } else { &result_l },
                notes_clean,
                if auto_reverted { 1 } else { 0 },
                rollback_summary,
                now
            ],
        )?;
        let verification = Verification {
            id,
            project_id: project_id.to_string(),
            checkpoint_id: checkpoint_id.map(|s| s.to_string()),
            name: name.to_string(),
            command: command_clean,
            result: result_l,
            notes: notes_clean,
            auto_reverted,
            rollback_summary,
            created_at: now,
        };
        Ok(VerifyOutcome {
            verification,
            rollback,
        })
    }

    pub fn list_verifications(&self, project_id: &str, limit: usize) -> Result<Vec<Verification>> {
        self.verifications_named(project_id, None, limit)
    }

    /// Whether an absolute path lies outside the project folder. A path with
    /// `..` is not judged here; the memory check refuses it.
    pub(crate) fn is_outside_project(&self, project_id: &str, path: &str) -> Result<bool> {
        let path = Path::new(path);
        if path.components().any(|part| part.as_os_str() == "..") {
            return Ok(false);
        }
        let root = project_root(&self.require_project(project_id)?)?;
        let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        Ok(!path.starts_with(&root) && !real(path).starts_with(real(&root)))
    }

    /// The newest verifications, of one name when it is given.
    pub(crate) fn has_verification(&self, project_id: &str, id: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM verifications WHERE project_id = ?1 AND id = ?2)",
            params![project_id, id],
            |r| r.get(0),
        )?)
    }

    pub(crate) fn verifications_named(
        &self,
        project_id: &str,
        name: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Verification>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, project_id, checkpoint_id, name, command, result, notes, auto_reverted, rollback_summary, created_at
             FROM verifications WHERE project_id = ?1 AND (?3 IS NULL OR name = ?3)
             ORDER BY created_at DESC, rowid DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![project_id, limit.clamp(1, 200) as i64, name], |r| {
            let notes: Option<String> = r.get(6)?;
            let mut result: String = r.get(5)?;
            if result == "error"
                && notes
                    .as_deref()
                    .is_some_and(|n| n.starts_with(NO_EVIDENCE_PREFIX.trim_end()))
            {
                result = NO_EVIDENCE.to_string();
            }
            Ok(Verification {
                id: r.get(0)?,
                project_id: r.get(1)?,
                checkpoint_id: r.get(2)?,
                name: r.get(3)?,
                command: r.get(4)?,
                result,
                notes,
                auto_reverted: r.get::<_, i64>(7)? != 0,
                rollback_summary: r.get(8)?,
                created_at: r.get(9)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }
}

fn short_id(id: &str) -> String {
    id.rsplit('_')
        .next()
        .unwrap_or(id)
        .chars()
        .take(8)
        .collect::<String>()
}

fn row_to_checkpoint(row: &Row<'_>) -> rusqlite::Result<CheckpointInfo> {
    let meta_str: String = row.get(7)?;
    Ok(CheckpointInfo {
        id: row.get(0)?,
        project_id: row.get(1)?,
        label: row.get(2)?,
        kind: row.get(3)?,
        created_at: row.get(4)?,
        file_count: row.get(5)?,
        byte_count: row.get(6)?,
        meta: serde_json::from_str(&meta_str).unwrap_or(Value::Null),
    })
}

pub fn project_root(project: &crate::model::Project) -> Result<PathBuf> {
    let root_str = project.root_path.as_deref().ok_or_else(|| {
        CortexError::Unavailable(
            "project has no workspace root; run `cortex init` inside your project directory or open a project folder in the GUI".into(),
        )
    })?;
    let root = canonicalize_path(Path::new(root_str)).map_err(|_| {
        CortexError::Unavailable(format!(
            "workspace path is no longer accessible: {root_str}"
        ))
    })?;
    if !root.is_dir() {
        return Err(CortexError::validation("workspace path is not a directory"));
    }
    Ok(root)
}

/// Build a git-ignore-aware list of workspace files, skipping VCS/build/cache dirs
/// and symlinks. Sorted by path for deterministic manifests.
pub fn list_workspace_files(root: &Path) -> Vec<PathBuf> {
    list_workspace_files_excluding(root, &[])
}

/// Like [`list_workspace_files`], but also skips files under any `exclude` path
/// that lies strictly inside the workspace (for example a custom Cortex data
/// directory placed inside the repo by the user). The workspace root itself is
/// never excluded, and exclude paths that are ancestors of the root are ignored.
pub fn list_workspace_files_excluding(root: &Path, excludes: &[PathBuf]) -> Vec<PathBuf> {
    let root_canon = canonicalize_path(root).unwrap_or_else(|_| root.to_path_buf());
    let excludes: Vec<PathBuf> = excludes
        .iter()
        .filter_map(|p| canonicalize_path(p).ok())
        .filter(|p| p != &root_canon && !root_canon.starts_with(p))
        .collect();
    let git_trusted =
        crate::hygiene::git_repository_state(root).1 == crate::hygiene::GitDirState::Trusted;
    let filter_excludes = excludes.clone();
    let mut out = Vec::new();
    let walker = WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .require_git(false)
        .parents(git_trusted)
        .follow_links(false)
        .filter_entry(move |entry| {
            if !keep_workspace_entry(entry) {
                return false;
            }
            let path = entry.path();
            !filter_excludes
                .iter()
                .any(|ex| path == ex || path.starts_with(ex))
        })
        .build();
    for entry in walker.flatten() {
        let ft = entry.file_type();
        if let Some(ft) = ft
            && ft.is_file()
            && !ft.is_symlink()
        {
            out.push(entry.into_path());
        }
    }
    // Ignore rules hide a tracked file from the walk (for example a committed
    // generated file, or one inside a skipped build folder); git restores it
    // just the same, so the manifest must include it.
    if git_trusted
        && let Some(tracked) =
            crate::hygiene::git_tracked(root, &crate::hooks::empty_git_hooks_path())
    {
        let mut seen: HashSet<PathBuf> = out.iter().cloned().collect();
        for rel in tracked {
            let Ok(rel_path) = validate_rel_path(&rel) else {
                continue;
            };
            let full = root.join(rel_path);
            if seen.contains(&full)
                || excludes
                    .iter()
                    .any(|ex| full.as_path() == ex.as_path() || full.starts_with(ex))
                || path_has_symlink(root, &full)
            {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&full) else {
                continue;
            };
            if meta.is_file() && !meta.file_type().is_symlink() && seen.insert(full.clone()) {
                out.push(full);
            }
        }
    }
    out.sort();
    out
}

pub(crate) fn keep_workspace_entry(entry: &ignore::DirEntry) -> bool {
    if entry.depth() == 0 {
        return true;
    }
    if entry.file_type().map(|t| t.is_dir()).unwrap_or(false)
        && let Some(name) = entry.file_name().to_str()
        && EXCLUDED_DIRS.contains(&name)
    {
        return false;
    }
    true
}

fn scan_workspace(root: &Path, blobs_dir: &Path, data_root: &Path) -> Result<SnapshotScan> {
    let files = list_workspace_files_excluding(root, &[data_root.to_path_buf()]);
    let mut entries = Vec::with_capacity(files.len().min(MAX_SNAPSHOT_FILES));
    let mut skipped_large = 0usize;
    let mut skipped_paths: Vec<String> = Vec::new();
    let mut truncated = false;
    let mut written = Written::default();
    let mut total_bytes: i64 = 0;

    for path in files {
        if entries.len() >= MAX_SNAPSHOT_FILES {
            truncated = true;
            break;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel_slash = path_to_slash(rel);
        if rel.to_str().is_none() {
            // The manifest holds text; such a name could not be found again.
            skipped_large += 1;
            skipped_paths.push(rel_slash);
            continue;
        }
        if validate_rel_path(&rel_slash).is_err() {
            continue;
        }
        if path_has_symlink(root, &path) {
            continue;
        }
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if !meta.is_file() || meta.file_type().is_symlink() {
            continue;
        }
        let size = meta.len();
        if size > MAX_SNAPSHOT_FILE_BYTES {
            if skipped_paths.len() >= MAX_SNAPSHOT_FILES {
                truncated = true;
                break;
            }
            skipped_large += 1;
            skipped_paths.push(rel_slash);
            continue;
        }
        // One file that is unreadable or being written does not cost the
        // whole snapshot; it is listed and never deleted by a rollback.
        let Some(bytes) = crate::hygiene::read_regular(&path, MAX_SNAPSHOT_FILE_BYTES)
            .filter(|b| b.len() as u64 == size)
        else {
            skipped_large += 1;
            skipped_paths.push(rel_slash);
            continue;
        };
        let hash = full_hash(&bytes);
        written.add(store_blob(blobs_dir, &hash, &bytes)?);
        let mode = file_mode(&meta);
        entries.push(FileEntry {
            rel_path: rel_slash,
            blob_hash: hash,
            size: size as i64,
            mode,
        });
        total_bytes += size as i64;
    }
    Ok(SnapshotScan {
        entries,
        skipped_large,
        skipped_paths,
        truncated,
        total_bytes,
        written,
    })
}

/// Files a checkpoint must capture besides the ordinary workspace walk.
#[derive(Clone, Copy)]
enum TouchedPaths<'a> {
    None,
    /// Fail when an existing file cannot be captured.
    Required(&'a [String]),
    /// Leave files that cannot be captured out; the caller reports them.
    BestEffort(&'a [String]),
}

fn meta_paths(meta: &Value, key: &str) -> Vec<String> {
    meta.get(key)
        .and_then(Value::as_array)
        .map(|paths| {
            paths
                .iter()
                .filter_map(|p| p.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Add `touched` files the walk left out to `scan`; returns the touched paths
/// that do not exist.
fn capture_touched(
    root: &Path,
    blobs_dir: &Path,
    scan: &mut SnapshotScan,
    touched: TouchedPaths<'_>,
) -> Result<Vec<String>> {
    let (paths, required) = match touched {
        TouchedPaths::None => return Ok(Vec::new()),
        TouchedPaths::Required(paths) => (paths, true),
        TouchedPaths::BestEffort(paths) => (paths, false),
    };
    let captured: HashSet<String> = scan.entries.iter().map(|e| e.rel_path.clone()).collect();
    let mut absent = Vec::new();
    for rel_slash in paths {
        if captured.contains(rel_slash) {
            continue;
        }
        let entry = match capture_file(root, blobs_dir, rel_slash, &mut scan.written) {
            Ok(Some(entry)) => entry,
            Ok(None) => {
                absent.push(rel_slash.clone());
                continue;
            }
            Err(e) if required => return Err(e),
            Err(_) => continue,
        };
        if let Some(at) = scan.skipped_paths.iter().position(|p| p == rel_slash) {
            scan.skipped_paths.swap_remove(at);
            scan.skipped_large = scan.skipped_large.saturating_sub(1);
        }
        scan.total_bytes += entry.size;
        scan.entries.push(entry);
    }
    Ok(absent)
}

/// Store one file as a blob. `Ok(None)` means the path does not exist.
pub(crate) fn capture_file(
    root: &Path,
    blobs_dir: &Path,
    rel_slash: &str,
    written: &mut Written,
) -> Result<Option<FileEntry>> {
    let full = root.join(validate_rel_path(rel_slash)?);
    if path_has_symlink(root, &full) {
        return Err(CortexError::security(format!(
            "refusing to snapshot a symlinked path: {rel_slash}"
        )));
    }
    let meta = match fs::symlink_metadata(&full) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if !meta.is_file() {
        return Err(CortexError::validation(format!(
            "not a regular file: {rel_slash}"
        )));
    }
    if meta.len() > MAX_TOUCHED_FILE_BYTES {
        return Err(CortexError::validation(format!(
            "{rel_slash} is too large to back up ({} bytes; max {MAX_TOUCHED_FILE_BYTES})",
            meta.len()
        )));
    }
    let bytes = crate::hygiene::read_regular(&full, MAX_TOUCHED_FILE_BYTES)
        .ok_or_else(|| CortexError::validation(format!("cannot be read: {rel_slash}")))?;
    if bytes.len() as u64 != meta.len() {
        return Err(CortexError::validation(format!(
            "file changed size during snapshot: {rel_slash}"
        )));
    }
    let hash = full_hash(&bytes);
    written.add(store_blob(blobs_dir, &hash, &bytes)?);
    Ok(Some(FileEntry {
        rel_path: rel_slash.to_string(),
        blob_hash: hash,
        size: bytes.len() as i64,
        mode: file_mode(&meta),
    }))
}

pub(crate) fn file_mode(meta: &fs::Metadata) -> Option<i64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some((meta.permissions().mode() & 0o777) as i64)
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

fn open_blob_lock(blobs_dir: &Path) -> Result<fs::File> {
    fs::create_dir_all(blobs_dir)?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(blobs_dir.join(".lock"))?)
}

/// Keep [`Store::prune_checkpoints`] from deleting blobs while the returned
/// file is open. A blob that is already stored is reused, so without this a
/// cleanup in another program could remove it before the new checkpoint or
/// undo record that needs it is written.
pub(crate) fn share_blobs(blobs_dir: &Path) -> Result<fs::File> {
    let lock = open_blob_lock(blobs_dir)?;
    match lock.lock_shared() {
        // Without file locks the cleanup refuses to run, so nothing is at risk.
        Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {}
        other => other?,
    }
    Ok(lock)
}

/// Size on disk when the copy was new, `None` when it was there already.
fn store_blob(blobs_dir: &Path, hash: &str, bytes: &[u8]) -> Result<Option<u64>> {
    let path = blobs_dir.join(format!("{hash}.zst"));
    if path.exists() {
        return Ok(None);
    }
    fs::create_dir_all(blobs_dir)?;
    let compressed = zstd::bulk::compress(bytes, 3)
        .map_err(|e| CortexError::Io(std::io::Error::other(format!("zstd compress: {e}"))))?;
    atomic_replace(&path, &compressed, Some(0o600))?;
    Ok(Some(compressed.len() as u64))
}

/// ` (2 new, 3.4 KB on disk)`: what a checkpoint added to the copies.
pub fn new_copies_note(meta: &Value) -> String {
    let number = |key: &str| meta.get(key).and_then(Value::as_u64);
    match (number(NEW_FILES_KEY), number(NEW_BYTES_KEY)) {
        (Some(0), _) => " (all copies were there already)".to_string(),
        (Some(files), Some(bytes)) => {
            format!(" ({files} new, {:.1} KB on disk)", bytes as f64 / 1024.0)
        }
        _ => String::new(),
    }
}

fn read_blob(blobs_dir: &Path, hash: &str) -> Result<Vec<u8>> {
    if !hash.chars().all(|c| c.is_ascii_hexdigit()) || hash.len() != 64 {
        return Err(CortexError::security("invalid blob hash"));
    }
    let path = blobs_dir.join(format!("{hash}.zst"));
    let bytes = fs::read(&path)?;
    let out = zstd::bulk::decompress(&bytes, MAX_TOUCHED_FILE_BYTES as usize)
        .map_err(|e| CortexError::Io(std::io::Error::other(format!("zstd decompress: {e}"))))?;
    if full_hash(&out) != hash {
        return Err(CortexError::security(
            "checkpoint blob integrity check failed (hash mismatch)",
        ));
    }
    Ok(out)
}

pub(crate) enum RestoreState {
    Restored,
    Unchanged,
    Skipped(String),
}

/// True when the file has other permissions than the checkpoint recorded.
fn mode_differs(path: &Path, recorded: Option<i64>) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        recorded.is_some_and(|want| {
            fs::metadata(path)
                .is_ok_and(|m| i64::from(m.permissions().mode() & 0o777) != want & 0o777)
        })
    }
    #[cfg(not(unix))]
    {
        let _ = (path, recorded);
        false
    }
}

pub(crate) fn restore_file(
    root: &Path,
    dest: &Path,
    blob_hash: &str,
    expected_size: i64,
    mode: Option<i64>,
    recovery_hash: Option<&str>,
    blobs_dir: &Path,
) -> Result<RestoreState> {
    if path_has_symlink(root, dest) {
        return Ok(RestoreState::Skipped(
            "symlink in path; refusing to write".into(),
        ));
    }
    let current = match fs::symlink_metadata(dest) {
        Ok(meta) if meta.is_file() && meta.len() <= MAX_TOUCHED_FILE_BYTES => {
            match crate::beneath::read(root, dest, MAX_TOUCHED_FILE_BYTES) {
                Some(bytes) if bytes.len() as u64 <= MAX_TOUCHED_FILE_BYTES => Some(bytes),
                _ => {
                    return Ok(RestoreState::Skipped(
                        "file changed while reading; refusing to restore".into(),
                    ));
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
        _ => {
            return Ok(RestoreState::Skipped(
                "destination is not a restorable file".into(),
            ));
        }
    };
    if current.as_deref().map(full_hash).as_deref() != recovery_hash {
        return Ok(RestoreState::Skipped(
            "file changed or was not captured during recovery".into(),
        ));
    }
    let content = read_blob(blobs_dir, blob_hash)?;
    if expected_size >= 0 && content.len() as i64 != expected_size {
        return Err(CortexError::security(format!(
            "checkpoint manifest size mismatch (expected {expected_size} bytes, got {})",
            content.len()
        )));
    }
    #[cfg(unix)]
    let existing_mode: Option<i64> = fs::symlink_metadata(dest).ok().map(|m| {
        use std::os::unix::fs::PermissionsExt;
        (m.permissions().mode() & 0o777) as i64
    });
    #[cfg(not(unix))]
    let existing_mode: Option<i64> = None;
    if current.as_ref() == Some(&content) {
        // Content is unchanged, but restore recorded permissions if they drifted.
        #[cfg(unix)]
        if let Some(mode) = mode {
            use std::os::unix::fs::PermissionsExt;
            let want = (mode & 0o777) as u32;
            if let Ok(meta) = fs::metadata(dest)
                && meta.permissions().mode() & 0o777 != want
            {
                fs::set_permissions(dest, fs::Permissions::from_mode(want))?;
            }
        }
        return Ok(RestoreState::Unchanged);
    }
    // Legacy v1 manifests have no mode: preserve the destination's current mode
    // if the file existed, otherwise keep the 0600 temp-file default.
    let effective_mode = mode.or(existing_mode);
    crate::beneath::replace(root, dest, &content, effective_mode)?;
    Ok(RestoreState::Restored)
}

/// True for paths inside a version-control directory (`.git`, `.hg`, `.svn`)
/// or for a `.git` link file. Git runs commands named in its own config and
/// hooks, so no Cortex write tool may touch them. Case is ignored because
/// macOS and Windows filesystems do; `git~1` is the Windows short name.
pub fn is_vcs_internal(rel: &str) -> bool {
    rel.split(['/', '\\']).any(|comp| {
        let name: String = comp
            .trim_end_matches(['.', ' '])
            .chars()
            // Code points HFS+ drops when it compares names.
            .filter(|c| !matches!(c, '\u{200c}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{206a}'..='\u{206f}' | '\u{feff}'))
            .collect::<String>()
            .to_ascii_lowercase();
        let name = name.split(':').next().unwrap_or("");
        matches!(name, ".git" | ".hg" | ".svn" | "git~1")
    })
}

pub(crate) fn refuse_vcs_internal(rel: &str) -> Result<()> {
    if is_vcs_internal(rel) {
        return Err(CortexError::security(format!(
            "refusing to change version-control internals: {rel}"
        )));
    }
    Ok(())
}

/// Files that make an agent, editor or shell run commands. Changing one is
/// allowed only with a preview token, so the change is always shown first.
pub fn is_agent_config(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    lower.split('/').any(|comp| {
        matches!(
            comp,
            ".claude"
                | ".codex"
                | ".cursor"
                | ".devcontainer"
                | ".gemini"
                | ".opencode"
                | ".vscode"
                | ".husky"
        )
    }) || matches!(
        lower.rsplit('/').next().unwrap_or(""),
        ".mcp.json" | "opencode.json" | "opencode.jsonc" | ".envrc"
    )
}

/// Validate a manifest path: relative, no `..`, no root/prefix, no NUL.
pub fn validate_rel_path(rel: &str) -> Result<PathBuf> {
    if rel.is_empty() || rel.contains('\0') || rel.len() > 4096 {
        return Err(CortexError::security("empty or invalid relative path"));
    }
    if rel.starts_with('/') || rel.starts_with('\\') || rel.contains('\\') {
        return Err(CortexError::security(format!(
            "path must be relative with '/' separators: {rel}"
        )));
    }
    let mut out = PathBuf::new();
    for comp in rel.split('/') {
        if comp.is_empty() || comp == "." {
            continue;
        }
        if comp == ".." {
            return Err(CortexError::security(format!("path contains '..': {rel}")));
        }
        if cfg!(windows)
            && let Some(reason) = crate::util::windows_component_invalid(comp)
        {
            return Err(CortexError::security(format!(
                "invalid Windows path component ({reason}): {rel}"
            )));
        }
        let mut c = Path::new(comp).components();
        match (c.next(), c.next()) {
            (Some(Component::Normal(part)), None) => out.push(part),
            _ => {
                return Err(CortexError::security(format!(
                    "invalid path component: {rel}"
                )));
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(CortexError::security("empty relative path"));
    }
    Ok(out)
}

/// True if any existing path component between `root` (exclusive) and `dest`
/// (inclusive) is a symlink. Prevents symlink-swap escapes during write/delete.
pub fn path_has_symlink(root: &Path, dest: &Path) -> bool {
    let Ok(rel) = dest.strip_prefix(root) else {
        return true;
    };
    let mut cur = root.to_path_buf();
    for comp in rel.components() {
        cur.push(comp);
        match fs::symlink_metadata(&cur) {
            Ok(meta) if meta.file_type().is_symlink() => return true,
            Ok(_) => {}
            Err(_) => break, // remaining components do not exist yet
        }
    }
    false
}
