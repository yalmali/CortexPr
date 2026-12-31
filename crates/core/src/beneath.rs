//! File work that cannot leave the project folder. A path is checked for
//! links first, but a program running at the same time could put a link into
//! it between the check and the use, and an agent may be locked into a folder
//! while Cortex is not. On Linux the folder is therefore opened step by step
//! without following links and then held, so that a later change of the path
//! has no effect. Other systems have the check alone.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::Result;

/// The folder of a file, held open.
struct Held {
    /// Reaches the file through the held folder.
    path: PathBuf,
    #[cfg(target_os = "linux")]
    _folder: Option<std::os::fd::OwnedFd>,
}

#[cfg(target_os = "linux")]
fn hold(root: &Path, file: &Path, make: bool) -> io::Result<Held> {
    use rustix::fs::{CWD, Mode, OFlags, mkdirat, openat};
    use std::os::fd::AsRawFd;

    let outside = || io::Error::new(io::ErrorKind::InvalidInput, "not inside the project");
    let inner = file.strip_prefix(root).map_err(|_| outside())?;
    let name = inner.file_name().ok_or_else(outside)?;
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let mut folder = openat(CWD, root, flags, Mode::empty())?;
    for part in inner.parent().into_iter().flat_map(Path::components) {
        let std::path::Component::Normal(part) = part else {
            return Err(outside());
        };
        if make {
            match mkdirat(&folder, part, Mode::from_raw_mode(0o777)) {
                Ok(()) | Err(rustix::io::Errno::EXIST) => {}
                Err(why) => return Err(why.into()),
            }
        }
        folder = openat(&folder, part, flags | OFlags::NOFOLLOW, Mode::empty())?;
    }
    let through = PathBuf::from(format!("/proc/self/fd/{}", folder.as_raw_fd()));
    // A closed box may have no /proc.
    if !through.exists() {
        return Ok(Held {
            path: file.to_path_buf(),
            _folder: None,
        });
    }
    Ok(Held {
        path: through.join(name),
        _folder: Some(folder),
    })
}

#[cfg(not(target_os = "linux"))]
fn hold(_root: &Path, file: &Path, make: bool) -> io::Result<Held> {
    if make && let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    Ok(Held {
        path: file.to_path_buf(),
    })
}

/// One byte more than `max` means that the file is larger.
pub(crate) fn read(root: &Path, file: &Path, max: u64) -> Option<Vec<u8>> {
    let held = hold(root, file, false).ok()?;
    crate::hygiene::read_regular(&held.path, max)
}

/// Replace or create a file, with the folders it needs.
pub(crate) fn replace(root: &Path, file: &Path, bytes: &[u8], mode: Option<i64>) -> Result<()> {
    let held = hold(root, file, true)?;
    crate::config::atomic_replace(&held.path, bytes, mode)
}

pub(crate) fn remove(root: &Path, file: &Path) -> io::Result<()> {
    fs::remove_file(hold(root, file, false)?.path)
}

pub(crate) fn rename(root: &Path, old: &Path, new: &Path) -> io::Result<()> {
    let old = hold(root, old, false)?;
    fs::rename(&old.path, hold(root, new, true)?.path)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn a_link_in_the_path_leads_nowhere() {
        let dir = tempfile::tempdir().unwrap();
        let (root, other) = (dir.path().join("in"), dir.path().join("out"));
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("kept"), "kept").unwrap();
        fs::write(root.join("mine"), "mine").unwrap();
        symlink(&other, root.join("sub")).unwrap();
        let through = root.join("sub/kept");
        assert!(read(&root, &through, 100).is_none());
        assert!(replace(&root, &through, b"new", None).is_err());
        assert!(replace(&root, &root.join("sub/a/b"), b"new", None).is_err());
        assert!(remove(&root, &through).is_err());
        assert!(rename(&root, &root.join("mine"), &root.join("sub/mine")).is_err());
        assert!(read(&root, &root.join("../out/kept"), 100).is_none());
        assert_eq!(fs::read_dir(&other).unwrap().count(), 1);
        assert_eq!(fs::read_to_string(other.join("kept")).unwrap(), "kept");
    }

    /// The folder is held before the path is changed.
    #[test]
    fn a_folder_swapped_for_a_link_afterwards_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (root, other) = (dir.path().join("in"), dir.path().join("out"));
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::create_dir_all(&other).unwrap();
        let held = hold(&root, &root.join("sub/new"), false).unwrap();
        fs::rename(root.join("sub"), root.join("moved")).unwrap();
        symlink(&other, root.join("sub")).unwrap();
        crate::config::atomic_replace(&held.path, b"text", None).unwrap();
        assert_eq!(fs::read_dir(&other).unwrap().count(), 0);
        assert_eq!(fs::read_to_string(root.join("moved/new")).unwrap(), "text");
    }
}
