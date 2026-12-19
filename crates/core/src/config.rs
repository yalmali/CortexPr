use std::path::{Path, PathBuf};

use crate::error::{CortexError, Result};

/// Resolved locations for Cortex data. `CORTEX_HOME` overrides everything,
/// which keeps tests and sandboxes away from the user's real data.
#[derive(Debug, Clone)]
pub struct CorePaths {
    pub root: PathBuf,
    pub db_path: PathBuf,
    pub blobs_dir: PathBuf,
    pub checkpoints_dir: PathBuf,
}

impl CorePaths {
    pub fn from_env() -> Self {
        let root = default_data_dir();
        Self::new(root)
    }

    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            db_path: root.join("cortex.db"),
            blobs_dir: root.join("blobs"),
            checkpoints_dir: root.join("checkpoints"),
            root,
        }
    }

    /// Create directories with private permissions on Unix (0700). Refuses a
    /// data root/subdirectory that is a symlink or not a directory.
    pub fn ensure_dirs(&self) -> Result<()> {
        ensure_private_dir(&self.root)?;
        ensure_private_dir(&self.blobs_dir)?;
        ensure_private_dir(&self.checkpoints_dir)?;
        Ok(())
    }
}

fn ensure_private_dir(path: &Path) -> Result<()> {
    use std::io::ErrorKind;
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(CortexError::security(format!(
            "Cortex data directory must not be a symlink: {}",
            path.display()
        ))),
        Ok(meta) if !meta.is_dir() => Err(CortexError::Config(format!(
            "Cortex data path exists but is not a directory: {}",
            path.display()
        ))),
        Ok(_) => restrict_dir(path),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)?;
            }
            let created = {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    let mut builder = std::fs::DirBuilder::new();
                    builder.mode(0o700);
                    builder.create(path)
                }
                #[cfg(not(unix))]
                {
                    std::fs::create_dir(path)
                }
            };
            match created {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    // Another Cortex process/thread created it concurrently.
                    match std::fs::symlink_metadata(path) {
                        Ok(meta) if meta.file_type().is_symlink() => {
                            return Err(CortexError::security(format!(
                                "Cortex data directory must not be a symlink: {}",
                                path.display()
                            )));
                        }
                        Ok(meta) if !meta.is_dir() => {
                            return Err(CortexError::Config(format!(
                                "Cortex data path exists but is not a directory: {}",
                                path.display()
                            )));
                        }
                        Ok(_) => {}
                        Err(e) => return Err(e.into()),
                    }
                }
                Err(e) => return Err(e.into()),
            }
            restrict_dir(path)
        }
        Err(e) => Err(e.into()),
    }
}

/// Data dir resolution order:
/// 1. `CORTEX_HOME`
/// 2. `XDG_DATA_HOME/cortex`
/// 3. `APPDATA/cortex` (Windows)
/// 4. `HOME/.local/share/cortex` (Linux) or `HOME/Library/Application Support/cortex` (macOS)
pub fn default_data_dir() -> PathBuf {
    if let Ok(v) = std::env::var("CORTEX_HOME") {
        let v = v.trim();
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    if let Ok(v) = std::env::var("XDG_DATA_HOME") {
        let v = v.trim();
        if !v.is_empty() {
            return PathBuf::from(v).join("cortex");
        }
    }
    if cfg!(windows)
        && let Ok(v) = std::env::var("APPDATA")
        && !v.trim().is_empty()
    {
        return PathBuf::from(v).join("cortex");
    }
    let home = std::env::var("HOME")
        .ok()
        .filter(|h| !h.trim().is_empty())
        .or_else(|| {
            std::env::var("USERPROFILE")
                .ok()
                .filter(|h| !h.trim().is_empty())
        });
    let Some(home) = home else {
        // Never silently write into the current directory (which may be a repo).
        return std::env::temp_dir().join("cortex-data");
    };
    if cfg!(target_os = "macos") {
        PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("cortex")
    } else {
        PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("cortex")
    }
}

/// Config root for user-level integration files.
pub fn user_config_root() -> PathBuf {
    if let Ok(v) = std::env::var("XDG_CONFIG_HOME")
        && !v.trim().is_empty()
    {
        return PathBuf::from(v);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".config")
}

pub fn home_dir() -> PathBuf {
    if let Ok(h) = std::env::var("HOME")
        && !h.trim().is_empty()
    {
        return PathBuf::from(h);
    }
    if let Ok(h) = std::env::var("USERPROFILE")
        && !h.trim().is_empty()
    {
        return PathBuf::from(h);
    }
    PathBuf::from(".")
}

/// Best-effort directory permissions. Never fails the caller on non-Unix.
pub fn restrict_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(path)?.permissions();
        perms.set_mode(0o700);
        std::fs::set_permissions(path, perms)?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub fn restrict_file(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(path)?.permissions();
        perms.set_mode(0o600);
        std::fs::set_permissions(path, perms)?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Resolve an existing workspace directory, following symlinks once at the root.
pub fn resolve_workspace(path: &Path) -> Result<PathBuf> {
    let canonical = std::fs::canonicalize(path).map_err(|e| {
        CortexError::InvalidInput(format!("workspace path is not accessible: {}", e))
    })?;
    if !canonical.is_dir() {
        return Err(CortexError::InvalidInput(
            "workspace path must be a directory".into(),
        ));
    }
    Ok(canonical)
}
