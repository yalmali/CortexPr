use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::process::Command;

/// Open-and-read a workspace file for secret scanning without ever returning
/// content through a symlink or a non-regular file, even if the path is swapped
/// between walk and read (TOCTOU): the path is lstat-checked first, then the
/// identity of the opened inode is re-verified against a fresh lstat
/// (dev+ino). Returns `None` (never an error) when the path is unsafe to read;
/// reads are bounded so a swapped-in growing file cannot exhaust memory.
pub fn read_if_regular(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let pre = fs::symlink_metadata(path).ok()?;
    if pre.file_type().is_symlink() || !pre.is_file() {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    let opened = file.metadata().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let post = fs::symlink_metadata(path).ok()?;
        if post.dev() != opened.dev() || post.ino() != opened.ino() {
            // Path changed (e.g. swapped to a symlink) between open and stat.
            return None;
        }
    }
    #[cfg(windows)]
    {
        // `fs::symlink_metadata` has no stable path-based inode in std; compare
        // the opened handle's file identity with a fresh open of the same path.
        let post = fs::symlink_metadata(path).ok()?;
        if post.file_type().is_symlink() || !post.is_file() {
            return None;
        }
        let opened_info = winapi_util::file::information(&file).ok()?;
        let post_file = fs::File::open(path).ok()?;
        let post_info = winapi_util::file::information(&post_file).ok()?;
        if opened_info.file_index() != post_info.file_index()
            || opened_info.volume_serial_number() != post_info.volume_serial_number()
        {
            return None;
        }
    }
    if !opened.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    file.take(MAX_SECRET_SCAN_BYTES + 1)
        .read_to_end(&mut buf)
        .ok()?;
    Some(buf)
}

use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::checkpoint::{
    ensure_not_data_root, list_workspace_files_excluding, path_has_symlink, project_root,
};
use crate::error::{CortexError, Result};
use crate::store::Store;
use crate::util::{estimate_tokens, now_ms, path_to_slash, truncate_chars};

const MAX_ISSUES: usize = 200;
const MAX_SCAN_FILES: usize = 20_000;
const MAX_SECRET_SCAN_FILES: usize = 3_000;
const MAX_SECRET_SCAN_BYTES: u64 = 1_000_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HygieneIssue {
    pub path: String,
    pub kind: String, // junk | secret | untracked | sensitive_file | auto_run | open_table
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
    pub suppressed_count: usize,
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
        let mut suppressed_count = 0usize;
        let mut tables = crate::launch::Tables::default();
        for issue in crate::launch::auto_run_settings(&root) {
            push_issue(&mut issues, &mut truncated, issue);
        }

        for path in files.iter().take(MAX_SCAN_FILES) {
            let Ok(rel) = path.strip_prefix(&root) else {
                continue;
            };
            let rel_slash = path_to_slash(rel);
            let allowlisted = is_test_or_fixture_path(&rel_slash);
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

            if is_sensitive_filename(name) || (name == ".npmrc" && npmrc_has_login(path)) {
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
            if meta.len() > MAX_SECRET_SCAN_BYTES {
                continue;
            }
            if secret_scanned >= MAX_SECRET_SCAN_FILES {
                truncated = true;
                continue;
            }
            // Re-verify on read: never follow a symlink or non-regular file
            // that appeared after the directory walk (TOCTOU).
            let bytes = match read_if_regular(path) {
                Some(b) => b,
                None => continue,
            };
            if is_probably_binary(&bytes) {
                continue;
            }
            secret_scanned += 1;
            let text = String::from_utf8_lossy(&bytes);
            if !allowlisted {
                tables.read(&rel_slash, &text);
            }
            let mut secret_lines: Vec<usize> = Vec::new();
            let mut secret_rules: Vec<&'static str> = Vec::new();
            let mut file_hits = 0usize;
            for (idx, line) in text.lines().enumerate() {
                if line.len() > 2000 {
                    continue;
                }
                let rules = detect_secret_rules(line);
                if rules.is_empty() {
                    continue;
                }
                let inline_allowed = line.to_ascii_lowercase().contains("cortex:allow");
                if inline_allowed || allowlisted {
                    suppressed_count += 1;
                    continue;
                }
                file_hits += 1;
                if secret_lines.len() < 5 {
                    secret_lines.push(idx + 1);
                }
                for rule in rules {
                    if !secret_rules.contains(&rule) {
                        secret_rules.push(rule);
                    }
                }
                if file_hits >= 20 {
                    truncated = true;
                    break;
                }
            }
            if file_hits > 0 {
                secret_count += file_hits;
                let listed = secret_lines
                    .iter()
                    .map(|n| n.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                let more = if file_hits > secret_lines.len() {
                    "+"
                } else {
                    ""
                };
                let line_word = if file_hits == 1 { "line" } else { "lines" };
                push_issue(
                    &mut issues,
                    &mut truncated,
                    HygieneIssue {
                        path: rel_slash.clone(),
                        kind: "secret".into(),
                        severity: "high".into(),
                        detail: format!(
                            "{file_hits} suspected secret finding(s) on {line_word} {listed}{more} (rules: {})",
                            secret_rules.join(", ")
                        ),
                        cleanable: false,
                    },
                );
            }
        }
        if files.len() > MAX_SCAN_FILES {
            truncated = true;
        }
        for issue in tables.issues() {
            push_issue(&mut issues, &mut truncated, issue);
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
            suppressed_count,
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

/// Most `.npmrc` files only hold settings; a login is what must stay private.
fn npmrc_has_login(path: &Path) -> bool {
    read_if_regular(path).is_some_and(|bytes| {
        let text = String::from_utf8_lossy(&bytes);
        text.lines().any(|line| {
            line.split_once('=').is_some_and(|(key, value)| {
                let key = key.trim().to_ascii_lowercase();
                // `${NPM_TOKEN}` is filled in from the environment.
                (key.ends_with("_authtoken")
                    || key.ends_with("_auth")
                    || key.ends_with("_password"))
                    && !value.trim().trim_matches('"').starts_with("${")
            })
        })
    })
}

fn is_sensitive_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == ".env"
        || lower.starts_with(".env.")
        || matches!(
            lower.as_str(),
            "id_rsa" | "id_ed25519" | "id_dsa" | ".pypirc" | "credentials.json" | "secrets.json"
        )
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".p12")
        || lower.ends_with(".pfx")
}

fn is_probably_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(1024).any(|b| *b == 0)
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
        Ok(meta) if meta.file_type().is_dir() && !meta.file_type().is_symlink() => {
            GitDirState::Trusted
        }
        Ok(_) | Err(_) => GitDirState::Untrusted,
    }
}

pub(crate) fn git_command(root: &Path, hooks_path: &Path) -> Command {
    let mut cmd = Command::new("git");
    crate::config::hide_console_window(&mut cmd);
    cmd.current_dir(root);
    cmd.arg("--no-optional-locks");
    cmd.args([
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.untrackedCache=false",
        // `git log` would run the repository's `gpg.program`.
        "-c",
        "log.showSignature=false",
    ]);
    // A partial clone fetches missing objects on demand, through any remote
    // helper or ssh command its config names.
    cmd.env("GIT_ALLOW_PROTOCOL", "none");
    // Never trust repo/global metadata that can turn read-only queries into
    // code execution: repo `.git/config` may define `filter.*` clean/smudge
    // drivers referenced by a checked-in `.gitattributes`.
    let null_cfg = if cfg!(windows) { "NUL" } else { "/dev/null" };
    cmd.env("GIT_CONFIG_GLOBAL", null_cfg);
    cmd.env("GIT_CONFIG_SYSTEM", null_cfg);
    cmd.env("GIT_ATTR_NOSYSTEM", "1");
    cmd.args(["-c", &format!("core.attributesFile={null_cfg}")]);
    let mut hooks = std::ffi::OsString::from("core.hooksPath=");
    hooks.push(hooks_path.as_os_str());
    cmd.arg("-c").arg(hooks);
    cmd
}

/// Arguments of the one `git status` form that is safe on an untrusted
/// repository, or `None` when its config defines `filter.*` drivers: status
/// would run those programs. Submodules bring a config of their own.
pub(crate) fn git_status_args(root: &Path, hooks_path: &Path) -> Option<[&'static str; 4]> {
    let filters = git_command(root, hooks_path)
        .args(["config", "--name-only", "--get-regexp", r"^filter\."])
        .output()
        .ok()?;
    // Exit code 1 means no match; anything else is a match or an error.
    (filters.status.code() == Some(1)).then_some([
        "status",
        "--porcelain",
        "-z",
        "--ignore-submodules=dirty",
    ])
}

fn git_untracked(root: &Path, hooks_path: &Path) -> Vec<String> {
    let mut cmd = git_command(root, hooks_path);
    // `ls-files --others` lists untracked paths without refreshing the index
    // or applying content filters. `status` can run repo-defined `filter.*`
    // clean drivers (arbitrary commands from an untrusted .git/config), so it
    // must not be used for this read-only enumeration.
    cmd.args([
        "ls-files",
        "--others",
        "--exclude-standard",
        "--directory",
        "-z",
    ]);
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
        let p = entry.trim();
        if !p.is_empty() && !p.contains("..") {
            out.push(truncate_chars(p, 300));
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

struct SecretReporterPatterns {
    private_key: Regex,
    provider: Regex,
    github: Regex,
    aws: Regex,
    slack: Regex,
    google: Regex,
    jwt: Regex,
    bearer: Regex,
    basic_auth: Regex,
    url_password: Regex,
    generic_assign: Regex,
    env_assign: Regex,
}

/// Dedicated, precision-oriented secret reporter for `hygiene scan`. This is
/// intentionally separate from the storage redactor (`redact.rs` stays
/// unchanged and over-redacts rather than under-redacts): here bare
/// `token`/`secret`/`password` words are not enough on their own, values need
/// keyword boundaries + entropy/context, and known token shapes are matched
/// directly.
fn secret_reporter_patterns() -> &'static SecretReporterPatterns {
    static P: OnceLock<SecretReporterPatterns> = OnceLock::new();
    P.get_or_init(|| SecretReporterPatterns {
        private_key: Regex::new(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----")
            .expect("valid regex"),
        provider: Regex::new(
            r"\b(?:sk-[A-Za-z0-9_\-]{16,}|sk_(?:live|test)_[A-Za-z0-9]{12,}|rk_(?:live|test)_[A-Za-z0-9]{12,}|gsk_[A-Za-z0-9]{20,}|xai-[A-Za-z0-9]{16,}|hf_[A-Za-z0-9]{20,}|npm_[A-Za-z0-9]{20,}|glpat-[A-Za-z0-9_\-]{16,}|dop_v1_[A-Za-z0-9]{20,}|pplx-[A-Za-z0-9]{20,}|AGE-SECRET-KEY-1[A-Z0-9]{10,}|hvs\.[A-Za-z0-9_\-]{20,}|SG\.[A-Za-z0-9_\-]{16,}\.[A-Za-z0-9_\-]{16,}|\d{8,10}:AA[A-Za-z0-9_\-]{30,})\b",
        )
        .expect("valid regex"),
        github: Regex::new(r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})\b")
            .expect("valid regex"),
        aws: Regex::new(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b").expect("valid regex"),
        slack: Regex::new(r"\bxox[baprs]-[A-Za-z0-9\-]{10,}\b").expect("valid regex"),
        google: Regex::new(r"\bAIza[0-9A-Za-z_\-]{30,}\b").expect("valid regex"),
        jwt: Regex::new(r"\beyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\b")
            .expect("valid regex"),
        bearer: Regex::new(r"(?i)\bBearer\s+[A-Za-z0-9._\-]{20,}\b").expect("valid regex"),
        basic_auth: Regex::new(r"(?i)\bauthorization\s*:\s*basic\s+[A-Za-z0-9+/=]{8,}")
            .expect("valid regex"),
        url_password: Regex::new(r"(?i)([a-z][a-z0-9+.\-]*://[^/\s:@]+:)([^@\s/]{3,})(@)")
            .expect("valid regex"),
        generic_assign: Regex::new(
            r#"(?i)\b([A-Za-z0-9_\-]*(?:api[_-]?key|apikey|secret[_-]?key|access[_-]?key|private[_-]?key|access[_-]?token|auth[_-]?token|refresh[_-]?token|client[_-]?secret|account[_-]?key|shared[_-]?access[_-]?key|sharedaccesskey|sas[_-]?token|connection[_-]?string)[A-Za-z0-9_\-]*)\b["']?\s*[:=]\s*["']?([A-Za-z0-9_\-/+.=$!@%^&*]{12,})"#,
        )
        .expect("valid regex"),
        env_assign: Regex::new(r#"\b([A-Z][A-Z0-9_]{2,})\s*=\s*["']?([^\s"'#;]{8,})"#)
            .expect("valid regex"),
    })
}

fn shannon_entropy(value: &str) -> f32 {
    let n = value.chars().count();
    if n == 0 {
        return 0.0;
    }
    let mut counts = std::collections::HashMap::new();
    for c in value.chars() {
        *counts.entry(c).or_insert(0usize) += 1;
    }
    counts
        .values()
        .map(|&c| {
            let p = c as f32 / n as f32;
            -p * p.log2()
        })
        .sum()
}

fn looks_placeholder_value(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    [
        "your_",
        "your-",
        "example",
        "placeholder",
        "redacted",
        "changeme",
        "replace",
        "dummy",
        "sample",
        "xxxx",
        "<",
        "${",
        "process.env",
        "os.environ",
        "$",
        "var(",
    ]
    .iter()
    .any(|p| lower.starts_with(p))
        || value
            .chars()
            .all(|c| matches!(c, '*' | '.' | 'x' | 'X' | '_' | '-'))
}

/// Env-style assignment keys are stricter than the storage redactor: `*_KEY`
/// constants such as `STORAGE_KEY` / `LAST_PROJECT_KEY` are not sensitive by
/// themselves (they caused false positives on this repo).
fn is_sensitive_env_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "PASSWORD"
            | "PASSWD"
            | "SECRET"
            | "SECRETS"
            | "TOKEN"
            | "API_KEY"
            | "APIKEY"
            | "ACCESS_KEY"
            | "SECRET_KEY"
            | "PRIVATE_KEY"
            | "ACCOUNT_KEY"
            | "CREDENTIALS"
    ) {
        return true;
    }
    [
        "_PASSWORD",
        "_PASSWD",
        "_SECRET",
        "_SECRETS",
        "_TOKEN",
        "_API_KEY",
        "_APIKEY",
        "_ACCESS_KEY",
        "_SECRET_KEY",
        "_PRIVATE_KEY",
        "_ACCOUNT_KEY",
        "_CREDENTIAL",
        "_CREDENTIALS",
        "_DSN",
    ]
    .iter()
    .any(|suffix| upper.ends_with(suffix))
}

fn plausible_secret_value(value: &str, min_len: usize, min_entropy: f32) -> bool {
    if value.chars().count() < min_len
        || looks_placeholder_value(value)
        || crate::redact::is_code_like(value)
    {
        return false;
    }
    let has_lower = value.chars().any(|c| c.is_ascii_lowercase());
    let has_upper = value.chars().any(|c| c.is_ascii_uppercase());
    let has_digit = value.chars().any(|c| c.is_ascii_digit());
    let has_symbol = value.chars().any(|c| !c.is_ascii_alphanumeric());
    let classes = usize::from(has_lower)
        + usize::from(has_upper)
        + usize::from(has_digit)
        + usize::from(has_symbol);
    classes >= 2 && shannon_entropy(value) >= min_entropy
}

/// `Name[...]` or `name(...)`: an expression, not a value.
fn is_call_or_type(value: &str, rest: &str) -> bool {
    rest.starts_with(['(', '['])
        && value
            .chars()
            .all(|c| c.is_alphabetic() || matches!(c, '_' | '.'))
}

fn detect_secret_rules(line: &str) -> Vec<&'static str> {
    let p = secret_reporter_patterns();
    let mut rules = Vec::new();
    if p.private_key.is_match(line) {
        rules.push("private_key");
    }
    for (re, name) in [
        (&p.provider, "provider_token"),
        (&p.github, "github_token"),
        (&p.aws, "aws_access_key"),
        (&p.slack, "slack_token"),
        (&p.google, "google_key"),
        (&p.jwt, "jwt"),
        (&p.bearer, "bearer"),
        (&p.basic_auth, "basic_auth"),
    ] {
        if re.is_match(line) {
            rules.push(name);
        }
    }
    if let Some(caps) = p.url_password.captures(line)
        && let Some(pass) = caps.get(2)
        && plausible_secret_value(pass.as_str(), 4, 2.5)
    {
        rules.push("url_password");
    }
    for caps in p.generic_assign.captures_iter(line) {
        if let Some(value) = caps.get(2)
            && plausible_secret_value(value.as_str(), 12, 2.8)
            && !is_call_or_type(value.as_str(), &line[value.end()..])
        {
            rules.push("generic_assign");
            break;
        }
    }
    for caps in p.env_assign.captures_iter(line) {
        let key = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        let value = caps.get(2).map(|m| m.as_str()).unwrap_or("");
        if is_sensitive_env_key(key) && plausible_secret_value(value, 8, 3.0) {
            rules.push("env_assign");
            break;
        }
    }
    rules
}

fn is_test_or_fixture_path(rel_slash: &str) -> bool {
    let lower = rel_slash.to_ascii_lowercase();
    if lower.split('/').any(|seg| {
        matches!(
            seg,
            "test" | "tests" | "testdata" | "fixture" | "fixtures" | "__tests__" | "spec" | "specs"
        )
    }) {
        return true;
    }
    let name = lower.rsplit('/').next().unwrap_or("");
    name.starts_with("test_")
        || name.contains(".test.")
        || name.contains("_test.")
        || name.contains(".spec.")
        || name.contains("_spec.")
}

fn severity_rank(s: &str) -> u8 {
    match s {
        "high" => 3,
        "medium" => 2,
        "low" => 1,
        _ => 0,
    }
}

/// Human summary used by the MCP tool and CLI. Secret findings are grouped
/// per file, capped to ≤5 lines and the whole compact report fits a ≤150-token
/// secret budget.
pub fn format_report_compact(report: &HygieneReport) -> String {
    let mut out = format!(
        "Hygiene scan: {} files scanned, {} junk, {} secret(s), {} untracked, {} cleanable, {} suppressed{}\n",
        report.scanned_files,
        report.junk_count,
        report.secret_count,
        report.untracked_count,
        report.cleanable_count,
        report.suppressed_count,
        if report.truncated { " (truncated)" } else { "" }
    );
    if report.issues.is_empty() {
        out.push_str("No issues found.\n");
        return out;
    }
    let mut secret_block = String::new();
    let mut printed_secret = 0usize;
    let mut hidden_secret = 0usize;
    for issue in report.issues.iter().filter(|i| i.kind == "secret") {
        if printed_secret >= 5 {
            hidden_secret += 1;
            continue;
        }
        let detail_short = issue
            .detail
            .split(" (rules:")
            .next()
            .unwrap_or(&issue.detail);
        let line = format!(
            "- [{}] {} (secret): {}\n",
            issue.severity,
            truncate_chars(&issue.path, 64),
            truncate_chars(detail_short, 64)
        );
        if estimate_tokens(&out) + estimate_tokens(&secret_block) + estimate_tokens(&line) + 8 > 150
        {
            hidden_secret += 1;
            continue;
        }
        secret_block.push_str(&line);
        printed_secret += 1;
    }
    if hidden_secret > 0 {
        let note = format!("… {hidden_secret} more secret issue(s)\n");
        if estimate_tokens(&out) + estimate_tokens(&secret_block) + estimate_tokens(&note) <= 150 {
            secret_block.push_str(&note);
        }
    }
    out.push_str(&secret_block);
    let mut shown_other = 0usize;
    for issue in report.issues.iter().filter(|i| i.kind != "secret") {
        if shown_other >= 25 {
            break;
        }
        shown_other += 1;
        out.push_str(&format!(
            "- [{}] {} ({}){}: {}\n",
            issue.severity,
            issue.path,
            issue.kind,
            if issue.cleanable { ", cleanable" } else { "" },
            truncate_chars(&issue.detail, 120)
        ));
    }
    let total_shown = printed_secret + shown_other;
    if report.issues.len() > total_shown {
        out.push_str(&format!(
            "… {} more issue(s) in the GUI / `cortex hygiene scan --json`.\n",
            report.issues.len() - total_shown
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
