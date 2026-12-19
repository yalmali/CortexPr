use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::checkpoint::{
    ensure_not_data_root, list_workspace_files_excluding, path_has_symlink, project_root,
};
use crate::error::{CortexError, Result};
use crate::redact::{redact_secrets, redacted_preview};
use crate::store::Store;
use crate::util::{now_ms, path_to_slash, truncate_chars};

const MAX_ISSUES: usize = 200;
const MAX_SCAN_FILES: usize = 20_000;
const MAX_SECRET_SCAN_FILES: usize = 3_000;
const MAX_SECRET_SCAN_BYTES: u64 = 1_000_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HygieneIssue {
    pub path: String,
    pub kind: String,     // junk | secret | untracked | sensitive_file
    pub severity: String, // high | medium | low
    pub detail: String,
    pub cleanable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HygieneReport {
    pub project_id: String,
    pub root: String,
    pub scanned_files: usize,
    pub issues: Vec<HygieneIssue>,
    pub junk_count: usize,
    pub secret_count: usize,
    pub untracked_count: usize,
    pub cleanable_count: usize,
    pub truncated: bool,
    pub scanned_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanOutcome {
    pub removed_count: usize,
    pub removed: Vec<String>,
    pub failed: Vec<String>,
}

impl Store {
    /// Empty trusted hooks location for `core.hooksPath`: `/dev/null` on Unix;
    /// a private empty directory on Windows (where NUL is not a directory).
    fn safe_hooks_path(&self) -> Result<std::path::PathBuf> {
        #[cfg(windows)]
        {
            let dir = self.paths.root.join("empty-git-hooks");
            fs::create_dir_all(&dir)?;
            Ok(dir)
        }
        #[cfg(not(windows))]
        {
            Ok(std::path::PathBuf::from("/dev/null"))
        }
    }

    /// Scan the project workspace for junk files, suspected secrets, sensitive
    /// files that are not git-ignored, and untracked files. Read-only.
    pub fn hygiene_scan(&self, project_id: &str) -> Result<HygieneReport> {
        let project = self.require_project(project_id)?;
        let root = project_root(&project)?;
        ensure_not_data_root(&root, &self.paths.root)?;
        let files = list_workspace_files_excluding(&root, std::slice::from_ref(&self.paths.root));
        let scanned_files = files.len();
        let mut issues: Vec<HygieneIssue> = Vec::new();
        let mut truncated = false;
        let mut secret_scanned = 0usize;
        let mut junk_count = 0usize;
        let mut secret_count = 0usize;

        for path in files.iter().take(MAX_SCAN_FILES) {
            let Ok(rel) = path.strip_prefix(&root) else {
                continue;
            };
            let rel_slash = path_to_slash(rel);
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if let Some((severity, detail)) = junk_match(name) {
                junk_count += 1;
                push_issue(
                    &mut issues,
                    &mut truncated,
                    HygieneIssue {
                        path: rel_slash.clone(),
                        kind: "junk".into(),
                        severity: severity.to_string(),
                        detail: detail.to_string(),
                        cleanable: true,
                    },
                );
            }

            if is_sensitive_filename(name) {
                secret_count += 1;
                push_issue(
                    &mut issues,
                    &mut truncated,
                    HygieneIssue {
                        path: rel_slash.clone(),
                        kind: "sensitive_file".into(),
                        severity: "high".into(),
                        detail: "sensitive file is not ignored; ensure it is git-ignored and never committed".into(),
                        cleanable: false,
                    },
                );
            }

            let meta = match fs::symlink_metadata(path) {
                Ok(m) => m,
                Err(_) => continue,
            };
            if meta.len() > MAX_SECRET_SCAN_BYTES || is_probably_binary(path) {
                continue;
            }
            if secret_scanned >= MAX_SECRET_SCAN_FILES {
                truncated = true;
                continue;
            }
            secret_scanned += 1;
            let bytes = match fs::read(path) {
                Ok(b) => b,
                Err(_) => continue,
            };
            let text = String::from_utf8_lossy(&bytes);
            let mut hits = 0usize;
            for (idx, line) in text.lines().enumerate() {
                if line.len() > 2000 {
                    continue;
                }
                if redact_secrets(line).1 {
                    secret_count += 1;
                    hits += 1;
                    push_issue(
                        &mut issues,
                        &mut truncated,
                        HygieneIssue {
                            path: rel_slash.clone(),
                            kind: "secret".into(),
                            severity: "high".into(),
                            detail: format!(
                                "line {}: suspected secret: {}",
                                idx + 1,
                                redacted_preview(line, 70)
                            ),
                            cleanable: false,
                        },
                    );
                    if hits >= 5 {
                        truncated = true;
                        break;
                    }
                }
            }
        }
        if files.len() > MAX_SCAN_FILES {
            truncated = true;
        }

        // Untracked files (git repos only). Low severity, informational.
        let mut untracked_count = 0usize;
        let junk_paths: HashSet<String> = issues
            .iter()
            .filter(|i| i.kind == "junk")
            .map(|i| i.path.clone())
            .collect();
        if git_dir_state(&root) == GitDirState::Trusted {
            let hooks = self.safe_hooks_path()?;
            let all_untracked = git_untracked(&root, &hooks);
            if all_untracked.len() > 100 {
                truncated = true;
            }
            for path in all_untracked.into_iter().take(100) {
                if junk_paths.contains(&path) {
                    continue;
                }
                untracked_count += 1;
                push_issue(
                    &mut issues,
                    &mut truncated,
                    HygieneIssue {
                        path,
                        kind: "untracked".into(),
                        severity: "low".into(),
                        detail: "untracked file: review, commit, or remove".into(),
                        cleanable: false,
                    },
                );
            }
        }

        issues.sort_by(|a, b| {
            severity_rank(&b.severity)
                .cmp(&severity_rank(&a.severity))
                .then_with(|| a.path.cmp(&b.path))
        });
        let cleanable_count = issues.iter().filter(|i| i.cleanable).count();
        Ok(HygieneReport {
            project_id: project_id.to_string(),
            root: root.to_string_lossy().to_string(),
            scanned_files,
            issues,
            junk_count,
            secret_count,
            untracked_count,
            cleanable_count,
            truncated,
            scanned_at: now_ms(),
        })
    }

    /// Delete only high-confidence junk files (editor swap files, OS metadata,
    /// patch rejects, temp files). Never follows symlinks and never leaves root.
    pub fn hygiene_clean_junk(&self, project_id: &str) -> Result<CleanOutcome> {
        let project = self.require_project(project_id)?;
        let root = project_root(&project)?;
        ensure_not_data_root(&root, &self.paths.root)?;
        let files = list_workspace_files_excluding(&root, std::slice::from_ref(&self.paths.root));
        // Never auto-delete files tracked by git: a tracked *.tmp/*.orig may be
        // intentional project content. Users can remove those explicitly.
        // Fail closed: if `.git` is untrusted (symlink/file) or git fails, do
        // not guess which files are tracked — refuse and delete nothing.
        let tracked = match git_dir_state(&root) {
            GitDirState::Absent => HashSet::new(),
            GitDirState::Untrusted => {
                return Err(CortexError::security(
                    "refusing to clean: .git is a symlink or non-directory (untrusted git metadata)",
                ));
            }
            GitDirState::Trusted => {
                let hooks = self.safe_hooks_path()?;
                git_tracked(&root, &hooks).ok_or_else(|| {
                    CortexError::validation(
                        "refusing to clean: git ls-files failed, so tracked files cannot be determined (fail-closed)",
                    )
                })?
            }
        };
        let mut removed = Vec::new();
        let mut removed_total = 0usize;
        let mut failed = Vec::new();
        for path in files {
            let name = match path.file_name().and_then(|s| s.to_str()) {
                Some(n) => n,
                None => continue,
            };
            if junk_match(name).is_none() {
                continue;
            }
            if path_has_symlink(&root, &path) {
                if failed.len() < 20 {
                    failed.push(format!("{}: symlink in path", path.display()));
                }
                continue;
            }
            let meta = match fs::symlink_metadata(&path) {
                Ok(m) => m,
                Err(_) => continue,
            };
            if !meta.is_file() || meta.file_type().is_symlink() {
                continue;
            }
            let rel = path
                .strip_prefix(&root)
                .map(path_to_slash)
                .unwrap_or_else(|_| path.display().to_string());
            if tracked.contains(&rel) {
                continue;
            }
            match fs::remove_file(&path) {
                Ok(()) => {
                    removed_total += 1;
                    if removed.len() < 200 {
                        removed.push(rel);
                    }
                }
                Err(e) => {
                    if failed.len() < 20 {
                        failed.push(format!("{rel}: {e}"));
                    }
                }
            }
        }
        Ok(CleanOutcome {
            removed_count: removed_total,
            removed,
            failed,
        })
    }
}

fn push_issue(issues: &mut Vec<HygieneIssue>, truncated: &mut bool, issue: HygieneIssue) {
    if issues.len() >= MAX_ISSUES {
        *truncated = true;
        return;
    }
    issues.push(issue);
}

fn junk_match(name: &str) -> Option<(&'static str, &'static str)> {
    let lower = name.to_ascii_lowercase();
    let detail = if matches!(
        lower.as_str(),
        ".ds_store" | "thumbs.db" | "desktop.ini" | "ehthumbs.db"
    ) {
        return Some(("medium", "OS metadata file"));
    } else if lower.ends_with(".swp") || lower.ends_with(".swo") {
        "editor swap file"
    } else if lower.ends_with('~') {
        "editor backup file"
    } else if lower.starts_with(".~lock.") || lower.starts_with("~$") {
        "office lock/temp file"
    } else if lower.ends_with(".orig") || lower.ends_with(".rej") {
        "patch reject/backup file"
    } else if lower.ends_with(".tmp") || lower.ends_with(".temp") {
        "temporary file"
    } else {
        return None;
    };
    Some(("medium", detail))
}

fn is_sensitive_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == ".env"
        || lower.starts_with(".env.")
        || matches!(
            lower.as_str(),
            "id_rsa"
                | "id_ed25519"
                | "id_dsa"
                | ".npmrc"
                | ".pypirc"
                | "credentials.json"
                | "secrets.json"
        )
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".p12")
        || lower.ends_with(".pfx")
}

fn is_probably_binary(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut f) = fs::File::open(path) else {
        return true;
    };
    let mut buf = [0u8; 1024];
    let n = f.read(&mut buf).unwrap_or(0);
    buf[..n].contains(&0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GitDirState {
    Absent,
    Trusted,
    Untrusted,
}

/// Only a real `.git` directory is trusted. Symlinks, `.git` files (worktree
/// pointers or attacker-controlled text) and unreadable metadata are refused.
fn git_dir_state(root: &Path) -> GitDirState {
    match fs::symlink_metadata(root.join(".git")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => GitDirState::Absent,
        Ok(meta)
            if meta.file_type().is_dir() && !meta.file_type().is_symlink() =>
        {
            GitDirState::Trusted
        }
        Ok(_) | Err(_) => GitDirState::Untrusted,
    }
}

fn git_command(root: &Path, hooks_path: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(root);
    cmd.arg("--no-optional-locks");
    cmd.args([
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.untrackedCache=false",
    ]);
    let mut hooks = std::ffi::OsString::from("core.hooksPath=");
    hooks.push(hooks_path.as_os_str());
    cmd.arg("-c").arg(hooks);
    cmd
}

fn git_untracked(root: &Path, hooks_path: &Path) -> Vec<String> {
    let mut cmd = git_command(root, hooks_path);
    cmd.args(["status", "--porcelain=v1", "-z", "--untracked-files=normal"]);
    let output = match cmd.output() {
        Ok(o) if o.status.success() => o,
        _ => return Vec::new(),
    };
    // Guard against pathological output from huge untracked trees.
    if output.stdout.len() > 4 * 1024 * 1024 {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut out = Vec::new();
    for entry in text.split('\0') {
        if let Some(path) = entry.strip_prefix("?? ") {
            let p = path.trim();
            if !p.is_empty() && !p.contains("..") {
                out.push(truncate_chars(p, 300));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn git_tracked(root: &Path, hooks_path: &Path) -> Option<HashSet<String>> {
    let mut cmd = git_command(root, hooks_path);
    cmd.args(["ls-files", "-z"]);
    let output = match cmd.output() {
        Ok(o) if o.status.success() => o,
        _ => return None,
    };
    if output.stdout.len() > 16 * 1024 * 1024 {
        return None;
    }
    Some(
        String::from_utf8_lossy(&output.stdout)
            .split('\0')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect(),
    )
}

fn severity_rank(s: &str) -> u8 {
    match s {
        "high" => 3,
        "medium" => 2,
        "low" => 1,
        _ => 0,
    }
}

/// Human summary used by the MCP tool and CLI.
pub fn format_report_compact(report: &HygieneReport) -> String {
    let mut out = format!(
        "Hygiene scan: {} files scanned, {} junk, {} secret(s), {} untracked, {} cleanable{}\n",
        report.scanned_files,
        report.junk_count,
        report.secret_count,
        report.untracked_count,
        report.cleanable_count,
        if report.truncated { " (truncated)" } else { "" }
    );
    if report.issues.is_empty() {
        out.push_str("No issues found.\n");
        return out;
    }
    for issue in report.issues.iter().take(25) {
        out.push_str(&format!(
            "- [{}] {} ({}){}: {}\n",
            issue.severity,
            issue.path,
            issue.kind,
            if issue.cleanable { ", cleanable" } else { "" },
            truncate_chars(&issue.detail, 120)
        ));
    }
    if report.issues.len() > 25 {
        out.push_str(&format!(
            "… {} more issue(s) in the GUI / `cortex hygiene scan --json`.\n",
            report.issues.len() - 25
        ));
    }
    out
}

pub fn validate_clean_target(path: &str) -> Result<String> {
    if path.contains("..") || path.starts_with('/') {
        return Err(CortexError::security("invalid path"));
    }
    Ok(path.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn junk_patterns() {
        assert!(junk_match(".DS_Store").is_some());
        assert!(junk_match("lib.rs.swp").is_some());
        assert!(junk_match("README.md~").is_some());
        assert!(junk_match("main.rs").is_none());
        assert!(junk_match("backup.bak").is_none());
    }
}
