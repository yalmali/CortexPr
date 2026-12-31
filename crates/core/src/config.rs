#[cfg(windows)]
use std::fs;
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

pub fn ensure_private_dir(path: &Path) -> Result<()> {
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
    data_dir_from(|name| std::env::var(name).ok())
}

/// [`default_data_dir`] with the environment as an argument.
pub fn data_dir_from(var: impl Fn(&str) -> Option<String>) -> PathBuf {
    if let Some(v) = var("CORTEX_HOME") {
        let v = v.trim();
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    if let Some(v) = var("XDG_DATA_HOME") {
        let v = v.trim();
        if !v.is_empty() {
            return PathBuf::from(v).join("cortex");
        }
    }
    if cfg!(windows)
        && let Some(v) = var("APPDATA")
        && !v.trim().is_empty()
    {
        return PathBuf::from(v).join("cortex");
    }
    let home = var("HOME")
        .filter(|h| !h.trim().is_empty())
        .or_else(|| var("USERPROFILE").filter(|h| !h.trim().is_empty()))
        .or_else(windows_home_from_drive);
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
    home_dir().join(".config")
}

fn windows_home_from_drive() -> Option<String> {
    #[cfg(windows)]
    {
        let drive = std::env::var("HOMEDRIVE")
            .ok()
            .filter(|v| !v.trim().is_empty())?;
        let path = std::env::var("HOMEPATH")
            .ok()
            .filter(|v| !v.trim().is_empty())?;
        Some(format!("{}{}", drive.trim(), path.trim()))
    }
    #[cfg(not(windows))]
    None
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
    if let Some(home) = windows_home_from_drive() {
        return PathBuf::from(home);
    }
    // Never the current folder: files of a repository would count as the user's
    // own skills and settings.
    PathBuf::from("/nonexistent")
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

/// Strip the Windows verbatim prefix (`\\?\` / `\\?\UNC\`) from a path so it
/// matches ordinary user-supplied paths when persisted, compared or shown.
pub fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        let units: Vec<u16> = path.as_os_str().encode_wide().collect();
        let unc: Vec<u16> = r"\\?\UNC\".encode_utf16().collect();
        let verbatim: Vec<u16> = r"\\?\".encode_utf16().collect();
        if units.starts_with(&unc) {
            let mut out: Vec<u16> = r"\\".encode_utf16().collect();
            out.extend_from_slice(&units[unc.len()..]);
            return PathBuf::from(std::ffi::OsString::from_wide(&out));
        }
        if units.starts_with(&verbatim) && units.len() > verbatim.len() {
            return PathBuf::from(std::ffi::OsString::from_wide(&units[verbatim.len()..]));
        }
    }
    path
}

/// Prevent console-subsystem helpers spawned from the GUI from flashing a
/// console window on Windows. No-op on other platforms.
pub fn hide_console_window(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_UNICODE_ENVIRONMENT: u32 = 0x0000_0400;
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

/// Canonicalize a path, normalizing away the Windows verbatim prefix.
pub fn canonicalize_path(path: &Path) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(path).map(strip_verbatim_prefix)
}

#[cfg(windows)]
pub(crate) fn pin_windows_directories(path: &Path) -> std::io::Result<Vec<fs::File>> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    let mut directories = Vec::new();
    for component in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if !component.has_root() {
            continue;
        }
        let directory = fs::OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
            // Hold each directory without FILE_SHARE_DELETE so the next open
            // resolves through the same chain.
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(component)?;
        let meta = directory.metadata()?;
        if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(std::io::Error::other(
                "expected a directory without a reparse point",
            ));
        }
        directories.push(directory);
    }
    Ok(directories)
}

#[cfg(windows)]
pub(crate) fn windows_directory_owned_by_caller(path: &Path) -> std::io::Result<bool> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{CheckTokenMembership, OWNER_SECURITY_INFORMATION};
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, READ_CONTROL};

    let file = fs::OpenOptions::new()
        .access_mode(READ_CONTROL)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let mut owner = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: the directory is already pinned and the owner SID is used
    // only while its returned security descriptor is live.
    unsafe {
        let error = GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        );
        if error != 0 {
            return Err(std::io::Error::from_raw_os_error(error as i32));
        }
        let mut member = 0;
        let result = if CheckTokenMembership(null_mut(), owner, &mut member) == 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(member != 0)
        };
        LocalFree(descriptor);
        result
    }
}

#[cfg(windows)]
pub(crate) fn windows_backup_permissions(
    path: &Path,
    directory: bool,
    create: bool,
) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, SECURITY_ATTRIBUTES,
        SetFileSecurityW,
    };
    use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;

    // Protect the DACL from inheritance. OW is the file or directory's owner.
    // Apply this before the staging path contains database pages.
    let rights = if directory {
        "D:P(A;OICI;GA;;;OW)"
    } else {
        "D:P(A;;GA;;;OW)"
    };
    let sddl: Vec<u16> = rights.encode_utf16().chain([0]).collect();
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut descriptor = null_mut();
    // SAFETY: both UTF-16 inputs are NUL-terminated, and the converted
    // descriptor is freed exactly once after the filesystem call.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        let success = if create {
            let attributes = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            CreateDirectoryW(path.as_ptr(), &attributes)
        } else {
            SetFileSecurityW(
                path.as_ptr(),
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                descriptor,
            )
        };
        let result = if success == 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(())
        };
        LocalFree(descriptor);
        result
    }
}

/// Resolve an existing workspace directory, following symlinks once at the root.
pub fn resolve_workspace(path: &Path) -> Result<PathBuf> {
    let canonical = canonicalize_path(path).map_err(|e| {
        CortexError::InvalidInput(format!("workspace path is not accessible: {}", e))
    })?;
    if !canonical.is_dir() {
        return Err(CortexError::InvalidInput(
            "workspace path must be a directory".into(),
        ));
    }
    Ok(canonical)
}

/// Write a private sibling and replace in one rename. Never unlink the
/// destination first. Flush and permission errors leave the original intact.
pub(crate) fn atomic_replace(path: &Path, bytes: &[u8], mode: Option<i64>) -> Result<()> {
    use std::fs;
    use std::io::Write;
    let parent = path
        .parent()
        .ok_or_else(|| CortexError::validation("invalid file path"))?;
    let tmp = parent.join(format!(".cortex-tmp-{}", crate::ids::new_id("w")?));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = mode;
    let mut file = options.open(&tmp)?;
    let mut write_result = file.write_all(bytes);
    #[cfg(unix)]
    if write_result.is_ok()
        && let Some(mode) = mode
    {
        use std::os::unix::fs::PermissionsExt;
        write_result = file.set_permissions(fs::Permissions::from_mode((mode & 0o777) as u32));
    }
    if write_result.is_ok() {
        write_result = file.sync_all();
    }
    // Close the handle before cleanup (Windows cannot unlink an open file),
    // even when an earlier write/permission/sync step failed.
    drop(file);
    let result = match write_result {
        Ok(()) => fs::rename(&tmp, path),
        Err(e) => Err(e),
    };
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    Ok(result?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_existing_and_cleanup_failed_rename() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("file");
        std::fs::write(&target, b"old").unwrap();
        atomic_replace(&target, b"new", None).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        let occupied = dir.path().join("occupied");
        std::fs::create_dir(&occupied).unwrap();
        assert!(atomic_replace(&occupied, b"no", None).is_err());
        assert!(occupied.is_dir());
        assert_eq!(dir.path().read_dir().unwrap().count(), 2);
    }

    #[cfg(windows)]
    #[test]
    fn strips_windows_verbatim_prefixes_including_non_utf8_units() {
        use std::ffi::OsString;
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"\\?\C:\Users\İ\repo")),
            PathBuf::from(r"C:\Users\İ\repo")
        );
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"\\?\UNC\server\share\dir")),
            PathBuf::from(r"\\server\share\dir")
        );
        let mut wide: Vec<u16> = r"\\?\C:\data\".encode_utf16().collect();
        wide.push(0xD800); // unpaired surrogate: not valid UTF-8/UTF-16 scalar
        let raw = PathBuf::from(OsString::from_wide(&wide));
        let stripped = strip_verbatim_prefix(raw);
        assert_eq!(
            stripped.as_os_str().encode_wide().collect::<Vec<u16>>(),
            r"C:\data\"
                .encode_utf16()
                .chain(std::iter::once(0xD800))
                .collect::<Vec<u16>>()
        );
    }
}
