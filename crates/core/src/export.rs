//! One-way Markdown export for Obsidian: one file per memory plus an index,
//! byte-identical for the same data, with a marker that lets a later export
//! replace or remove only the files it wrote itself.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::checkpoint::project_root;
use crate::error::{CortexError, Result};
use crate::model::{Node, NodeKind, Project, tags_mark_secret};
use crate::store::Store;
use crate::util::{iso_from_ms, windows_component_invalid};

/// Marker file written last in the export directory. It records the exact
/// file names the exporter owns; other files in the directory are left alone.
pub const EXPORT_MARKER: &str = ".cortex-export.json";
const MARKER_KIND: &str = "cortex-markdown-export";
const MARKER_VERSION: u32 = 1;
const MAX_MARKER_BYTES: u64 = 4 * 1024 * 1024;
const INDEX_FILE: &str = "index.md";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkdownExportReport {
    pub dir: String,
    pub written: usize,
    pub skipped: usize,
    pub skipped_secret: usize,
    pub skipped_pending_review: usize,
    pub skipped_rejected: usize,
    pub text: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct ExportMarker {
    kind: String,
    version: u32,
    project_id: String,
    files: Vec<String>,
}

fn worktree_root(project_root: &Path) -> PathBuf {
    let hooks = crate::hooks::empty_git_hooks_path();
    let mut cmd = crate::hygiene::git_command(project_root, &hooks);
    cmd.args(["rev-parse", "--show-toplevel"]);
    match cmd.output() {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if text.is_empty() {
                return project_root.to_path_buf();
            }
            let path = PathBuf::from(text);
            let path = crate::config::canonicalize_path(&path).unwrap_or(path);
            // `core.worktree` in the repository's own config can name any folder.
            if project_root.starts_with(&path) && path.parent().is_some() {
                path
            } else {
                project_root.to_path_buf()
            }
        }
        _ => project_root.to_path_buf(),
    }
}

fn absolute_lexical(path: &Path) -> Result<PathBuf> {
    let raw = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut out = PathBuf::new();
    for comp in raw.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        return Err(CortexError::invalid("export directory must not be empty"));
    }
    Ok(out)
}

/// Validate the target path itself and resolve its parent chain for the
/// work-tree containment check. A missing final directory is allowed; a
/// symlink or non-directory at the target is refused.
fn resolve_export_path(abs: &Path) -> Result<PathBuf> {
    if let Ok(meta) = fs::symlink_metadata(abs) {
        if meta.file_type().is_symlink() {
            return Err(CortexError::security(format!(
                "export directory must not be a symlink: {}",
                abs.display()
            )));
        }
        if !meta.is_dir() {
            return Err(CortexError::validation(format!(
                "export path is not a directory: {}",
                abs.display()
            )));
        }
        return Ok(crate::config::canonicalize_path(abs).unwrap_or_else(|_| abs.to_path_buf()));
    }
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = abs.to_path_buf();
    loop {
        match fs::symlink_metadata(&cur) {
            Ok(_) => {
                let mut resolved =
                    crate::config::canonicalize_path(&cur).unwrap_or_else(|_| cur.clone());
                for part in suffix.iter().rev() {
                    resolved.push(part);
                }
                return Ok(resolved);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let Some(name) = cur.file_name().map(|n| n.to_os_string()) else {
                    return Ok(abs.to_path_buf());
                };
                suffix.push(name);
                if !cur.pop() {
                    return Ok(abs.to_path_buf());
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
}

fn validate_marker_file(name: &str) -> Result<()> {
    if name.is_empty()
        || name == EXPORT_MARKER
        || name == "."
        || name == ".."
        || name.contains(['/', '\\', '\0'])
        || Path::new(name).components().count() != 1
        || windows_component_invalid(name).is_some()
    {
        return Err(CortexError::security(format!(
            "export marker lists an unsafe file name: {}",
            crate::redact::sanitize_line(name).0
        )));
    }
    Ok(())
}

fn read_marker(out: &Path) -> Result<Option<ExportMarker>> {
    let path = out.join(EXPORT_MARKER);
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(CortexError::security("export marker must not be a symlink"));
            }
            if !meta.is_file() {
                return Err(CortexError::validation(
                    "export marker is not a regular file",
                ));
            }
            if meta.len() > MAX_MARKER_BYTES {
                return Err(CortexError::validation("export marker is too large"));
            }
        }
    }
    let text = fs::read_to_string(&path)?;
    let marker: ExportMarker = serde_json::from_str(&text).map_err(|_| {
        CortexError::validation("export marker is invalid; choose a new or empty directory")
    })?;
    if marker.kind != MARKER_KIND
        || marker.version != MARKER_VERSION
        || marker.project_id.is_empty()
    {
        return Err(CortexError::validation(
            "export marker is not from this exporter; choose a new or empty directory",
        ));
    }
    for name in &marker.files {
        validate_marker_file(name)?;
    }
    Ok(Some(marker))
}

fn safe_slug(title: &str) -> String {
    let mut slug = String::new();
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.len() >= 48 {
            break;
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "memory".to_string()
    } else {
        slug.to_string()
    }
}

fn file_stem(node: &Node) -> String {
    let mut id: String = node
        .id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .collect();
    if id.is_empty() {
        let hash: String = node.content_hash.chars().take(8).collect();
        id = if hash.is_empty() {
            "node".to_string()
        } else {
            format!("h{hash}")
        };
    }
    let stem = format!("{}-{id}", safe_slug(&node.title));
    if windows_component_invalid(&format!("{stem}.md")).is_some() {
        format!("memory-{id}")
    } else {
        stem
    }
}

fn json_string(value: &str) -> Result<String> {
    Ok(serde_json::to_string(value)?)
}

fn render_memory(node: &Node, links: &BTreeSet<(String, String)>) -> Result<Vec<u8>> {
    let mut tags = node.tags.clone();
    tags.sort();
    tags.dedup();
    let file = match node.file_path.as_deref() {
        Some(path) => json_string(path)?,
        None => "null".to_string(),
    };
    let mut out = String::new();
    out.push_str("---\n");
    out.push_str(&format!("id: {}\n", json_string(&node.id)?));
    out.push_str(&format!("title: {}\n", json_string(&node.title)?));
    out.push_str(&format!("kind: {}\n", json_string(node.kind.as_str())?));
    out.push_str(&format!("status: {}\n", json_string(&node.status)?));
    out.push_str(&format!("tags: {}\n", serde_json::to_string(&tags)?));
    out.push_str(&format!("file: {file}\n"));
    out.push_str(&format!("created: {}\n", iso_from_ms(node.created_at)));
    out.push_str(&format!("updated: {}\n", iso_from_ms(node.updated_at)));
    out.push_str("---\n\n");
    out.push_str(&format!("# {}\n\n", node.title.trim()));
    let content = node.content.trim();
    if !content.is_empty() {
        out.push_str(content);
        out.push('\n');
    }
    if !links.is_empty() {
        out.push_str("\n## Related\n\n");
        for (relation, stem) in links {
            out.push_str(&format!("- {relation}: [[{stem}]]\n"));
        }
    }
    Ok(out.into_bytes())
}

fn render_index(project: &Project, included: &[(Node, String)]) -> Vec<u8> {
    let project_name = crate::redact::sanitize_line(&project.name).0;
    let mut out = format!(
        "# Cortex export: {project_name}\n\n{} memories\n",
        included.len()
    );
    for kind in NodeKind::ALL {
        let mut group: Vec<usize> = included
            .iter()
            .enumerate()
            .filter(|(_, (node, _))| node.kind == kind)
            .map(|(idx, _)| idx)
            .collect();
        if group.is_empty() {
            continue;
        }
        group.sort_by(|&a, &b| {
            let (node_a, _) = &included[a];
            let (node_b, _) = &included[b];
            node_a
                .title
                .to_lowercase()
                .cmp(&node_b.title.to_lowercase())
                .then_with(|| node_a.id.cmp(&node_b.id))
        });
        out.push_str(&format!("\n## {}\n\n", kind.as_str()));
        for idx in group {
            let (node, stem) = &included[idx];
            let title = crate::redact::sanitize_line(&node.title).0;
            out.push_str(&format!("- [[{stem}]] — {title} ({})\n", node.status));
        }
    }
    out.into_bytes()
}

impl Store {
    /// Export one project's approved, non-secret memories as Obsidian-friendly
    /// Markdown files plus `index.md`. Refuses symlink or in-repo destinations
    /// and never touches files the previous export marker does not own.
    pub fn export_markdown(&self, project_id: &str, out: &Path) -> Result<MarkdownExportReport> {
        let project = self.require_project(project_id)?;
        let root = project_root(&project)?;
        let abs = absolute_lexical(out)?;
        let resolved = resolve_export_path(&abs)?;
        let tree = worktree_root(&root);
        for worktree in [&root, &tree] {
            if resolved == *worktree || resolved.starts_with(worktree) {
                return Err(CortexError::security(format!(
                    "export directory must be outside the repository work tree: {}",
                    abs.display()
                )));
            }
        }

        let exists = match fs::symlink_metadata(&abs) {
            Ok(meta) if meta.is_dir() => true,
            Ok(_) => {
                return Err(CortexError::validation(format!(
                    "export path is not a directory: {}",
                    abs.display()
                )));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => return Err(e.into()),
        };
        let old_marker = if exists {
            let non_empty = fs::read_dir(&abs)?.next().transpose()?.is_some();
            if non_empty {
                match read_marker(&abs)? {
                    Some(marker) => {
                        if marker.project_id != project.id {
                            return Err(CortexError::validation(
                                "export directory holds an export of another project; choose a new or empty directory",
                            ));
                        }
                        Some(marker)
                    }
                    None => {
                        return Err(CortexError::validation(
                            "export directory is not empty and has no Cortex export marker; choose a new or empty directory",
                        ));
                    }
                }
            } else {
                None
            }
        } else {
            None
        };

        let mut included: Vec<Node> = Vec::new();
        let mut skipped_secret = 0usize;
        let mut skipped_pending_review = 0usize;
        let mut skipped_rejected = 0usize;
        for node in self.all_nodes(project_id)? {
            if tags_mark_secret(&node.tags) {
                skipped_secret += 1;
                continue;
            }
            let state = self.review_state(project_id, &node.id)?;
            if state == "pending" {
                skipped_pending_review += 1;
                continue;
            }
            if state == "rejected" || node.status == "rejected" {
                skipped_rejected += 1;
                continue;
            }
            included.push(node);
        }
        included.sort_by(|a, b| a.id.cmp(&b.id));

        let mut used: BTreeSet<String> = BTreeSet::new();
        let mut stems: BTreeMap<String, String> = BTreeMap::new();
        let mut ordered: Vec<(Node, String)> = Vec::with_capacity(included.len());
        for node in included {
            let base = file_stem(&node);
            let mut stem = base.clone();
            let mut n = 2;
            while !used.insert(stem.clone()) {
                stem = format!("{base}-{n}");
                n += 1;
            }
            stems.insert(node.id.clone(), stem.clone());
            ordered.push((node, stem));
        }

        let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for (node, stem) in &ordered {
            let mut links: BTreeSet<(String, String)> = BTreeSet::new();
            for edge in self.node_edges(project_id, &node.id)? {
                let other = if edge.from_id == node.id {
                    &edge.to_id
                } else if edge.to_id == node.id {
                    &edge.from_id
                } else {
                    continue;
                };
                if let Some(other_stem) = stems.get(other) {
                    links.insert((edge.relation.clone(), other_stem.clone()));
                }
            }
            files.insert(format!("{stem}.md"), render_memory(node, &links)?);
        }
        if files.contains_key(INDEX_FILE) {
            return Err(CortexError::validation(
                "export produced a memory named index.md; choose a different title",
            ));
        }
        files.insert(INDEX_FILE.to_string(), render_index(&project, &ordered));

        let old_files: BTreeSet<String> = old_marker
            .as_ref()
            .map(|m| m.files.iter().cloned().collect())
            .unwrap_or_default();
        for name in files.keys() {
            let target = abs.join(name);
            match fs::symlink_metadata(&target) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        return Err(CortexError::security(format!(
                            "refusing to replace symlinked export file: {name}"
                        )));
                    }
                    if !meta.is_file() {
                        return Err(CortexError::validation(format!(
                            "export target is not a regular file: {name}"
                        )));
                    }
                    if !old_files.contains(name) {
                        return Err(CortexError::validation(format!(
                            "refusing to overwrite file not listed in the previous export marker: {name}"
                        )));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }

        let new_files: BTreeSet<String> = files.keys().cloned().collect();
        let write_marker = |names: Vec<String>| -> Result<()> {
            let marker = ExportMarker {
                kind: MARKER_KIND.to_string(),
                version: MARKER_VERSION,
                project_id: project.id.clone(),
                files: names,
            };
            let text = format!("{}\n", serde_json::to_string_pretty(&marker)?);
            crate::config::atomic_replace(&abs.join(EXPORT_MARKER), text.as_bytes(), None)?;
            Ok(())
        };
        fs::create_dir_all(&abs)?;
        // Claim the names first: an export that stops halfway can be repeated.
        write_marker(old_files.union(&new_files).cloned().collect())?;
        for (name, bytes) in &files {
            if let Err(e) = crate::config::atomic_replace(&abs.join(name), bytes, None) {
                // Give back the names that were not written: a file of the user
                // may get one of them before the next export.
                let written = |n: &String| fs::symlink_metadata(abs.join(n)).is_ok();
                let _ = write_marker(
                    old_files
                        .union(&new_files)
                        .filter(|n| written(n))
                        .cloned()
                        .collect(),
                );
                return Err(e);
            }
        }
        for old in old_files.difference(&new_files) {
            let target = abs.join(old);
            match fs::symlink_metadata(&target) {
                Ok(meta) if meta.is_file() || meta.file_type().is_symlink() => {
                    fs::remove_file(&target)?;
                }
                Ok(_) => {
                    return Err(CortexError::validation(format!(
                        "previous export file is not a regular file: {old}"
                    )));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }

        write_marker(new_files.into_iter().collect())?;

        let written = ordered.len();
        let skipped = skipped_secret + skipped_pending_review + skipped_rejected;
        let text = format!(
            "exported {written} memories + index.md to {}\nskipped: {skipped} total ({skipped_secret} secret, {skipped_pending_review} pending review, {skipped_rejected} rejected)",
            abs.display()
        );
        Ok(MarkdownExportReport {
            dir: abs.to_string_lossy().to_string(),
            written,
            skipped,
            skipped_secret,
            skipped_pending_review,
            skipped_rejected,
            text,
        })
    }
}
