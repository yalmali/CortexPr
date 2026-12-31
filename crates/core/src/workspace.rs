//! R13 guarded workspace tool core: ignore-aware tree/grep plus atomic,
//! policy-gated apply (create/replace/rename/delete) with a single checkpoint,
//! a deterministic preview token and a content-free `workspace_ops` journal.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::checkpoint::{
    ensure_not_data_root, ensure_safe_workspace_root, file_mode, is_agent_config,
    list_workspace_files_excluding, path_has_symlink, project_root, refuse_vcs_internal,
    validate_rel_path,
};
use crate::config::canonicalize_path;
use crate::error::{CortexError, Result};
use crate::ids::{file_hash, full_hash, new_id};
use crate::redact::{redact_secrets, sanitize_line, strip_control_chars};
use crate::settings::{glob_match, normalize_glob_pattern};
use crate::store::Store;
use crate::util::{collapse_ws, now_ms, path_to_slash, truncate_chars};

pub const WORKSPACE_TREE_DEFAULT_ENTRIES: usize = 200;
pub const WORKSPACE_TREE_MAX_ENTRIES: usize = 1000;
pub const WORKSPACE_GREP_DEFAULT_MATCHES: usize = 50;
pub const WORKSPACE_GREP_MAX_MATCHES: usize = 200;
pub const WORKSPACE_GREP_DEFAULT_MAX_FILE_BYTES: usize = 512 * 1024;
pub const WORKSPACE_GREP_MIN_FILE_BYTES: usize = 1024;
pub const WORKSPACE_GREP_MAX_FILE_BYTES: usize = 4 * 1024 * 1024;
pub const WORKSPACE_MAX_OPS: usize = 20;
pub const WORKSPACE_MAX_CREATE_BYTES: usize = 1024 * 1024;
pub const WORKSPACE_MAX_RESULT_BYTES: usize = 2 * 1024 * 1024;
const PREVIEW_CHARS: usize = 160;
const BINARY_SNIFF_BYTES: usize = 8 * 1024;

fn default_tree_max_entries() -> usize {
    WORKSPACE_TREE_DEFAULT_ENTRIES
}

fn default_grep_max_matches() -> usize {
    WORKSPACE_GREP_DEFAULT_MATCHES
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceTreeOptions {
    /// Optional workspace-relative directory prefix to restrict the listing.
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default = "default_tree_max_entries")]
    pub max_entries: usize,
}

impl Default for WorkspaceTreeOptions {
    fn default() -> Self {
        Self {
            path: None,
            max_entries: WORKSPACE_TREE_DEFAULT_ENTRIES,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceTreeEntry {
    pub path: String,
    pub bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceTreeReport {
    pub text: String,
    pub files: Vec<WorkspaceTreeEntry>,
    pub truncated: bool,
    pub total_files: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceGrepOptions {
    #[serde(default)]
    pub pattern: String,
    /// Optional workspace-relative glob filter (`*`, `?`, `**`).
    #[serde(default)]
    pub glob: Option<String>,
    #[serde(default = "default_grep_max_matches")]
    pub max_matches: usize,
    #[serde(default)]
    pub max_file_bytes: Option<usize>,
}

impl Default for WorkspaceGrepOptions {
    fn default() -> Self {
        Self {
            pattern: String::new(),
            glob: None,
            max_matches: WORKSPACE_GREP_DEFAULT_MATCHES,
            max_file_bytes: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceGrepMatch {
    pub path: String,
    pub line: usize,
    pub preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceGrepReport {
    pub text: String,
    pub matches: Vec<WorkspaceGrepMatch>,
    pub truncated: bool,
    pub files_scanned: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceOp {
    /// One of `create`, `replace`, `rename`, `delete`.
    pub action: String,
    pub path: String,
    #[serde(default)]
    pub old_text: Option<String>,
    #[serde(default)]
    pub new_text: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub new_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceOpResult {
    pub action: String,
    pub path: String,
    pub old_path: Option<String>,
    pub sha_before: Option<String>,
    pub sha_after: Option<String>,
    pub bytes_before: usize,
    pub bytes_after: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceApplyReport {
    pub text: String,
    pub preview: bool,
    pub preview_token: Option<String>,
    pub checkpoint_id: Option<String>,
    pub reindexed: bool,
    pub ops_applied: usize,
    pub ops: Vec<WorkspaceOpResult>,
}

/// Resolve the longest existing prefix of `path` and append missing
/// components, so symlinked ancestors are resolved even for new files.
pub(crate) fn resolve_with_missing(path: &Path) -> PathBuf {
    let mut existing = path.to_path_buf();
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name().map(|n| n.to_os_string()) else {
            break;
        };
        suffix.push(name);
        let Some(parent) = existing.parent() else {
            break;
        };
        if parent == existing {
            break;
        }
        existing = parent.to_path_buf();
    }
    let mut resolved = canonicalize_path(&existing).unwrap_or(existing);
    for part in suffix.into_iter().rev() {
        resolved.push(part);
    }
    resolved
}

/// Refuse workspace paths that land inside the Cortex data directory (which
/// may sit inside the workspace, e.g. `<repo>/.cortex`).
fn refuse_data_root(full: &Path, data_root: &Path) -> Result<()> {
    let resolved = resolve_with_missing(full);
    let resolved_data = resolve_with_missing(data_root);
    if full.starts_with(data_root) || resolved.starts_with(&resolved_data) {
        return Err(CortexError::security(
            "refusing to access the Cortex data directory through the workspace tool",
        ));
    }
    Ok(())
}

fn validate_abs_path(root: &Path, data_root: &Path, raw: &str) -> Result<(String, PathBuf)> {
    let rel = validate_rel_path(raw)?;
    let rel_slash = path_to_slash(&rel);
    refuse_vcs_internal(&rel_slash)?;
    let full = root.join(&rel);
    if path_has_symlink(root, &full) {
        return Err(CortexError::security(format!(
            "refusing to follow a symlinked path: {rel_slash}"
        )));
    }
    refuse_data_root(&full, data_root)?;
    Ok((rel_slash, full))
}

fn current_mode(path: &Path) -> Option<i64> {
    fs::metadata(path).ok().and_then(|m| file_mode(&m))
}

fn require_regular_file(root: &Path, rel: &str, full: &Path) -> Result<fs::Metadata> {
    if path_has_symlink(root, full) {
        return Err(CortexError::security(format!(
            "refusing to follow a symlinked path: {rel}"
        )));
    }
    match fs::symlink_metadata(full) {
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => Ok(meta),
        Ok(_) => Err(CortexError::validation(format!(
            "not a regular file: {rel}"
        ))),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            Err(CortexError::NotFound(format!("file not found: {rel}")))
        }
        Err(e) => Err(e.into()),
    }
}

fn count_nul(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(BINARY_SNIFF_BYTES)].contains(&0)
}

/// Read a workspace source file as UTF-8 text with symlink/data-root checks.
fn read_utf8_file(root: &Path, rel: &str, full: &Path) -> Result<(String, String)> {
    require_regular_file(root, rel, full)?;
    let max = WORKSPACE_MAX_RESULT_BYTES as u64;
    let bytes = crate::beneath::read(root, full, max)
        .ok_or_else(|| CortexError::validation(format!("cannot read {rel}")))?;
    if bytes.len() as u64 > max {
        return Err(CortexError::validation(format!(
            "{rel} is too large to edit here (max {max} bytes)"
        )));
    }
    let hash = full_hash(&bytes);
    let text = String::from_utf8(bytes)
        .map_err(|_| CortexError::validation(format!("file is not valid UTF-8: {rel}")))?;
    Ok((text, hash))
}

fn occurrence_lines(text: &str, needle: &str) -> (usize, Vec<usize>) {
    let mut lines = Vec::new();
    let mut count = 0usize;
    let mut start = 0usize;
    let mut line = 1usize;
    while start <= text.len() {
        let Some(pos) = text[start..].find(needle) else {
            break;
        };
        let abs = start + pos;
        line += text[start..abs].bytes().filter(|&b| b == b'\n').count();
        count += 1;
        if lines.len() < 8 {
            lines.push(line);
        }
        start = abs + needle.len();
        line += needle.bytes().filter(|&b| b == b'\n').count();
    }
    (count, lines)
}

#[derive(Debug, Clone)]
struct PlannedOp {
    action: String,
    path: String,
    old_text: Option<String>,
    new_text: Option<String>,
    content: Option<String>,
    new_path: Option<String>,
}

enum ApplyEffect {
    Create {
        rel: String,
        full: PathBuf,
        content: Vec<u8>,
    },
    Replace {
        rel: String,
        full: PathBuf,
        content: Vec<u8>,
    },
    Rename {
        old_rel: String,
        old_full: PathBuf,
        new_rel: String,
        new_full: PathBuf,
    },
    Delete {
        rel: String,
        full: PathBuf,
    },
}

fn reject_extra_fields(op: &WorkspaceOp, action: &str, idx: usize) -> Result<()> {
    let extras = match action {
        "create" => [
            op.old_text.is_some().then_some("old_text"),
            op.new_text.is_some().then_some("new_text"),
            op.new_path.is_some().then_some("new_path"),
        ],
        "replace" => [
            op.content.is_some().then_some("content"),
            op.new_path.is_some().then_some("new_path"),
            None,
        ],
        "rename" => [
            op.old_text.is_some().then_some("old_text"),
            op.new_text.is_some().then_some("new_text"),
            op.content.is_some().then_some("content"),
        ],
        "delete" => [
            op.old_text.is_some().then_some("old_text"),
            op.new_text.is_some().then_some("new_text"),
            op.content.is_some().then_some("content"),
        ],
        _ => [None, None, None],
    };
    if let Some(field) = extras.into_iter().flatten().next() {
        return Err(CortexError::validation(format!(
            "op #{idx} (action '{action}'): field '{field}' is not accepted for this action"
        )));
    }
    if action != "rename" && op.new_path.is_some() {
        return Err(CortexError::validation(format!(
            "op #{idx} (action '{action}'): field 'new_path' is not accepted for this action"
        )));
    }
    Ok(())
}

fn op_summary_line(op: &WorkspaceOpResult) -> String {
    let path = sanitize_line(&op.path).0;
    match op.action.as_str() {
        "create" => format!(
            "create {} ({}, {} B)",
            path,
            op.sha_after.as_deref().map(short_sha).unwrap_or_default(),
            op.bytes_after
        ),
        "replace" => format!(
            "replace {} ({}, {} B -> {} B)",
            path,
            op.sha_after.as_deref().map(short_sha).unwrap_or_default(),
            op.bytes_before,
            op.bytes_after
        ),
        "rename" => format!(
            "rename {} -> {} ({} B)",
            op.old_path
                .as_deref()
                .map(|p| sanitize_line(p).0)
                .unwrap_or_default(),
            path,
            op.bytes_after
        ),
        "delete" => format!("delete {} ({} B)", path, op.bytes_before),
        other => format!("{other} {path}"),
    }
}

fn sanitized_ops(results: &[WorkspaceOpResult]) -> Vec<WorkspaceOpResult> {
    results
        .iter()
        .map(|result| {
            let mut result = result.clone();
            result.path = sanitize_line(&result.path).0;
            if let Some(old_path) = &result.old_path {
                result.old_path = Some(sanitize_line(old_path).0);
            }
            result
        })
        .collect()
}

fn short_sha(sha: &str) -> String {
    sha.chars().take(8).collect()
}

fn push_field(buf: &mut Vec<u8>, bytes: &[u8]) {
    buf.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    buf.extend_from_slice(bytes);
}

impl Store {
    // ---------------------------------------------------------------------
    // Read-only tree
    // ---------------------------------------------------------------------

    pub fn workspace_tree(
        &self,
        project_id: &str,
        opts: &WorkspaceTreeOptions,
    ) -> Result<WorkspaceTreeReport> {
        let project = self.require_project(project_id)?;
        let root = project_root(&project)?;
        ensure_not_data_root(&root, &self.paths.root)?;
        ensure_safe_workspace_root(&root)?;

        let prefix = match opts.path.as_deref() {
            // `.` is the usual way to ask for the whole project.
            Some(raw) if !matches!(raw.trim(), "" | "." | "./") => {
                let (rel, full) = validate_abs_path(&root, &self.paths.root, raw)?;
                let meta = fs::symlink_metadata(&full).map_err(|_| {
                    CortexError::NotFound(format!("workspace path not found: {rel}"))
                })?;
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(CortexError::validation(format!(
                        "tree path must be a directory: {rel}"
                    )));
                }
                Some(rel)
            }
            _ => None,
        };

        let mut rel_paths: Vec<(String, PathBuf)> = Vec::new();
        for path in list_workspace_files_excluding(&root, std::slice::from_ref(&self.paths.root)) {
            let Ok(rel) = path.strip_prefix(&root) else {
                continue;
            };
            let rel_slash = path_to_slash(rel);
            if validate_rel_path(&rel_slash).is_err() {
                continue;
            }
            if let Some(prefix) = prefix.as_deref()
                && rel_slash != prefix
                && !rel_slash.starts_with(&format!("{prefix}/"))
            {
                continue;
            }
            if path_has_symlink(&root, &path) {
                continue;
            }
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => {}
                _ => continue,
            }
            rel_paths.push((rel_slash, path));
        }
        rel_paths.sort_by(|a, b| a.0.cmp(&b.0));

        let total_files = rel_paths.len();
        let limit = opts.max_entries.clamp(1, WORKSPACE_TREE_MAX_ENTRIES);
        let truncated = total_files > limit;
        let mut files = Vec::with_capacity(total_files.min(limit));
        for (rel_slash, path) in rel_paths.into_iter().take(limit) {
            let bytes = fs::symlink_metadata(&path)
                .map(|m| usize::try_from(m.len()).unwrap_or(usize::MAX))
                .unwrap_or(0);
            files.push(WorkspaceTreeEntry {
                path: sanitize_line(&rel_slash).0,
                bytes,
            });
        }

        let mut lines: Vec<String> = files
            .iter()
            .map(|f| format!("{} ({} B)", sanitize_line(&f.path).0, f.bytes))
            .collect();
        if truncated {
            lines.push(format!(
                "... truncated: showing {} of {total_files} file(s) (max_entries={limit}); narrow path or raise max_entries",
                files.len()
            ));
        } else if files.is_empty() {
            lines.push("(no files)".to_string());
        }
        let text = format!(
            "workspace tree: {} file(s) shown of {total_files}\n{}",
            files.len(),
            lines.join("\n")
        );
        Ok(WorkspaceTreeReport {
            text,
            files,
            truncated,
            total_files,
        })
    }

    // ---------------------------------------------------------------------
    // Read-only grep
    // ---------------------------------------------------------------------

    pub fn workspace_grep(
        &self,
        project_id: &str,
        opts: &WorkspaceGrepOptions,
    ) -> Result<WorkspaceGrepReport> {
        if opts.pattern.trim().is_empty() {
            return Err(CortexError::invalid("pattern must not be empty"));
        }
        let needle = opts.pattern.to_lowercase();
        let glob = match opts.glob.as_deref() {
            Some(raw) if !raw.trim().is_empty() => Some(normalize_glob_pattern(raw)?),
            Some(_) => {
                return Err(CortexError::invalid("glob must not be empty"));
            }
            None => None,
        };
        let max_matches = opts.max_matches.clamp(1, WORKSPACE_GREP_MAX_MATCHES);
        let max_file_bytes = opts
            .max_file_bytes
            .unwrap_or(WORKSPACE_GREP_DEFAULT_MAX_FILE_BYTES)
            .clamp(WORKSPACE_GREP_MIN_FILE_BYTES, WORKSPACE_GREP_MAX_FILE_BYTES);

        let project = self.require_project(project_id)?;
        let root = project_root(&project)?;
        ensure_not_data_root(&root, &self.paths.root)?;
        ensure_safe_workspace_root(&root)?;

        let mut matches: Vec<WorkspaceGrepMatch> = Vec::new();
        let mut truncated = false;
        let mut files_scanned = 0usize;
        // "No matches" must not hide a file nobody looked into.
        let mut files_skipped = 0usize;

        'files: for path in
            list_workspace_files_excluding(&root, std::slice::from_ref(&self.paths.root))
        {
            let Ok(rel) = path.strip_prefix(&root) else {
                continue;
            };
            let rel_slash = path_to_slash(rel);
            if validate_rel_path(&rel_slash).is_err() || path_has_symlink(&root, &path) {
                continue;
            }
            if let Some(pattern) = glob.as_deref()
                && !glob_match(pattern, &rel_slash)
            {
                continue;
            }
            let meta = match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => meta,
                _ => continue,
            };
            if meta.len() > max_file_bytes as u64 {
                files_skipped += 1;
                continue;
            }
            let bytes = match crate::beneath::read(&root, &path, max_file_bytes as u64) {
                Some(bytes) => bytes,
                None => {
                    files_skipped += 1;
                    continue;
                }
            };
            if bytes.len() > max_file_bytes || count_nul(&bytes) {
                files_skipped += 1;
                continue;
            }
            let Ok(text) = String::from_utf8(bytes) else {
                files_skipped += 1;
                continue;
            };
            files_scanned += 1;
            for (idx, line) in text.lines().enumerate() {
                if !line.to_lowercase().contains(&needle) {
                    continue;
                }
                if matches.len() >= max_matches {
                    truncated = true;
                    break 'files;
                }
                let cleaned = strip_control_chars(line);
                let collapsed = collapse_ws(&cleaned);
                let (redacted, _) = redact_secrets(&collapsed);
                let preview = truncate_chars(&redacted, PREVIEW_CHARS);
                matches.push(WorkspaceGrepMatch {
                    path: sanitize_line(&rel_slash).0,
                    line: idx + 1,
                    preview,
                });
            }
        }

        let mut lines: Vec<String> = matches
            .iter()
            .map(|m| format!("{}:{}: {}", sanitize_line(&m.path).0, m.line, m.preview))
            .collect();
        if truncated {
            lines.push(format!(
                "... truncated: showing first {} match(es) (max_matches={max_matches}); narrow glob or raise max_matches",
                matches.len()
            ));
        }
        if matches.is_empty() && !truncated {
            lines.push("(no matches)".to_string());
        }
        let text = format!(
            "workspace grep: {} match(es) in {} scanned file(s){}{}",
            matches.len(),
            files_scanned,
            match files_skipped {
                0 => String::new(),
                n => format!(", {n} skipped (too large or not text)"),
            },
            if truncated { ", truncated" } else { "" }
        ) + "\n"
            + &lines.join("\n");
        Ok(WorkspaceGrepReport {
            text,
            matches,
            truncated,
            files_scanned,
        })
    }

    // ---------------------------------------------------------------------
    // Guarded apply
    // ---------------------------------------------------------------------

    /// Validate and apply workspace operations atomically (all-or-nothing as
    /// far as validation is concerned). Preview validates against the current
    /// workspace and returns a deterministic token without touching files or
    /// the database. Apply creates exactly one checkpoint first, journals
    /// metadata-only rows into `workspace_ops`, and refreshes the code index
    /// when enabled.
    pub fn workspace_apply(
        &self,
        project_id: &str,
        ops: &[WorkspaceOp],
        preview: bool,
        preview_token: Option<&str>,
    ) -> Result<WorkspaceApplyReport> {
        if ops.is_empty() {
            return Err(CortexError::invalid("ops must not be empty"));
        }
        if ops.len() > WORKSPACE_MAX_OPS {
            return Err(CortexError::invalid(format!(
                "at most {WORKSPACE_MAX_OPS} workspace ops per call"
            )));
        }
        let project = self.require_project(project_id)?;
        let root = project_root(&project)?;
        ensure_not_data_root(&root, &self.paths.root)?;
        ensure_safe_workspace_root(&root)?;
        let data_root = &self.paths.root;

        // 1) Validate closed actions/fields and normalize paths.
        let mut planned: Vec<PlannedOp> = Vec::with_capacity(ops.len());
        let mut touched: HashSet<String> = HashSet::new();
        for (idx, op) in ops.iter().enumerate() {
            let action = op.action.trim();
            if !matches!(action, "create" | "replace" | "rename" | "delete") {
                return Err(CortexError::validation(format!(
                    "op #{idx}: unknown action '{}'; expected create, replace, rename or delete",
                    op.action
                )));
            }
            reject_extra_fields(op, action, idx)?;
            let (path, _) = validate_abs_path(&root, data_root, &op.path)
                .map_err(|e| prefix_op_error(idx, action, e))?;
            if !touched.insert(path.clone()) {
                return Err(CortexError::validation(format!(
                    "op #{idx}: duplicate path '{path}' in batch"
                )));
            }
            let (content, old_text, new_text, new_path) = match action {
                "create" => {
                    let Some(content) = op.content.clone() else {
                        return Err(CortexError::validation(format!(
                            "op #{idx} (create {path}): content is required"
                        )));
                    };
                    if content.len() > WORKSPACE_MAX_CREATE_BYTES {
                        return Err(CortexError::validation(format!(
                            "op #{idx} (create {path}): content too large ({} bytes; max {WORKSPACE_MAX_CREATE_BYTES} bytes)",
                            content.len()
                        )));
                    }
                    (Some(content), None, None, None)
                }
                "replace" => {
                    let Some(old_text) = op.old_text.clone() else {
                        return Err(CortexError::validation(format!(
                            "op #{idx} (replace {path}): old_text is required"
                        )));
                    };
                    if old_text.is_empty() {
                        return Err(CortexError::validation(format!(
                            "op #{idx} (replace {path}): old_text must not be empty"
                        )));
                    }
                    let Some(new_text) = op.new_text.clone() else {
                        return Err(CortexError::validation(format!(
                            "op #{idx} (replace {path}): new_text is required"
                        )));
                    };
                    (None, Some(old_text), Some(new_text), None)
                }
                "rename" => {
                    let Some(raw_new) = op.new_path.as_deref() else {
                        return Err(CortexError::validation(format!(
                            "op #{idx} (rename {path}): new_path is required"
                        )));
                    };
                    let (dest, _) = validate_abs_path(&root, data_root, raw_new)
                        .map_err(|e| prefix_op_error(idx, action, e))?;
                    if dest == path {
                        return Err(CortexError::validation(format!(
                            "op #{idx} (rename {path}): new_path must differ from path"
                        )));
                    }
                    if !touched.insert(dest.clone()) {
                        return Err(CortexError::validation(format!(
                            "op #{idx}: duplicate path '{dest}' in batch"
                        )));
                    }
                    (None, None, None, Some(dest))
                }
                "delete" => (None, None, None, None),
                _ => unreachable!(),
            };
            planned.push(PlannedOp {
                action: action.to_string(),
                path,
                old_text,
                new_text,
                content,
                new_path,
            });
        }

        // 2) Policy gates: every touched path (rename old+new, delete old).
        for p in &planned {
            if !self.policy_path_allowed(&p.path) {
                return Err(CortexError::validation(format!(
                    "path '{}' is not allowed by setting policy.write_globs",
                    p.path
                )));
            }
            if let Some(dest) = p.new_path.as_deref()
                && !self.policy_path_allowed(dest)
            {
                return Err(CortexError::validation(format!(
                    "path '{dest}' is not allowed by setting policy.write_globs"
                )));
            }
        }

        // 3) Snapshot current state of every touched path for the preview token.
        let mut current_state: BTreeMap<String, String> = BTreeMap::new();
        for p in &planned {
            let mut record = |rel: &str| {
                let full = root.join(rel);
                let state = match fs::symlink_metadata(&full) {
                    Ok(meta)
                        if meta.is_file()
                            && !meta.file_type().is_symlink()
                            && !path_has_symlink(&root, &full) =>
                    {
                        file_hash(&full).unwrap_or_else(|_| "unreadable".to_string())
                    }
                    Ok(_) => "other".to_string(),
                    Err(_) => "absent".to_string(),
                };
                current_state.insert(rel.to_string(), state);
            };
            record(&p.path);
            if let Some(dest) = p.new_path.as_deref() {
                record(dest);
            }
        }

        // 4) Simulate all ops in memory against the current disk state.
        let mut results: Vec<WorkspaceOpResult> = Vec::with_capacity(planned.len());
        let mut effects: Vec<ApplyEffect> = Vec::with_capacity(planned.len());
        for (idx, op) in planned.iter().enumerate() {
            let full = root.join(&op.path);
            match op.action.as_str() {
                "create" => {
                    match fs::symlink_metadata(&full) {
                        Ok(_) => {
                            return Err(CortexError::validation(format!(
                                "op #{idx} (create {}): target already exists",
                                op.path
                            )));
                        }
                        Err(e) if e.kind() == ErrorKind::NotFound => {}
                        Err(e) => return Err(e.into()),
                    }
                    let content = op.content.clone().unwrap_or_default();
                    let bytes = content.as_bytes().to_vec();
                    results.push(WorkspaceOpResult {
                        action: "create".to_string(),
                        path: op.path.clone(),
                        old_path: None,
                        sha_before: None,
                        sha_after: Some(full_hash(&bytes)),
                        bytes_before: 0,
                        bytes_after: bytes.len(),
                    });
                    effects.push(ApplyEffect::Create {
                        rel: op.path.clone(),
                        full,
                        content: bytes,
                    });
                }
                "replace" => {
                    let (text, sha) = read_utf8_file(&root, &op.path, &full)
                        .map_err(|e| prefix_op_error(idx, "replace", e))?;
                    let old_text = op.old_text.as_deref().unwrap_or_default();
                    let new_text = op.new_text.as_deref().unwrap_or_default();
                    let (count, hit_lines) = occurrence_lines(&text, old_text);
                    if count != 1 {
                        let line_hint = if hit_lines.is_empty() {
                            String::new()
                        } else {
                            let mut lines: Vec<String> =
                                hit_lines.iter().map(|l| l.to_string()).collect();
                            if count > lines.len() {
                                lines.push("...".to_string());
                            }
                            format!(" at lines {}", lines.join(", "))
                        };
                        return Err(CortexError::validation(format!(
                            "op #{idx} (replace {}): old_text must occur exactly once (found {count} occurrence(s){line_hint})",
                            op.path
                        )));
                    }
                    let next = text.replacen(old_text, new_text, 1);
                    if next.len() > WORKSPACE_MAX_RESULT_BYTES {
                        return Err(CortexError::validation(format!(
                            "op #{idx} (replace {}): resulting file too large ({} bytes; max {WORKSPACE_MAX_RESULT_BYTES} bytes)",
                            op.path,
                            next.len()
                        )));
                    }
                    let next_bytes = next.as_bytes().to_vec();
                    results.push(WorkspaceOpResult {
                        action: "replace".to_string(),
                        path: op.path.clone(),
                        old_path: None,
                        sha_before: Some(sha),
                        sha_after: Some(full_hash(&next_bytes)),
                        bytes_before: text.len(),
                        bytes_after: next_bytes.len(),
                    });
                    effects.push(ApplyEffect::Replace {
                        rel: op.path.clone(),
                        full,
                        content: next_bytes,
                    });
                }
                "rename" => {
                    let dest_rel = op.new_path.clone().unwrap_or_default();
                    let dest_full = root.join(&dest_rel);
                    let meta = require_regular_file(&root, &op.path, &full)
                        .map_err(|e| prefix_op_error(idx, "rename", e))?;
                    match fs::symlink_metadata(&dest_full) {
                        Ok(_) => {
                            return Err(CortexError::validation(format!(
                                "op #{idx} (rename {} -> {dest_rel}): destination already exists",
                                op.path
                            )));
                        }
                        Err(e) if e.kind() == ErrorKind::NotFound => {}
                        Err(e) => return Err(e.into()),
                    }
                    let sha = file_hash(&full)?;
                    let size = usize::try_from(meta.len()).unwrap_or(usize::MAX);
                    results.push(WorkspaceOpResult {
                        action: "rename".to_string(),
                        path: dest_rel.clone(),
                        old_path: Some(op.path.clone()),
                        sha_before: Some(sha.clone()),
                        sha_after: Some(sha),
                        bytes_before: size,
                        bytes_after: size,
                    });
                    effects.push(ApplyEffect::Rename {
                        old_rel: op.path.clone(),
                        old_full: full,
                        new_rel: dest_rel,
                        new_full: dest_full,
                    });
                }
                "delete" => {
                    let meta = require_regular_file(&root, &op.path, &full)
                        .map_err(|e| prefix_op_error(idx, "delete", e))?;
                    let sha = file_hash(&full)?;
                    let size = usize::try_from(meta.len()).unwrap_or(usize::MAX);
                    results.push(WorkspaceOpResult {
                        action: "delete".to_string(),
                        path: op.path.clone(),
                        old_path: None,
                        sha_before: Some(sha),
                        sha_after: None,
                        bytes_before: size,
                        bytes_after: 0,
                    });
                    effects.push(ApplyEffect::Delete {
                        rel: op.path.clone(),
                        full,
                    });
                }
                _ => unreachable!(),
            }
        }

        // 5) Deterministic preview token: project id + canonical ops + current
        // relevant file shas (no DB state involved).
        let mut token_payload: Vec<u8> = Vec::new();
        push_field(&mut token_payload, b"cortex-workspace-apply-preview-v1");
        push_field(&mut token_payload, project_id.as_bytes());
        for op in &planned {
            push_field(&mut token_payload, op.action.as_bytes());
            push_field(&mut token_payload, op.path.as_bytes());
            match op.action.as_str() {
                "create" => {
                    push_field(
                        &mut token_payload,
                        op.content.as_deref().unwrap_or("").as_bytes(),
                    );
                }
                "replace" => {
                    push_field(
                        &mut token_payload,
                        op.old_text.as_deref().unwrap_or("").as_bytes(),
                    );
                    push_field(
                        &mut token_payload,
                        op.new_text.as_deref().unwrap_or("").as_bytes(),
                    );
                }
                "rename" => {
                    push_field(
                        &mut token_payload,
                        op.new_path.as_deref().unwrap_or("").as_bytes(),
                    );
                }
                _ => {}
            }
        }
        for (rel, state) in &current_state {
            push_field(&mut token_payload, rel.as_bytes());
            push_field(&mut token_payload, state.as_bytes());
        }
        let token = full_hash(&token_payload);

        if preview {
            let mut lines = vec![format!(
                "preview only — no files changed; {} op(s) validated.",
                results.len()
            )];
            for r in &results {
                lines.push(op_summary_line(r));
            }
            lines.push(format!(
                "re-run with preview=false and preview_token={token}"
            ));
            return Ok(WorkspaceApplyReport {
                text: lines.join("\n"),
                preview: true,
                preview_token: Some(token),
                checkpoint_id: None,
                reindexed: false,
                ops_applied: 0,
                ops: sanitized_ops(&results),
            });
        }

        // 6) Preview gate before any mutation/checkpoint. A supplied token is
        // always checked; the policy and agent config files make it mandatory.
        match preview_token.map(str::trim).filter(|s| !s.is_empty()) {
            Some(provided) if provided != token => {
                return Err(CortexError::validation(
                    "preview token mismatch (ops or files changed); run workspace action=apply preview=true first",
                ));
            }
            Some(_) => {}
            None if self.policy_require_preview() => {
                return Err(CortexError::validation(
                    "setting policy.require_preview requires a preview token; run workspace action=apply preview=true first",
                ));
            }
            None => {
                if let Some(path) = current_state.keys().find(|rel| is_agent_config(rel)) {
                    return Err(CortexError::validation(format!(
                        "'{path}' can make an agent or editor run commands and requires a preview token; run workspace action=apply preview=true first"
                    )));
                }
            }
        }

        // 7) Exactly one checkpoint before touching disk. Every touched file
        // is captured, even git-ignored or large ones.
        let touched_paths: Vec<String> = current_state.keys().cloned().collect();
        let cp = self
            .create_checkpoint_for(
                project_id,
                Some("workspace apply"),
                "workspace",
                &touched_paths,
            )
            .map_err(|e| {
                CortexError::validation(format!(
                    "workspace checkpoint failed; refusing to apply workspace ops ({e})"
                ))
            })?;
        let checkpoint_id = cp.id.clone();

        // Folders the operations will have to make, outermost first.
        let mut new_dirs: Vec<PathBuf> = touched_paths
            .iter()
            .flat_map(|rel| Path::new(rel).ancestors().skip(1))
            .filter(|dir| !dir.as_os_str().is_empty())
            .map(|dir| root.join(dir))
            .filter(|dir| !dir.exists())
            .collect();
        new_dirs.sort();
        new_dirs.dedup();

        // 8) Apply filesystem mutations with symlink checks at every step.
        for (idx, effect) in effects.iter().enumerate() {
            let outcome: Result<()> = (|| match effect {
                ApplyEffect::Create { rel, full, content } => {
                    if path_has_symlink(&root, full) {
                        return Err(CortexError::security(format!(
                            "refusing to write through a symlink: {rel}"
                        )));
                    }
                    match fs::symlink_metadata(full) {
                        Ok(_) => {
                            return Err(CortexError::validation(format!(
                                "target appeared during apply: {rel}"
                            )));
                        }
                        Err(e) if e.kind() == ErrorKind::NotFound => {}
                        Err(e) => return Err(e.into()),
                    }
                    if path_has_symlink(&root, full) {
                        return Err(CortexError::security(format!(
                            "refusing to write through a symlink: {rel}"
                        )));
                    }
                    crate::beneath::replace(&root, full, content, Some(0o644))
                }
                ApplyEffect::Replace { rel, full, content } => {
                    let (_, now) = read_utf8_file(&root, rel, full)?;
                    if results.get(idx).and_then(|r| r.sha_before.as_ref()) != Some(&now) {
                        return Err(CortexError::validation(format!(
                            "{} changed while the edit was prepared; read it again",
                            crate::redact::sanitize_line(rel).0
                        )));
                    }
                    if path_has_symlink(&root, full) {
                        return Err(CortexError::security(format!(
                            "refusing to write through a symlink: {rel}"
                        )));
                    }
                    let mode = current_mode(full);
                    crate::beneath::replace(&root, full, content, mode)
                }
                ApplyEffect::Rename {
                    old_rel,
                    old_full,
                    new_rel,
                    new_full,
                } => {
                    require_regular_file(&root, old_rel, old_full)?;
                    let now = file_hash(old_full)?;
                    if results.get(idx).and_then(|r| r.sha_before.as_ref()) != Some(&now) {
                        return Err(CortexError::validation(format!(
                            "{} changed while the edit was prepared; read it again",
                            crate::redact::sanitize_line(old_rel).0
                        )));
                    }
                    if path_has_symlink(&root, new_full) {
                        return Err(CortexError::security(format!(
                            "refusing to rename through a symlink: {new_rel}"
                        )));
                    }
                    match fs::symlink_metadata(new_full) {
                        Ok(_) => {
                            return Err(CortexError::validation(format!(
                                "rename destination appeared during apply: {new_rel}"
                            )));
                        }
                        Err(e) if e.kind() == ErrorKind::NotFound => {}
                        Err(e) => return Err(e.into()),
                    }
                    if path_has_symlink(&root, new_full) {
                        return Err(CortexError::security(format!(
                            "refusing to rename through a symlink: {new_rel}"
                        )));
                    }
                    if fs::symlink_metadata(new_full).is_ok() {
                        return Err(CortexError::validation(format!(
                            "rename destination appeared during apply: {new_rel}"
                        )));
                    }
                    crate::beneath::rename(&root, old_full, new_full)?;
                    Ok(())
                }
                ApplyEffect::Delete { rel, full } => {
                    require_regular_file(&root, rel, full)?;
                    let now = file_hash(full)?;
                    if results.get(idx).and_then(|r| r.sha_before.as_ref()) != Some(&now) {
                        return Err(CortexError::validation(format!(
                            "{} changed while the edit was prepared; read it again",
                            crate::redact::sanitize_line(rel).0
                        )));
                    }
                    crate::beneath::remove(&root, full)?;
                    Ok(())
                }
            })();
            if let Err(e) = outcome {
                let action = results.get(idx).map(|r| r.action.as_str()).unwrap_or("op");
                let path = results.get(idx).map(|r| r.path.as_str()).unwrap_or("");
                let cause = format!("op #{idx} ({action} {path}): {e}");
                return Err(self.fail_workspace_apply(
                    project_id,
                    &checkpoint_id,
                    &new_dirs,
                    cause,
                ));
            }
        }

        // 9) Journal metadata-only rows in one transaction. Never store content.
        let journal_result: Result<()> = (|| {
            let tx = self.conn.unchecked_transaction()?;
            {
                let mut stmt = tx.prepare(
                    "INSERT INTO workspace_ops(id, project_id, checkpoint_id, path, action, old_path, sha_before, sha_after, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                )?;
                let created_at = now_ms();
                for r in &results {
                    let id = new_id("wop")?;
                    stmt.execute(params![
                        id,
                        project_id,
                        checkpoint_id,
                        r.path,
                        r.action,
                        r.old_path,
                        r.sha_before,
                        r.sha_after,
                        created_at
                    ])?;
                }
            }
            tx.commit()?;
            Ok(())
        })();
        if let Err(e) = journal_result {
            return Err(self.fail_workspace_apply(
                project_id,
                &checkpoint_id,
                &new_dirs,
                format!("workspace_ops journal write failed: {e}"),
            ));
        }

        // 10) Refresh the code index when enabled; index failure never rolls back
        // successful file changes.
        let mut reindexed = false;
        let mut index_warning: Option<String> = None;
        if self.setting_bool("code.enabled") && self.setting_bool("code.auto_index") {
            match self.index_code(project_id) {
                Ok(_) => reindexed = true,
                Err(e) => index_warning = Some(e.to_string()),
            }
        }

        let mut lines = vec![format!(
            "workspace apply: {} op(s) applied; checkpoint {checkpoint_id} (use checkpoint rollback with checkpoint_id={checkpoint_id} to restore)",
            results.len()
        )];
        for r in &results {
            lines.push(op_summary_line(r));
        }
        match (reindexed, index_warning) {
            (true, _) => lines.push("reindexed: true".to_string()),
            (false, Some(warn)) => {
                lines.push(format!("reindexed: false (warning: {warn})"));
            }
            (false, None) => lines.push("reindexed: false".to_string()),
        }

        Ok(WorkspaceApplyReport {
            text: lines.join("\n"),
            preview: false,
            preview_token: None,
            checkpoint_id: Some(checkpoint_id),
            reindexed,
            ops_applied: results.len(),
            ops: sanitized_ops(&results),
        })
    }

    fn fail_workspace_apply(
        &self,
        project_id: &str,
        checkpoint_id: &str,
        new_dirs: &[PathBuf],
        cause: String,
    ) -> CortexError {
        let rollback = self.rollback_checkpoint(project_id, checkpoint_id, true);
        for dir in new_dirs.iter().rev() {
            // Only an empty folder can be removed this way.
            let _ = fs::remove_dir(dir);
        }
        let summary = match rollback {
            Ok(o) => format!(
                "rollback {} (restored {}, removed {}, recovery checkpoint {})",
                o.status.as_str(),
                o.restored_count,
                o.removed_created_count,
                o.recovery_checkpoint_id
            ),
            Err(e) => format!("rollback failed: {e}"),
        };
        CortexError::validation(format!(
            "workspace apply failed: {cause}; checkpoint {checkpoint_id} {summary}"
        ))
    }
}

fn prefix_op_error(idx: usize, action: &str, err: CortexError) -> CortexError {
    match err {
        CortexError::Security(msg) => CortexError::security(format!("op #{idx} ({action}): {msg}")),
        CortexError::Validation(msg) => {
            CortexError::validation(format!("op #{idx} ({action}): {msg}"))
        }
        CortexError::NotFound(msg) => CortexError::NotFound(format!("op #{idx} ({action}): {msg}")),
        other => other,
    }
}
