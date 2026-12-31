//! Files on their way from and to this machine.
//!
//! *Out:* the page asks for a ticket and opens it like any link, so that the
//! browser saves the file itself and can go on after a break. A ticket is good
//! for one file or folder, ends ten minutes after its last use and with the
//! sign-in that asked for it. The sign-in itself is never part of an address.
//!
//! *In:* in pieces, each in a request of its own. The server knows how much it
//! has, so a transfer goes on after a break or a restart. The file gets its name
//! only when it is whole.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::Context;
use rusqlite::OptionalExtension;
use serde::Serialize;
use tokio::sync::mpsc;

use crate::files::{self, FileError, Files, Result};
use crate::store::{ServerStore, now_ms, secret};

const TICKET_LIFE: Duration = Duration::from_secs(10 * 60);
const MAX_TICKETS: usize = 256;
/// An upload that nobody goes on with.
const UPLOAD_LIFE_MS: i64 = 24 * 60 * 60 * 1000;
/// Left free, so that an upload can not stop the machine.
const RESERVE: u64 = 256 * 1024 * 1024;
const PIECE: usize = 64 * 1024;

struct Ticket {
    path: PathBuf,
    device: i64,
    used: Instant,
}

#[derive(Default)]
pub struct Tickets(Mutex<HashMap<String, Ticket>>);

impl Tickets {
    pub fn give(&self, path: PathBuf, device: i64) -> anyhow::Result<String> {
        let name = secret()?;
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|_, t| t.used.elapsed() < TICKET_LIFE);
        if all.len() >= MAX_TICKETS {
            let oldest = all.iter().min_by_key(|(_, t)| t.used);
            let oldest = oldest.map(|(name, _)| name.clone());
            oldest.and_then(|name| all.remove(&name));
        }
        let used = Instant::now();
        let ticket = Ticket { path, device, used };
        all.insert(name.clone(), ticket);
        Ok(name)
    }

    /// The path, and the device that asked for it.
    pub fn take(&self, name: &str) -> Option<(PathBuf, i64)> {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let ticket = all.get_mut(name)?;
        if ticket.used.elapsed() >= TICKET_LIFE {
            return None;
        }
        ticket.used = Instant::now();
        Some((ticket.path.clone(), ticket.device))
    }
}

/// Changes when the content may have changed.
pub fn version(meta: &fs::Metadata) -> String {
    format!(
        "\"{:x}-{:x}-{:x}-{:x}-{:x}\"",
        meta.dev(),
        meta.ino(),
        meta.len(),
        meta.mtime(),
        meta.mtime_nsec()
    )
}

/// The first and the last byte of `Range`, if it asks for one part. The error
/// is a part that the file does not have.
pub(crate) fn part(range: &str, size: u64) -> std::result::Result<Option<(u64, u64)>, ()> {
    let Some((from, to)) = range.strip_prefix("bytes=").and_then(|r| r.split_once('-')) else {
        return Ok(None);
    };
    let number = |s: &str| s.trim().parse::<u64>().ok();
    let part = match (number(from), number(to)) {
        (Some(from), Some(to)) if from <= to => (from, to.min(size.saturating_sub(1))),
        (Some(from), None) if to.trim().is_empty() => (from, size.saturating_sub(1)),
        (None, Some(last)) if from.trim().is_empty() && last > 0 => {
            (size.saturating_sub(last), size.saturating_sub(1))
        }
        // Several parts, or nonsense: the whole file is a right answer, too.
        _ => return Ok(None),
    };
    if part.0 >= size {
        Err(())
    } else {
        Ok(Some(part))
    }
}

/// Writes into the connection from a thread of its own.
struct Pipe {
    way: mpsc::Sender<Vec<u8>>,
    waiting: Vec<u8>,
}

impl Write for Pipe {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.waiting.extend_from_slice(data);
        if self.waiting.len() >= PIECE {
            self.flush()?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.waiting.is_empty() {
            return Ok(());
        }
        let full = std::mem::take(&mut self.waiting);
        // The other side has left.
        let left = |_| io::ErrorKind::BrokenPipe.into();
        self.way.blocking_send(full).map_err(left)
    }
}

/// A folder as a ZIP file, made while it is sent. It is not made smaller: that
/// would cost an old computer more time than it saves.
pub fn zip(files: std::sync::Arc<Files>, folder: PathBuf) -> mpsc::Receiver<Vec<u8>> {
    let (way, out) = mpsc::channel(4);
    std::thread::spawn(move || {
        let mut pipe = Pipe {
            way,
            waiting: Vec::new(),
        };
        match write_zip(&files, &folder, &mut pipe) {
            // An empty piece: nothing is missing.
            Ok(()) => drop(pipe.way.blocking_send(Vec::new())),
            Err(e) => eprintln!("cortex-server: a folder was not sent whole: {e:#}"),
        }
    });
    out
}

fn write_zip(files: &Files, folder: &Path, pipe: &mut Pipe) -> anyhow::Result<()> {
    let mut zip = rawzip::ZipArchiveWriter::new(&mut *pipe);
    let above = folder.parent().unwrap_or(folder);
    let name = |path: &Path| {
        let inside = path.strip_prefix(above).unwrap_or(path);
        inside.to_string_lossy().into_owned()
    };
    let mut missing = String::new();
    let mut waiting = vec![folder.to_path_buf()];
    while let Some(folder) = waiting.pop() {
        let time = fs::metadata(&folder).map_or(0, |m| m.mtime());
        zip.new_dir(&*format!("{}/", name(&folder)))
            .last_modified(rawzip::time::UtcDateTime::from_unix(time))
            .create()?;
        let Ok(items) = fs::read_dir(&folder) else {
            missing += &format!("{}/\n", name(&folder));
            continue;
        };
        for item in items.flatten() {
            let path = item.path();
            let kind = item.file_type()?;
            if kind.is_dir() {
                if files.entry(&path).is_ok() {
                    waiting.push(path);
                }
                continue;
            }
            // A link would carry in files from elsewhere.
            let opened = if kind.is_file() {
                files.open(&path).ok()
            } else {
                None
            };
            let Some((mut file, meta)) = opened else {
                missing += &format!("{}\n", name(&path));
                continue;
            };
            let name = name(&path);
            let entry = zip
                .new_file(&*name)
                .unix_permissions(meta.mode() & 0o777)
                .last_modified(rawzip::time::UtcDateTime::from_unix(meta.mtime()));
            let (mut entry, config) = entry.start()?;
            let mut writer = config.wrap(&mut entry);
            io::copy(&mut file, &mut writer)?;
            let (_, end) = writer.finish()?;
            entry.finish(end)?;
        }
    }
    if !missing.is_empty() {
        let (mut entry, config) = zip.new_file("NOT-INCLUDED.txt").start()?;
        let mut writer = config.wrap(&mut entry);
        writer.write_all(b"Links, special files and what the server may not read:\n\n")?;
        writer.write_all(missing.as_bytes())?;
        let (_, end) = writer.finish()?;
        entry.finish(end)?;
    }
    zip.finish()?;
    pipe.flush()?;
    Ok(())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Upload {
    pub id: String,
    /// Bytes that are here.
    pub have: u64,
    /// The file has its name now.
    pub done: bool,
}

struct Waiting {
    part: PathBuf,
    target: PathBuf,
    size: u64,
    replace: bool,
}

/// The rights that a new file gets: those of its folder.
fn usual_mode(folder: &Path) -> Result<u32> {
    Ok(fs::metadata(folder)?.mode() & 0o666)
}

impl ServerStore {
    fn upload(&self, id: &str) -> Result<Waiting> {
        let row = self.conn().query_row(
            "SELECT part, target, size, replace FROM uploads WHERE id = ?1",
            [id],
            |r| {
                let path = |bytes| PathBuf::from(std::ffi::OsString::from_vec(bytes));
                Ok(Waiting {
                    part: path(r.get(0)?),
                    target: path(r.get(1)?),
                    size: r.get::<_, i64>(2)?.unsigned_abs(),
                    replace: r.get(3)?,
                })
            },
        );
        match row.optional() {
            Ok(Some(found)) => Ok(found),
            Ok(None) => Err(FileError::NotFound),
            Err(e) => Err(failed(e)),
        }
    }

    /// Begin a file of `size` bytes. An existing one is only replaced on wish.
    pub fn begin_upload(
        &self,
        files: &Files,
        folder: &Path,
        name: &str,
        size: u64,
        replace: bool,
    ) -> Result<Upload> {
        self.forget_old_uploads();
        let folder = files.real(folder)?;
        let target = folder.join(files::new_name(name)?);
        files.entry(&target)?;
        match fs::symlink_metadata(&target) {
            Ok(there) if !there.is_file() => return Err(FileError::Exists),
            Ok(_) if !replace => return Err(FileError::Exists),
            _ => {}
        }
        if files::free_space(&folder)? < size.saturating_add(RESERVE) {
            return Err(FileError::DiskFull);
        }
        let id = secret().map_err(failed)?;
        let part = folder.join(format!(".cortex-upload-{}", &id[..16]));
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&part)?;
        let row = rusqlite::params![
            id,
            part.as_os_str().as_bytes(),
            target.as_os_str().as_bytes(),
            i64::try_from(size).map_err(|_| FileError::DiskFull)?,
            replace,
            now_ms(),
        ];
        let kept = self.conn().execute(
            "INSERT INTO uploads(id, part, target, size, replace, touched_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            row,
        );
        if let Err(e) = kept {
            let _ = fs::remove_file(&part);
            return Err(failed(e));
        }
        self.add_to_upload(&id, 0, &[])
    }

    /// How far an upload is.
    pub fn upload_state(&self, id: &str) -> Result<Upload> {
        let have = fs::metadata(self.upload(id)?.part)?.len();
        Ok(Upload {
            id: id.to_string(),
            have,
            done: false,
        })
    }

    /// Add a piece. One that does not begin where the file ends is not taken;
    /// the answer says where to go on.
    pub fn add_to_upload(&self, id: &str, from: u64, piece: &[u8]) -> Result<Upload> {
        let up = self.upload(id)?;
        let mut file = OpenOptions::new().append(true).open(&up.part)?;
        // Two requests for one upload: the second waits and then starts wrong.
        file.lock()?;
        let mut have = file.metadata()?.len();
        let fits = from == have && have + piece.len() as u64 <= up.size;
        if fits && !piece.is_empty() {
            if let Err(e) = file.write_all(piece) {
                // A half piece would be taken for a whole one.
                let _ = file.set_len(have);
                return Err(e.into());
            }
            have += piece.len() as u64;
            let touched = "UPDATE uploads SET touched_at = ?2 WHERE id = ?1";
            let touched = self.conn().execute(touched, (id, now_ms()));
            touched.map_err(failed)?;
        }
        let done = have == up.size;
        if done {
            self.finish_upload(id, &up, &file)?;
        }
        Ok(Upload {
            id: id.to_string(),
            have,
            done,
        })
    }

    fn finish_upload(&self, id: &str, up: &Waiting, file: &File) -> Result<()> {
        let folder = up.target.parent().ok_or(FileError::NotAllowed)?;
        let earlier = fs::symlink_metadata(&up.target).ok();
        let mode = match &earlier {
            Some(earlier) => earlier.mode() & 0o777,
            None => usual_mode(folder)?,
        };
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        file.sync_all()?;
        if up.replace && earlier.is_some_and(|m| m.is_file()) {
            fs::rename(&up.part, &up.target)?;
        } else {
            files::rename_new(&up.part, &up.target)?;
        }
        // The new name has to survive a power cut as well.
        if let Ok(folder) = File::open(folder) {
            let _ = folder.sync_all();
        }
        let gone = self
            .conn()
            .execute("DELETE FROM uploads WHERE id = ?1", [id]);
        gone.map(|_| ()).map_err(failed)
    }

    pub fn end_upload(&self, id: &str) -> Result<()> {
        let up = self.upload(id)?;
        let _ = fs::remove_file(&up.part);
        let gone = self
            .conn()
            .execute("DELETE FROM uploads WHERE id = ?1", [id]);
        gone.map(|_| ()).map_err(failed)
    }

    fn forget_old_uploads(&self) {
        let old: rusqlite::Result<Vec<String>> = (|| {
            let conn = self.conn();
            let mut rows = conn.prepare("SELECT id FROM uploads WHERE touched_at < ?1")?;
            rows.query_map([now_ms() - UPLOAD_LIFE_MS], |r| r.get(0))?
                .collect()
        })();
        for id in old.unwrap_or_default() {
            let _ = self.end_upload(&id);
        }
    }

    /// Local time as the trash writes it down.
    pub fn local_time(&self) -> anyhow::Result<String> {
        let now = "SELECT strftime('%Y-%m-%dT%H:%M:%S', 'now', 'localtime')";
        let now = self.conn().query_row(now, [], |r| r.get(0));
        now.context("no time")
    }
}

fn failed(e: impl std::fmt::Display) -> FileError {
    eprintln!("cortex-server: upload: {e}");
    FileError::Failed
}

/// The file from `from` on.
pub fn from_byte(mut file: File, from: u64) -> io::Result<File> {
    if from > 0 {
        file.seek(SeekFrom::Start(from))?;
    }
    Ok(file)
}
