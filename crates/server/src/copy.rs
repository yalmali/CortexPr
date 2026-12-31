//! Copying on the server, and moving to another disk, in the background.
//!
//! The copy grows under a hidden name beside its place and gets its real name
//! when it is complete, so a half one is never taken for the whole. What was
//! moved is deleted only after its copy is safely on the disk.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;

use crate::files::{FileError, Files, Result, free_space, new_name, remove, rename_new};

const PIECE: usize = 1024 * 1024;
const MAX_AT_ONCE: usize = 3;
/// Ended ones that are still listed.
const MAX_KEPT: usize = 20;

struct Copy {
    id: u64,
    name: String,
    moves: bool,
    size: AtomicU64,
    have: AtomicU64,
    stop: AtomicBool,
    /// `running`, `done`, `stopped`, `changed`, or the code of an error.
    state: Mutex<&'static str>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Row {
    pub id: u64,
    pub name: String,
    pub moves: bool,
    pub size: u64,
    pub have: u64,
    pub state: &'static str,
}

#[derive(Default)]
pub struct Copies {
    all: Mutex<Vec<Arc<Copy>>>,
    last: AtomicU64,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Bytes below a path. Links count nothing; what is no file cannot be copied.
fn measure(files: &Files, path: &Path) -> Result<u64> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() {
        let mut size = 0;
        for item in fs::read_dir(path)? {
            size += measure(files, &item?.path())?;
        }
        return Ok(size);
    }
    match () {
        // Left out, a secret would be lost when its folder is moved.
        () if !files.is_shown(path) => Err(FileError::NotAllowed),
        () if meta.is_symlink() => Ok(0),
        () if meta.is_file() => Ok(meta.len()),
        () => Err(FileError::WrongKind),
    }
}

impl Copy {
    /// False if it was stopped.
    fn tree(&self, files: &Files, from: &Path, to: &Path) -> Result<bool> {
        if self.stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let meta = fs::symlink_metadata(from)?;
        if !files.is_shown(from) {
            return Err(FileError::NotAllowed);
        }
        if meta.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(from)?, to)?;
            return Ok(true);
        }
        if meta.is_dir() {
            // Only for the owner until everything in it has its rights.
            fs::DirBuilder::new().mode(0o700).create(to)?;
            for item in fs::read_dir(from)? {
                let item = item?;
                if !self.tree(files, &item.path(), &to.join(item.file_name()))? {
                    return Ok(false);
                }
            }
            let folder = File::open(to)?;
            folder.set_permissions(meta.permissions())?;
            folder.set_modified(meta.modified()?)?;
            folder.sync_all()?;
            return Ok(true);
        }
        let (mut source, meta) = files.open(from)?;
        let mut target = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(to)?;
        target.set_permissions(fs::Permissions::from_mode(0o600))?;
        // On btrfs and XFS both can share their data: at once and without room.
        if rustix::fs::ioctl_ficlone(&target, &source).is_ok() {
            self.have.fetch_add(meta.len(), Ordering::Relaxed);
        } else {
            let mut piece = vec![0; PIECE];
            loop {
                if self.stop.load(Ordering::Relaxed) {
                    return Ok(false);
                }
                let n = source.read(&mut piece)?;
                if n == 0 {
                    break;
                }
                target.write_all(&piece[..n])?;
                self.have.fetch_add(n as u64, Ordering::Relaxed);
            }
        }
        target.set_permissions(meta.permissions())?;
        target.set_modified(meta.modified()?)?;
        target.sync_all()?;
        Ok(true)
    }

    fn work(&self, files: &Files, from: &Path, to: &Path) -> Result<&'static str> {
        let size = measure(files, from)?;
        self.size.store(size, Ordering::Relaxed);
        let folder = to.parent().ok_or(FileError::NotAllowed)?;
        let part = folder.join(format!(".cortex-copy-{}-{}", std::process::id(), self.id));
        let copied = self.tree(files, from, &part).and_then(|whole| {
            if whole {
                rename_new(&part, to)?;
                File::open(folder)?.sync_all()?;
            }
            Ok(whole)
        });
        if !matches!(copied, Ok(true)) {
            let _ = remove(&part);
            return copied.map(|_| "stopped");
        }
        if self.moves {
            // Written to in the meantime: deleting it would lose that.
            if measure(files, from)? != self.have.load(Ordering::Relaxed) {
                return Ok("changed");
            }
            files.delete(from)?;
        }
        Ok("done")
    }
}

impl Copies {
    /// Begin to copy `from` into `folder`. Never over something that is there.
    pub fn start(
        &self,
        files: &Arc<Files>,
        from: &Path,
        folder: &Path,
        name: &str,
        moves: bool,
    ) -> Result<u64> {
        let from = if moves {
            files.changeable(from)?
        } else {
            files.entry(from)?
        };
        let folder = files.real(folder)?;
        let to: PathBuf = folder.join(new_name(name)?);
        let inside = folder.starts_with(&from) && fs::symlink_metadata(&from)?.is_dir();
        if inside || !files.is_shown(&to) {
            return Err(FileError::NotAllowed);
        }
        if fs::symlink_metadata(&to).is_ok() {
            return Err(FileError::Exists);
        }
        let mut all = locked(&self.all);
        let runs = |c: &&Arc<Copy>| *locked(&c.state) == "running";
        if all.iter().filter(runs).count() >= MAX_AT_ONCE {
            return Err(FileError::Busy);
        }
        if all.len() >= MAX_KEPT {
            all.retain(|c| *locked(&c.state) == "running");
        }
        // The one with a known size can be refused before it fills the disk.
        let meta = fs::symlink_metadata(&from)?;
        if meta.is_file() && meta.len() > free_space(&folder)? {
            return Err(FileError::DiskFull);
        }
        let copy = Arc::new(Copy {
            id: self.last.fetch_add(1, Ordering::Relaxed) + 1,
            name: name.to_string(),
            moves,
            size: AtomicU64::new(0),
            have: AtomicU64::new(0),
            stop: AtomicBool::new(false),
            state: Mutex::new("running"),
        });
        all.push(copy.clone());
        let (id, files) = (copy.id, files.clone());
        std::thread::spawn(move || {
            let ended = copy.work(&files, &from, &to);
            *locked(&copy.state) = ended.unwrap_or_else(|e| e.code());
        });
        Ok(id)
    }

    pub fn list(&self) -> Vec<Row> {
        let row = |c: &Arc<Copy>| Row {
            id: c.id,
            name: c.name.clone(),
            moves: c.moves,
            size: c.size.load(Ordering::Relaxed),
            have: c.have.load(Ordering::Relaxed),
            state: *locked(&c.state),
        };
        locked(&self.all).iter().map(row).collect()
    }

    /// Stop one that runs, or forget one that ended.
    pub fn stop(&self, id: u64) {
        let mut all = locked(&self.all);
        all.retain(|c| c.id != id || *locked(&c.state) == "running");
        if let Some(copy) = all.iter().find(|c| c.id == id) {
            copy.stop.store(true, Ordering::Relaxed);
        }
    }
}
