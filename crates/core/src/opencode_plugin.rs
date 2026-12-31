//! Hash-pinned, explicit-opt-in OpenCode V2 plugin for Cortex (P1-3).
//!
//! The plugin source lives in `plugins/opencode/cortex/` and is embedded here
//! with a pinned SHA-256. It runs read-only against the local Cortex SQLite
//! database, has no network or shell access, and is fail-open.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{CortexError, Result};
use crate::integrations::{
    IntegrationPaths, acquire_lock, refuse_symlink_target, write_private_atomic,
};

pub const OPENCODE_PLUGIN_VERSION: &str = "0.4.0";
pub const OPENCODE_PLUGIN_SHA256: &str =
    "578088dc083b373870946ca8956b994d165d929070f8173d7b58cc62ba5f5748";
pub const OPENCODE_PLUGIN_SOURCE: &str = include_str!("../../../plugins/opencode/cortex/index.js");
pub const OPENCODE_PLUGIN_MANIFEST: &str =
    include_str!("../../../plugins/opencode/cortex/manifest.json");

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInstallOutcome {
    pub installed: bool,
    pub version: String,
    pub sha256: String,
    pub plugin_dir: String,
    pub entry_path: String,
    pub manifest_path: String,
    pub message: String,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Canonicalise text line endings to LF before hashing or writing the embedded
/// plugin. Git on Windows may check out `index.js` with CRLF (`core.autocrlf`);
/// without normalisation the embedded bytes no longer match the LF-pinned hash.
pub fn normalize_lf_bytes(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                i += 2;
            } else {
                i += 1;
            }
            out.push(b'\n');
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

/// Verify the embedded plugin source against the pinned hash and manifest.
pub fn verify_embedded_plugin() -> Result<()> {
    let actual = sha256_hex(&normalize_lf_bytes(OPENCODE_PLUGIN_SOURCE.as_bytes()));
    if actual != OPENCODE_PLUGIN_SHA256 {
        return Err(CortexError::security(format!(
            "embedded OpenCode plugin hash mismatch: expected {OPENCODE_PLUGIN_SHA256}, got {actual}"
        )));
    }
    let manifest: serde_json::Value = serde_json::from_str(OPENCODE_PLUGIN_MANIFEST)?;
    if manifest.get("id").and_then(|v| v.as_str()) != Some("cortex")
        || manifest.get("version").and_then(|v| v.as_str()) != Some(OPENCODE_PLUGIN_VERSION)
        || manifest.get("entry").and_then(|v| v.as_str()) != Some("index.js")
        || manifest.get("sha256").and_then(|v| v.as_str()) != Some(OPENCODE_PLUGIN_SHA256)
    {
        return Err(CortexError::security(
            "OpenCode plugin manifest does not match pinned id/version/entry/sha256",
        ));
    }
    Ok(())
}

pub fn opencode_plugin_dir(paths: &IntegrationPaths) -> PathBuf {
    paths.opencode_config_dir().join("plugins").join("cortex")
}

/// Read-only report of the *installed* plugin state on disk, for `cortex
/// doctor`. Never trusts symlinks; hash output is bounded fixed-length hex.
/// `state`: `absent` | `ok` | `tampered` | `partial`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInstallStatus {
    pub state: String,
    pub version: String,
    pub expected_sha256: String,
    pub found_sha256: Option<String>,
    pub manifest_version: Option<String>,
    pub plugin_dir: String,
    pub detail: String,
}

// Reject shared file identities even if their current bytes match the pin.
fn single_link(path: &std::path::Path, meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        let _ = meta;
        fs::File::open(path)
            .and_then(|f| winapi_util::file::information(&f))
            .is_ok_and(|info| info.number_of_links() == 1)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        meta.nlink() == 1
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = (path, meta);
        true
    }
}

pub fn installed_plugin_status(paths: &IntegrationPaths) -> PluginInstallStatus {
    let dir = opencode_plugin_dir(paths);
    let entry = dir.join("index.js");
    let manifest = dir.join("manifest.json");
    let mut status = PluginInstallStatus {
        state: "absent".into(),
        version: OPENCODE_PLUGIN_VERSION.into(),
        expected_sha256: OPENCODE_PLUGIN_SHA256.into(),
        found_sha256: None,
        manifest_version: None,
        plugin_dir: dir.display().to_string(),
        detail: format!("no installed plugin entry at {}", entry.display()),
    };
    if let Ok(m) = fs::symlink_metadata(&dir)
        && (m.file_type().is_symlink() || !m.is_dir())
    {
        status.state = "tampered".into();
        status.detail = format!("plugin path is not a real directory: {}", dir.display());
        return status;
    }
    if let Ok(m) = fs::symlink_metadata(&manifest)
        && (!m.is_file() || !single_link(&manifest, &m) || m.len() > 65536)
    {
        status.state = "tampered".into();
        status.detail = "unsafe plugin manifest".into();
        return status;
    }
    let manifest_text = fs::read_to_string(&manifest).ok();
    if let Some(text) = &manifest_text {
        status.manifest_version = serde_json::from_str::<serde_json::Value>(text)
            .ok()
            .and_then(|v| {
                v.get("version")
                    .and_then(|x| x.as_str())
                    .map(|s| crate::util::truncate_chars(s, 32))
            });
    }
    let meta = match fs::symlink_metadata(&entry) {
        Ok(m) => m,
        Err(_) => {
            if manifest_text.is_some() {
                status.state = "partial".into();
                status.detail = "manifest present but entry missing".into();
            }
            return status;
        }
    };
    if !meta.is_file() || !single_link(&entry, &meta) || meta.len() > 1024 * 1024 {
        status.state = "tampered".into();
        status.detail = "plugin entry is shared, oversized or not a regular file".into();
        return status;
    }
    let found = match fs::read(&entry) {
        Ok(bytes) => sha256_hex(&normalize_lf_bytes(&bytes)),
        Err(e) => {
            status.state = "tampered".into();
            status.detail = format!("cannot read plugin entry: {e}");
            return status;
        }
    };
    status.found_sha256 = Some(found.clone());
    let manifest_ok = manifest_text
        .as_ref()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok())
        .map(|v| {
            v.get("id").and_then(|x| x.as_str()) == Some("cortex")
                && v.get("entry").and_then(|x| x.as_str()) == Some("index.js")
                && v.get("sha256").and_then(|x| x.as_str()) == Some(OPENCODE_PLUGIN_SHA256)
                && v.get("version").and_then(|x| x.as_str()) == Some(OPENCODE_PLUGIN_VERSION)
        })
        .unwrap_or(false);
    if found != OPENCODE_PLUGIN_SHA256 {
        status.state = "tampered".into();
        status.detail = format!(
            "content hash mismatch: expected {}…, got {}…",
            &OPENCODE_PLUGIN_SHA256[..12],
            &found[..12]
        );
    } else if !manifest_ok {
        status.state = if manifest_text.is_none() {
            "partial".into()
        } else {
            "tampered".into()
        };
        status.detail = "manifest missing or does not match the pinned version/sha256".into();
    } else {
        status.state = "ok".into();
        status.detail = format!("pinned v{OPENCODE_PLUGIN_VERSION} verified");
    }
    status
}

/// Refuse a plugin of somebody else that has the same folder name.
fn refuse_foreign(entry: &Path, manifest: &Path) -> Result<()> {
    let named = fs::read(manifest)
        .ok()
        .and_then(|t| serde_json::from_slice::<serde_json::Value>(&t).ok())
        .filter(|v| v["id"] == "cortex");
    let ours = match fs::read(entry) {
        Ok(found) => {
            let hash = sha256_hex(&normalize_lf_bytes(&found));
            // The manifest of an older version names the file that came with it.
            hash == OPENCODE_PLUGIN_SHA256 || named.is_some_and(|v| v["sha256"] == hash.as_str())
        }
        // Half an installation: nothing there yet, or only our manifest.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => named.is_some() || !manifest.exists(),
        Err(_) => false,
    };
    if ours {
        return Ok(());
    }
    Err(CortexError::Config(format!(
        "{} was not written by Cortex or was changed by hand; move it away first",
        entry.display()
    )))
}

/// Install/update the pinned plugin into the global OpenCode config directory.
/// Explicit opt-in only (CLI `--plugin`).
pub fn install_opencode_plugin(paths: &IntegrationPaths) -> Result<PluginInstallOutcome> {
    verify_embedded_plugin()?;
    let dir = opencode_plugin_dir(paths);
    if let Ok(meta) = fs::symlink_metadata(&dir)
        && (meta.file_type().is_symlink() || !meta.is_dir())
    {
        return Err(CortexError::security(format!(
            "OpenCode plugin directory is not a real directory: {}",
            dir.display()
        )));
    }
    let entry = dir.join("index.js");
    let manifest = dir.join("manifest.json");
    refuse_symlink_target(&entry, "write")?;
    refuse_symlink_target(&manifest, "write")?;
    let parent = dir
        .parent()
        .ok_or_else(|| CortexError::Config("invalid OpenCode plugin path".into()))?;
    fs::create_dir_all(parent)?;
    let _lock = acquire_lock(parent)?;
    refuse_foreign(&entry, &manifest)?;
    fs::create_dir_all(&dir)?;
    let source_lf = normalize_lf_bytes(OPENCODE_PLUGIN_SOURCE.as_bytes());
    write_private_atomic(&entry, &source_lf)?;
    write_private_atomic(
        &manifest,
        &normalize_lf_bytes(OPENCODE_PLUGIN_MANIFEST.as_bytes()),
    )?;
    let written = fs::read(&entry)?;
    let written_hash = sha256_hex(&normalize_lf_bytes(&written));
    if written_hash != OPENCODE_PLUGIN_SHA256 {
        return Err(CortexError::security(format!(
            "written plugin hash mismatch: expected {OPENCODE_PLUGIN_SHA256}, got {written_hash}"
        )));
    }
    Ok(PluginInstallOutcome {
        installed: true,
        version: OPENCODE_PLUGIN_VERSION.to_string(),
        sha256: OPENCODE_PLUGIN_SHA256.to_string(),
        plugin_dir: dir.display().to_string(),
        entry_path: entry.display().to_string(),
        manifest_path: manifest.display().to_string(),
        message: format!(
            "Cortex OpenCode plugin v{OPENCODE_PLUGIN_VERSION} installed (sha256 {}…, read-only local DB, no network/shell, fail-open)",
            &OPENCODE_PLUGIN_SHA256[..12]
        ),
    })
}

/// Remove the installed plugin (explicit `--revoke --plugin`).
pub fn remove_opencode_plugin(paths: &IntegrationPaths) -> Result<PluginInstallOutcome> {
    let dir = opencode_plugin_dir(paths);
    if let Ok(meta) = fs::symlink_metadata(&dir)
        && (meta.file_type().is_symlink() || !meta.is_dir())
    {
        return Err(CortexError::security(format!(
            "OpenCode plugin path is not a real directory: {}",
            dir.display()
        )));
    }
    let _lock = match dir.parent() {
        Some(parent) if parent.is_dir() => Some(acquire_lock(parent)?),
        _ => None,
    };
    let entry = dir.join("index.js");
    let manifest = dir.join("manifest.json");
    let mut removed = false;
    refuse_symlink_target(&entry, "remove")?;
    refuse_symlink_target(&manifest, "remove")?;
    refuse_foreign(&entry, &manifest)?;
    for file in [&entry, &manifest] {
        if file.exists() {
            fs::remove_file(file)?;
            removed = true;
        }
    }
    if dir.is_dir() {
        let _ = fs::remove_dir(&dir);
    }
    Ok(PluginInstallOutcome {
        installed: false,
        version: OPENCODE_PLUGIN_VERSION.to_string(),
        sha256: OPENCODE_PLUGIN_SHA256.to_string(),
        plugin_dir: dir.display().to_string(),
        entry_path: entry.display().to_string(),
        manifest_path: manifest.display().to_string(),
        message: if removed {
            "Cortex OpenCode plugin removed".into()
        } else {
            "Cortex OpenCode plugin was not installed".into()
        },
    })
}
