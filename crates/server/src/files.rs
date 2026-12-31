//! The files of the whole machine, as far as the user of the server may see
//! them.
//!
//! A path travels as its bytes in percent encoding, never as text: Linux allows
//! names that are no valid text, and such a file must still be found again.
//!
//! What this server keeps secret (its keys, its database) is left out, so that
//! a key that was typed in can not be fetched back with the file manager.

use std::ffi::OsStr;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, percent_encode};
use rustix::fs::{CWD, OFlags, RenameFlags, renameat_with};
use serde::Serialize;

/// Views of the kernel and devices. Reading some of them blocks or acts.
const NOT_FILES: [&str; 3] = ["/proc", "/sys", "/dev"];
const PAGE: usize = 500;
/// More than anybody reads; keeps a broken folder from filling the memory.
const MAX_ENTRIES: usize = 200_000;
const MAX_FOUND: usize = 200;
const LONGEST_SEARCH: Duration = Duration::from_secs(5);
/// Reading takes longer than looking at names.
const LONGEST_READING: Duration = Duration::from_secs(12);
/// Larger ones are data, logs or pictures of disks.
const MAX_SEARCHED: u64 = 5 * 1024 * 1024;
const SHOWN_LINE: usize = 200;
const MAX_TEXT: u64 = 256 * 1024;
const PLAIN: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'.')
    .remove(b'-')
    .remove(b'_')
    .remove(b'~');

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileError {
    NotFound,
    /// The user of the server has no right to do this.
    NoAccess,
    /// Something with this name is there already.
    Exists,
    /// A path that is none, a device, or a secret of this server.
    NotAllowed,
    /// The target lies on another disk.
    OtherDisk,
    /// Too many copies run at once.
    Busy,
    DiskFull,
    /// A folder where a file is needed, or the other way round.
    WrongKind,
    /// This disk has no place for a trash.
    NoTrash,
    Failed,
}

pub type Result<T> = std::result::Result<T, FileError>;

impl FileError {
    pub fn code(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::NoAccess => "no_access",
            Self::Exists => "exists",
            Self::NotAllowed => "not_allowed",
            Self::OtherDisk => "other_disk",
            Self::Busy => "busy",
            Self::DiskFull => "disk_full",
            Self::WrongKind => "wrong_kind",
            Self::NoTrash => "no_trash",
            Self::Failed => "failed",
        }
    }
}

impl From<io::Error> for FileError {
    fn from(e: io::Error) -> Self {
        use io::ErrorKind as Kind;
        match e.kind() {
            Kind::NotFound => Self::NotFound,
            Kind::PermissionDenied | Kind::ReadOnlyFilesystem => Self::NoAccess,
            Kind::AlreadyExists | Kind::DirectoryNotEmpty => Self::Exists,
            Kind::CrossesDevices => Self::OtherDisk,
            Kind::StorageFull | Kind::QuotaExceeded => Self::DiskFull,
            Kind::NotADirectory | Kind::IsADirectory => Self::WrongKind,
            Kind::InvalidInput | Kind::InvalidFilename => Self::NotAllowed,
            _ => {
                eprintln!("cortex-server: files: {e}");
                Self::Failed
            }
        }
    }
}

pub fn encode(path: &Path) -> String {
    percent_encode(path.as_os_str().as_bytes(), PLAIN).to_string()
}

/// A whole path without `.` and `..`, or nothing.
pub fn decode(text: &str) -> Result<PathBuf> {
    let bytes: Vec<u8> = percent_decode_str(text).collect();
    let path = PathBuf::from(std::ffi::OsString::from_vec(bytes));
    let whole = path
        .components()
        .all(|c| matches!(c, Component::RootDir | Component::Normal(_)));
    if path.is_absolute() && whole && !path.as_os_str().as_bytes().contains(&0) {
        Ok(path.components().collect())
    } else {
        Err(FileError::NotAllowed)
    }
}

/// A name that a person typed, for one file.
pub fn new_name(name: &str) -> Result<&str> {
    let name = name.trim();
    let plain = !name.is_empty()
        && name.len() <= 255
        && !matches!(name, "." | "..")
        && !name.chars().any(|c| c == '/' || c.is_control());
    plain.then_some(name).ok_or(FileError::NotAllowed)
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub path: String,
    /// `folder`, `file`, `link` or `other`.
    pub kind: &'static str,
    pub size: u64,
    /// Milliseconds since 1970.
    pub modified: i64,
    /// Rights as Linux counts them, for example 0o644.
    pub mode: u32,
    pub owner: u32,
    /// Where a link leads to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// Whether that is a folder, so that the page can open it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub leads_to_folder: bool,
}

pub fn modified(meta: &Metadata) -> i64 {
    let since = meta.modified().ok().map(|t| t.duration_since(UNIX_EPOCH));
    since.map_or(0, |d| d.map_or(0, |d| d.as_millis() as i64))
}

impl Entry {
    fn new(path: &Path, meta: &Metadata) -> Self {
        let kind = meta.file_type();
        let link = kind.is_symlink();
        Self {
            name: path
                .file_name()
                .unwrap_or(OsStr::new("/"))
                .to_string_lossy()
                .into_owned(),
            path: encode(path),
            kind: if kind.is_dir() {
                "folder"
            } else if kind.is_file() {
                "file"
            } else if link {
                "link"
            } else {
                "other"
            },
            size: if kind.is_file() { meta.len() } else { 0 },
            modified: modified(meta),
            mode: meta.mode() & 0o7777,
            owner: meta.uid(),
            target: link
                .then(|| fs::read_link(path).ok())
                .flatten()
                .map(|t| t.to_string_lossy().into_owned()),
            leads_to_folder: link && fs::metadata(path).is_ok_and(|m| m.is_dir()),
        }
    }
}

/// A file with the wanted text in it.
#[derive(Debug, Serialize, PartialEq)]
pub struct Hit {
    pub entry: Entry,
    pub line: usize,
    pub text: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    pub path: String,
    /// The same for reading.
    pub shown: String,
    pub parent: Option<String>,
    pub entries: Vec<Entry>,
    pub total: usize,
    /// Left out because their names begin with a dot.
    pub hidden: usize,
    /// Bytes that are free on this disk.
    pub free: u64,
}

pub struct Order<'a> {
    /// `name`, `size` or `modified`.
    pub sort: &'a str,
    pub turned: bool,
    /// Also names that begin with a dot.
    pub dots: bool,
}

pub struct Files {
    /// Folders and files that are never shown.
    secret: Vec<PathBuf>,
    /// Inside of these, but no secret.
    open: Vec<PathBuf>,
}

/// For comparing: `gunluk` also finds `Günlük`, whichever way it is written.
fn fold(text: &str) -> String {
    let letters = text.chars().flat_map(char::to_lowercase);
    letters
        .filter_map(|c| match c {
            'ı' | 'î' => Some('i'),
            'ç' => Some('c'),
            'ğ' => Some('g'),
            'ö' => Some('o'),
            'ş' => Some('s'),
            'ü' | 'û' => Some('u'),
            'â' => Some('a'),
            // Dots and tails that some systems write as letters of their own.
            '\u{300}'..='\u{36f}' => None,
            c => Some(c),
        })
        .collect()
}

/// The part of a long line that has the wanted text in it.
fn around(line: &str, wanted: &str) -> String {
    let line = line.trim();
    let letters: Vec<char> = line.chars().collect();
    if letters.len() <= SHOWN_LINE {
        return line.to_string();
    }
    let begins = |at: &usize| {
        let end = (at + SHOWN_LINE).min(letters.len());
        fold(&letters[*at..end].iter().collect::<String>()).contains(wanted)
    };
    let steps = (0..letters.len()).step_by(SHOWN_LINE / 2);
    let at = steps.into_iter().find(begins).unwrap_or(0);
    letters[at..].iter().take(SHOWN_LINE).collect()
}

impl Files {
    /// `server` is the folder of this program, `cortex` that of the memories.
    pub fn new(server: &Path, cortex: &Path) -> Self {
        // As the system names them: a link may lead there.
        let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let (server, cortex) = (real(server), real(cortex));
        Self {
            open: vec![server.join("backups"), server.join("exchange")],
            secret: vec![
                cortex.join("model-keys.json"),
                cortex.join("servers.json"),
                server,
                PathBuf::from(cortex_privd::account::WORK),
            ],
        }
    }

    /// Where the secrets of the server and of Cortex lie.
    pub fn secret(&self) -> &[PathBuf] {
        &self.secret
    }

    pub(crate) fn is_shown(&self, path: &Path) -> bool {
        let inside = |list: &[PathBuf]| list.iter().any(|p| path.starts_with(p));
        !NOT_FILES.iter().any(|p| path.starts_with(p))
            && (!inside(&self.secret) || inside(&self.open))
    }

    /// Where a folder or file really is. Links are followed.
    pub fn real(&self, path: &Path) -> Result<PathBuf> {
        let path = path.canonicalize()?;
        if self.is_shown(&path) {
            Ok(path)
        } else {
            Err(FileError::NotAllowed)
        }
    }

    /// The entry itself: its folder is followed, a link in the last place not.
    pub fn entry(&self, path: &Path) -> Result<PathBuf> {
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(FileError::NotAllowed);
        };
        let path = folder.canonicalize()?.join(name);
        if self.is_shown(&path) {
            Ok(path)
        } else {
            Err(FileError::NotAllowed)
        }
    }

    /// The same for a change. A folder around the secrets stays where it is:
    /// under another name they would not be recognised.
    pub fn changeable(&self, path: &Path) -> Result<PathBuf> {
        let path = self.entry(path)?;
        let around = self.secret.iter().any(|s| s.starts_with(&path));
        let system = NOT_FILES.iter().any(|s| Path::new(s).starts_with(&path));
        if around || system {
            return Err(FileError::NotAllowed);
        }
        fs::symlink_metadata(&path)?;
        Ok(path)
    }

    pub fn list(&self, path: &Path, from: usize, order: &Order) -> Result<Listing> {
        let Order { sort, turned, dots } = *order;
        let path = self.real(path)?;
        let mut found = Vec::new();
        let mut hidden = 0;
        for item in fs::read_dir(&path)?.take(MAX_ENTRIES) {
            let Ok(item) = item else { continue };
            let full = item.path();
            // Gone since the folder was read, or a secret: left out.
            if let Ok(meta) = fs::symlink_metadata(&full)
                && self.is_shown(&full)
            {
                if !dots && item.file_name().as_bytes().starts_with(b".") {
                    hidden += 1;
                } else {
                    found.push((full, meta));
                }
            }
        }
        let total = found.len();
        let name = |p: &Path| p.file_name().map(|n| fold(&n.to_string_lossy()));
        match sort {
            "size" => found.sort_by_key(|(_, m)| m.len()),
            "modified" => found.sort_by_key(|(_, m)| modified(m)),
            _ => found.sort_by_cached_key(|(p, _)| name(p)),
        }
        if turned {
            found.reverse();
        }
        // Folders stay first in every order.
        found.sort_by_key(|(_, m)| !m.is_dir());
        let entries = found.iter().skip(from).take(PAGE);
        Ok(Listing {
            shown: path.to_string_lossy().into_owned(),
            parent: path.parent().map(encode),
            entries: entries.map(|(p, m)| Entry::new(p, m)).collect(),
            total,
            hidden,
            free: free_space(&path)?,
            path: encode(&path),
        })
    }

    /// Open a file for reading. Never a device or a pipe, which could block.
    pub fn open(&self, path: &Path) -> Result<(File, Metadata)> {
        let path = self.real(path)?;
        let file = OpenOptions::new()
            .read(true)
            // The last part was no link a moment ago and must not be one now.
            .custom_flags((OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::NOFOLLOW).bits() as i32)
            .open(&path)?;
        let meta = file.metadata()?;
        if meta.is_file() {
            Ok((file, meta))
        } else {
            Err(FileError::WrongKind)
        }
    }

    /// The beginning of a text file, and whether that is all of it. None if it
    /// is no text.
    pub fn text(&self, path: &Path) -> Result<Option<(String, bool)>> {
        let (file, meta) = self.open(path)?;
        let mut data = Vec::new();
        file.take(MAX_TEXT).read_to_end(&mut data)?;
        let whole = meta.len() <= MAX_TEXT;
        if data.contains(&0) {
            return Ok(None);
        }
        let text = match String::from_utf8(data) {
            Ok(text) => text,
            // Cut in the middle of a letter.
            Err(e) if !whole && e.utf8_error().valid_up_to() + 4 > MAX_TEXT as usize => {
                String::from_utf8_lossy(&e.as_bytes()[..e.utf8_error().valid_up_to()]).into_owned()
            }
            Err(_) => return Ok(None),
        };
        Ok(Some((text, whole)))
    }

    pub fn new_folder(&self, parent: &Path, name: &str) -> Result<PathBuf> {
        let parent = self.real(parent)?;
        let path = parent.join(new_name(name)?);
        if !self.is_shown(&path) {
            return Err(FileError::NotAllowed);
        }
        let mode = fs::metadata(&parent)?.mode() & 0o777;
        fs::DirBuilder::new().mode(mode).create(&path)?;
        Ok(path)
    }

    /// Rename or move. Never over something that is there.
    pub fn rename(&self, from: &Path, folder: &Path, name: &str) -> Result<PathBuf> {
        let from = self.changeable(from)?;
        let to = self.real(folder)?.join(new_name(name)?);
        if !self.is_shown(&to) || to.starts_with(&from) && to != from {
            return Err(FileError::NotAllowed);
        }
        rename_new(&from, &to)?;
        Ok(to)
    }

    /// Entries below `folder` whose name contains `wanted`. The second value
    /// says whether everything was looked at.
    pub fn find(&self, folder: &Path, wanted: &str) -> Result<(Vec<Entry>, bool)> {
        let wanted = fold(wanted.trim());
        self.walk(folder, LONGEST_SEARCH, |path, item| {
            let name = fold(&item.file_name().to_string_lossy());
            let meta = || fs::symlink_metadata(path).ok();
            let meta = name.contains(&wanted).then(meta)??;
            Some(Entry::new(path, &meta))
        })
    }

    /// Text files below `folder` with `wanted` in them, each with the first
    /// line that has it.
    pub fn search(&self, folder: &Path, wanted: &str) -> Result<(Vec<Hit>, bool)> {
        let wanted = fold(wanted.trim());
        if wanted.is_empty() {
            return Ok((Vec::new(), true));
        }
        self.walk(folder, LONGEST_READING, |path, item| {
            if !item.file_type().is_ok_and(|t| t.is_file()) {
                return None;
            }
            let (file, meta) = self.open(path).ok()?;
            if meta.len() > MAX_SEARCHED {
                return None;
            }
            let mut data = Vec::new();
            file.take(MAX_SEARCHED).read_to_end(&mut data).ok()?;
            if data.contains(&0) {
                return None;
            }
            let text = String::from_utf8_lossy(&data);
            let mut lines = text.lines().enumerate();
            let (at, line) = lines.find(|(_, line)| fold(line).contains(&wanted))?;
            Some(Hit {
                entry: Entry::new(path, &meta),
                line: at + 1,
                text: around(line, &wanted),
            })
        })
    }

    /// Everything below a folder, until enough is found or it took too long.
    fn walk<T>(
        &self,
        folder: &Path,
        longest: Duration,
        mut look: impl FnMut(&Path, &fs::DirEntry) -> Option<T>,
    ) -> Result<(Vec<T>, bool)> {
        let started = Instant::now();
        let mut found = Vec::new();
        // Near ones first.
        let mut waiting = std::collections::VecDeque::from([self.real(folder)?]);
        while let Some(folder) = waiting.pop_front() {
            let Ok(items) = fs::read_dir(&folder) else {
                continue;
            };
            for item in items.flatten() {
                if found.len() == MAX_FOUND || started.elapsed() > longest {
                    return Ok((found, false));
                }
                let path = item.path();
                if !self.is_shown(&path) {
                    continue;
                }
                found.extend(look(&path, &item));
                if item.file_type().is_ok_and(|t| t.is_dir()) {
                    waiting.push_back(path);
                }
            }
        }
        Ok((found, true))
    }

    /// Delete for good, a folder with everything in it.
    pub fn delete(&self, path: &Path) -> Result<()> {
        remove(&self.changeable(path)?)
    }
}

pub fn remove(path: &Path) -> Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        // Does not follow links that lie in the folder.
        fs::remove_dir_all(path)?;
    } else {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// Rename in one step, and only if nothing has the new name.
pub fn rename_new(from: &Path, to: &Path) -> Result<()> {
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)
        .map_err(|e| FileError::from(io::Error::from(e)))
}

pub fn free_space(path: &Path) -> Result<u64> {
    let disk = rustix::fs::statvfs(path).map_err(io::Error::from)?;
    Ok(disk.f_bavail * disk.f_frsize)
}
