//! The trash of the system (freedesktop.org, version 1.0), the same that file
//! managers use: what is thrown away here is seen there and the other way round.
//!
//! Each disk has a trash of its own, so that throwing away a large folder only
//! renames it.

use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use percent_encoding::percent_decode_str;
use serde::Serialize;

use crate::files::{FileError, Files, Result, encode, remove, rename_new};

pub struct Trash {
    /// The one in the home folder, for everything on the same disk.
    home: PathBuf,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Thrown {
    /// Path of the thing in the trash, which names it.
    pub path: String,
    /// Where it was.
    pub from: String,
    pub folder: bool,
    pub size: u64,
    /// As it was written down: local time without a zone.
    pub deleted: String,
}

/// The folder where the disk of this path begins.
fn top_of_disk(path: &Path) -> Result<PathBuf> {
    let disk = fs::symlink_metadata(path)?.dev();
    let same = |p: &&Path| fs::symlink_metadata(p).is_ok_and(|m| m.dev() == disk);
    let top = path.ancestors().skip(1).take_while(same).last();
    top.map(Path::to_path_buf).ok_or(FileError::NoTrash)
}

/// A folder of our own that is really a folder: others may write beside it.
fn own_folder(path: &Path) -> bool {
    let made = fs::DirBuilder::new().mode(0o700).create(path);
    let own = rustix::process::geteuid().as_raw();
    made.is_ok() || fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && m.uid() == own)
}

fn with_end(name: &OsStr, end: &str) -> OsString {
    let mut name = name.to_os_string();
    name.push(end);
    name
}

impl Trash {
    /// `data` is where programs of this user keep data.
    pub fn new(data: &Path) -> Self {
        Self {
            home: data.join("Trash"),
        }
    }

    fn on_disk(top: &Path) -> PathBuf {
        top.join(format!(".Trash-{}", rustix::process::geteuid().as_raw()))
    }

    /// The trash for this path, and the top of the disk if it lies there.
    fn place(&self, path: &Path) -> Result<(PathBuf, Option<PathBuf>)> {
        let parent = self.home.parent().ok_or(FileError::NoTrash)?;
        fs::create_dir_all(parent)?;
        if fs::metadata(parent)?.dev() == fs::symlink_metadata(path)?.dev() {
            return Ok((self.home.clone(), None));
        }
        let top = top_of_disk(path)?;
        Ok((Self::on_disk(&top), Some(top)))
    }

    /// `now` is the local time, `2026-12-30T18:05:00`.
    pub fn throw(&self, files: &Files, path: &Path, now: &str) -> Result<()> {
        let path = files.changeable(path)?;
        let (trash, top) = self.place(&path)?;
        let (kept, notes) = (trash.join("files"), trash.join("info"));
        if path.starts_with(&trash) || trash.starts_with(&path) {
            return Err(FileError::NotAllowed);
        }
        if ![&trash, &kept, &notes].iter().all(|f| own_folder(f)) {
            return Err(FileError::NoTrash);
        }
        let from = match &top {
            Some(top) => path.strip_prefix(top).unwrap_or(&path),
            None => &path,
        };
        let note = format!("[Trash Info]\nPath={}\nDeletionDate={now}\n", encode(from));
        let name = path.file_name().ok_or(FileError::NotAllowed)?;
        for count in 0..10_000 {
            let name = match count {
                0 => name.to_os_string(),
                n => with_end(name, &format!(".{n}")),
            };
            let note_path = notes.join(with_end(&name, ".trashinfo"));
            // The note first and only if it is new: that reserves the name.
            let made = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&note_path);
            let mut file = match made {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            };
            let moved = file
                .write_all(note.as_bytes())
                .and_then(|()| file.sync_all())
                .map_err(FileError::from)
                .and_then(|()| rename_new(&path, &kept.join(&name)));
            match moved {
                Ok(()) => return Ok(()),
                Err(e) => {
                    let _ = fs::remove_file(&note_path);
                    if e != FileError::Exists {
                        // For example a folder that is a disk of its own.
                        return Err(match e {
                            FileError::OtherDisk => FileError::NoTrash,
                            e => e,
                        });
                    }
                }
            }
        }
        Err(FileError::Exists)
    }

    /// Every trash of this user: at home and on the other disks.
    fn all(&self) -> Vec<(PathBuf, Option<PathBuf>)> {
        let mut all = vec![(self.home.clone(), None)];
        for disk in crate::machine::disks() {
            let top = PathBuf::from(disk.folder);
            let trash = Self::on_disk(&top);
            if fs::symlink_metadata(&trash).is_ok_and(|m| m.is_dir()) {
                all.push((trash, Some(top)));
            }
        }
        all
    }

    /// Where the thing was, and when it was thrown away.
    fn note(trash: &Path, top: Option<&Path>, name: &OsStr) -> Option<(PathBuf, String)> {
        let path = trash.join("info").join(with_end(name, ".trashinfo"));
        let text = fs::read_to_string(path).ok()?;
        let value = |key: &str| text.lines().find_map(|l| l.strip_prefix(key));
        let from: Vec<u8> = percent_decode_str(value("Path=")?).collect();
        let from = PathBuf::from(<OsString as std::os::unix::ffi::OsStringExt>::from_vec(
            from,
        ));
        let from = match top {
            Some(top) => top.join(from),
            None => from,
        };
        Some((from, value("DeletionDate=").unwrap_or_default().to_string()))
    }

    /// The newest first.
    pub fn list(&self) -> Vec<Thrown> {
        let mut found = Vec::new();
        for (trash, top) in self.all() {
            let Ok(items) = fs::read_dir(trash.join("files")) else {
                continue;
            };
            for item in items.flatten() {
                let Ok(meta) = fs::symlink_metadata(item.path()) else {
                    continue;
                };
                let note = Self::note(&trash, top.as_deref(), &item.file_name());
                let (from, deleted) = note.unwrap_or_default();
                found.push(Thrown {
                    path: encode(&item.path()),
                    from: from.to_string_lossy().into_owned(),
                    folder: meta.is_dir(),
                    size: if meta.is_file() { meta.len() } else { 0 },
                    deleted,
                });
            }
        }
        found.sort_by(|a, b| b.deleted.cmp(&a.deleted));
        found
    }

    /// The trash, its top and the name of a thing that lies in it.
    fn found(&self, path: &Path) -> Result<(PathBuf, Option<PathBuf>, OsString)> {
        let name = path.file_name().ok_or(FileError::NotFound)?;
        self.all()
            .into_iter()
            .find(|(trash, _)| path.parent() == Some(&trash.join("files")))
            .map(|(trash, top)| (trash, top, name.to_os_string()))
            .ok_or(FileError::NotFound)
    }

    /// Put it back where it was. Never over something that is there now.
    pub fn restore(&self, files: &Files, path: &Path) -> Result<PathBuf> {
        let (trash, top, name) = self.found(path)?;
        let (from, _) = Self::note(&trash, top.as_deref(), &name).ok_or(FileError::NotFound)?;
        let to = files.entry(&from)?;
        rename_new(path, &to)?;
        let _ = fs::remove_file(trash.join("info").join(with_end(&name, ".trashinfo")));
        Ok(to)
    }

    /// Delete one thing in the trash for good.
    pub fn delete(&self, path: &Path) -> Result<()> {
        let (trash, _, name) = self.found(path)?;
        remove(path)?;
        let _ = fs::remove_file(trash.join("info").join(with_end(&name, ".trashinfo")));
        Ok(())
    }
}
