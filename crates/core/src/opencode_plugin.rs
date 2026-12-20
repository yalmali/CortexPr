//! Hash-pinned, explicit-opt-in OpenCode V2 plugin for Cortex (P1-3).
//!
//! The plugin source lives in `plugins/opencode/cortex/` and is embedded here
//! with a pinned SHA-256. It runs read-only against the local Cortex SQLite
//! database, has no network or shell access, and is fail-open.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{CortexError, Result};
use crate::integrations::{
    IntegrationPaths, acquire_lock, refuse_symlink_target, write_private_atomic,
};

pub const OPENCODE_PLUGIN_VERSION: &str = "0.3.0";
pub const OPENCODE_PLUGIN_SHA256: &str =
    "6fb8a1896947554832f59294e3cea5ebf9a3dbe719aa6a370b153d2dd919bdf0";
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

/// Verify the embedded plugin source against the pinned hash and manifest.
pub fn verify_embedded_plugin() -> Result<()> {
    let actual = sha256_hex(OPENCODE_PLUGIN_SOURCE.as_bytes());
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
    fs::create_dir_all(&dir)?;
    write_private_atomic(&entry, OPENCODE_PLUGIN_SOURCE.as_bytes())?;
    write_private_atomic(&manifest, OPENCODE_PLUGIN_MANIFEST.as_bytes())?;
    let written = fs::read(&entry)?;
    let written_hash = sha256_hex(&written);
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
    let entry = dir.join("index.js");
    let manifest = dir.join("manifest.json");
    let mut removed = false;
    for file in [&entry, &manifest] {
        refuse_symlink_target(file, "remove")?;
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
