//! `server.db`: signed-in devices, one-time links, settings and chats.
//!
//! Only hashes are stored: who reads the file cannot sign in with it. Who can
//! write it is the owner, so a one-time link made on the command line is
//! trusted because it arrives through this file. The commands of the terminal
//! use a key in the same private folder; it is new at each start of the server.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use cortex_privd::account::{self, is_apart};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

const SCHEMA: i64 = 12;
const LINK_LIFE: Duration = Duration::from_secs(10 * 60);
/// A device that was not used for this long has to sign in again.
const DEVICE_LIFE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const TERMINAL_KEY: &str = "terminal-key";
const MAX_NAME_CHARS: usize = 60;

pub struct ServerStore {
    conn: Mutex<Connection>,
    /// Hash of the key for the commands of the terminal.
    terminal: OnceLock<String>,
    dir: PathBuf,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: i64,
    pub name: String,
    pub created_at: i64,
    pub last_seen: i64,
    /// Whose it is; empty for the owner's own.
    pub person: String,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Backup {
    pub name: String,
    pub bytes: u64,
    pub created_at: i64,
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// 256 random bits as text.
pub(crate) fn secret() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("no random numbers: {e}"))?;
    Ok(hex(&bytes))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hash(secret: &str) -> String {
    hex(&Sha256::digest(secret.as_bytes()))
}

/// Folder of the server, private to its owner.
pub fn private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("cannot create {}", dir.display()))?;
    // With a system user the folder belongs to that, and is closed by its group.
    if !is_apart() {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Held while a server runs or its data is replaced. The holder writes its
/// process id into the file.
pub fn lock(dir: &Path) -> Result<Option<File>> {
    private_dir(dir)?;
    let file = File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .open(dir.join("lock"))?;
    match file.try_lock() {
        Ok(()) => {
            file.set_len(0)?;
            write!(&file, "{}", std::process::id())?;
            Ok(Some(file))
        }
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

/// Key for the commands of the terminal, as the running server left it.
pub fn terminal_key(dir: &Path) -> Result<String> {
    let path = dir.join(TERMINAL_KEY);
    std::fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))
}

impl ServerStore {
    /// Let the owner's terminal ask this server while it runs.
    pub fn allow_terminal(&self) -> Result<()> {
        // Created for the owner only (0600), like every file of `tempfile`.
        let mut file = tempfile::NamedTempFile::new_in(&self.dir)?;
        let key = secret()?;
        file.write_all(key.as_bytes())?;
        file.persist(self.dir.join(TERMINAL_KEY))?;
        let _ = self.terminal.set(hash(&key));
        Ok(())
    }

    pub fn open(dir: &Path) -> Result<Self> {
        private_dir(dir)?;
        let mut conn = Connection::open(dir.join("server.db"))?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA foreign_keys = ON;
             PRAGMA secure_delete = ON;",
        )?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > SCHEMA {
            bail!("the data was written by a newer Cortex server; update this one");
        }
        if version < 2 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS links (
                     hash TEXT PRIMARY KEY,
                     expires_at INTEGER NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS devices (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     name TEXT NOT NULL,
                     hash TEXT NOT NULL UNIQUE,
                     created_at INTEGER NOT NULL,
                     last_seen INTEGER NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS settings (
                     key TEXT PRIMARY KEY,
                     value TEXT NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS chats (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     title TEXT NOT NULL,
                     updated_at INTEGER NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS messages (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     chat_id INTEGER NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
                     role TEXT NOT NULL,
                     text TEXT NOT NULL,
                     state TEXT NOT NULL,
                     error TEXT NOT NULL DEFAULT ''
                 );
                 CREATE INDEX IF NOT EXISTS messages_of_chat ON messages(chat_id, id);",
            )?;
        }
        if version < 3 {
            tx.execute_batch(
                "ALTER TABLE chats ADD COLUMN project TEXT NOT NULL DEFAULT '';
                 ALTER TABLE messages ADD COLUMN sources TEXT NOT NULL DEFAULT '[]';",
            )?;
        }
        if version < 4 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS spending (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     at INTEGER NOT NULL,
                     address TEXT NOT NULL,
                     model TEXT NOT NULL,
                     read INTEGER NOT NULL,
                     written INTEGER NOT NULL,
                     micros INTEGER
                 );
                 CREATE INDEX IF NOT EXISTS spending_by_time ON spending(at);",
            )?;
        }
        if version < 5 {
            // Paths are bytes: they need not be text.
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS uploads (
                     id TEXT PRIMARY KEY,
                     part BLOB NOT NULL,
                     target BLOB NOT NULL,
                     size INTEGER NOT NULL,
                     replace INTEGER NOT NULL,
                     touched_at INTEGER NOT NULL
                 );",
            )?;
        }
        if version < 6 {
            // An action outlives its chat: it is the record of what was done.
            tx.execute_batch(
                "ALTER TABLE chats ADD COLUMN agent INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE chats ADD COLUMN trusted INTEGER NOT NULL DEFAULT 0;
                 CREATE TABLE IF NOT EXISTS steps (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
                     model TEXT NOT NULL,
                     message TEXT NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS steps_of_message ON steps(message_id, id);
                 CREATE TABLE IF NOT EXISTS actions (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     chat_id INTEGER REFERENCES chats(id) ON DELETE SET NULL,
                     message_id INTEGER REFERENCES messages(id) ON DELETE SET NULL,
                     place INTEGER NOT NULL,
                     tool TEXT NOT NULL,
                     input TEXT NOT NULL,
                     admin INTEGER NOT NULL,
                     state TEXT NOT NULL,
                     who TEXT NOT NULL DEFAULT '',
                     at INTEGER NOT NULL,
                     unit TEXT NOT NULL,
                     output TEXT NOT NULL DEFAULT '',
                     undo TEXT NOT NULL DEFAULT '',
                     returns_at INTEGER
                 );
                 CREATE INDEX IF NOT EXISTS actions_of_message ON actions(message_id, id);
                 CREATE INDEX IF NOT EXISTS actions_of_chat ON actions(chat_id);",
            )?;
        }
        if version < 7 {
            tx.execute_batch(
                "ALTER TABLE chats ADD COLUMN task_of INTEGER;
                 ALTER TABLE chats ADD COLUMN task_by TEXT NOT NULL DEFAULT '';",
            )?;
        }
        if version < 8 {
            // Of a feed the entries are kept, of a calendar the whole file.
            tx.execute_batch(
                "ALTER TABLE chats ADD COLUMN outside INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE chats ADD COLUMN job INTEGER;
                 CREATE TABLE IF NOT EXISTS sources (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     kind TEXT NOT NULL,
                     title TEXT NOT NULL,
                     address TEXT NOT NULL UNIQUE,
                     every INTEGER NOT NULL,
                     reads INTEGER NOT NULL,
                     is_on INTEGER NOT NULL,
                     by_agent INTEGER NOT NULL DEFAULT 0,
                     next_at INTEGER NOT NULL DEFAULT 0,
                     checked_at INTEGER,
                     ok_at INTEGER,
                     failures INTEGER NOT NULL DEFAULT 0,
                     problem TEXT NOT NULL DEFAULT '',
                     etag TEXT NOT NULL DEFAULT '',
                     modified TEXT NOT NULL DEFAULT '',
                     body TEXT NOT NULL DEFAULT ''
                 );
                 CREATE TABLE IF NOT EXISTS items (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     source_id INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
                     key TEXT NOT NULL,
                     address TEXT NOT NULL,
                     title TEXT NOT NULL,
                     author TEXT NOT NULL,
                     published_at INTEGER,
                     found_at INTEGER NOT NULL,
                     text TEXT NOT NULL,
                     seen INTEGER NOT NULL DEFAULT 0,
                     note_state TEXT NOT NULL DEFAULT '',
                     note TEXT NOT NULL DEFAULT '',
                     note_at INTEGER,
                     model TEXT NOT NULL DEFAULT '',
                     UNIQUE (source_id, key)
                 );
                 CREATE INDEX IF NOT EXISTS items_by_time ON items(found_at);
                 CREATE TABLE IF NOT EXISTS events (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     title TEXT NOT NULL,
                     place TEXT NOT NULL,
                     notes TEXT NOT NULL,
                     starts TEXT NOT NULL,
                     ends TEXT NOT NULL,
                     zone TEXT NOT NULL,
                     repeats TEXT NOT NULL,
                     until TEXT NOT NULL,
                     skips TEXT NOT NULL DEFAULT '',
                     remind INTEGER,
                     by_agent INTEGER NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS jobs (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     title TEXT NOT NULL,
                     text TEXT NOT NULL,
                     plan TEXT NOT NULL,
                     is_on INTEGER NOT NULL,
                     by_agent INTEGER NOT NULL,
                     next_at INTEGER
                 );
                 CREATE TABLE IF NOT EXISTS runs (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     job_id INTEGER NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
                     due_at INTEGER NOT NULL,
                     started_at INTEGER NOT NULL,
                     chat_id INTEGER REFERENCES chats(id) ON DELETE SET NULL,
                     state TEXT NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS runs_of_job ON runs(job_id, id);
                 CREATE TABLE IF NOT EXISTS notices (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     at INTEGER NOT NULL,
                     kind TEXT NOT NULL,
                     detail TEXT NOT NULL,
                     target INTEGER,
                     seen INTEGER NOT NULL DEFAULT 0
                 );",
            )?;
        }
        if version < 9 {
            // No person means the owner, everywhere.
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS people (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     name TEXT NOT NULL,
                     created_at INTEGER NOT NULL,
                     removed_at INTEGER
                 );
                 ALTER TABLE links ADD COLUMN person_id INTEGER REFERENCES people(id);
                 ALTER TABLE devices ADD COLUMN person_id INTEGER REFERENCES people(id);
                 CREATE TABLE IF NOT EXISTS projects (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     name TEXT NOT NULL UNIQUE,
                     rule TEXT NOT NULL DEFAULT 'owner',
                     script TEXT NOT NULL DEFAULT '',
                     minutes INTEGER NOT NULL DEFAULT 10,
                     network INTEGER NOT NULL DEFAULT 0,
                     reads TEXT NOT NULL DEFAULT '[]',
                     created_at INTEGER NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS seats (
                     project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                     person_id INTEGER NOT NULL REFERENCES people(id) ON DELETE CASCADE,
                     role TEXT NOT NULL,
                     PRIMARY KEY (project_id, person_id)
                 );
                 CREATE TABLE IF NOT EXISTS works (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                     title TEXT NOT NULL,
                     done_when TEXT NOT NULL DEFAULT '',
                     state TEXT NOT NULL DEFAULT 'open',
                     person_id INTEGER,
                     who TEXT NOT NULL DEFAULT '',
                     paths TEXT NOT NULL DEFAULT '[]',
                     note TEXT NOT NULL DEFAULT '',
                     touched_at INTEGER NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS works_of_project ON works(project_id, state);
                 CREATE TABLE IF NOT EXISTS changes (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                     work_id INTEGER,
                     person_id INTEGER,
                     device INTEGER NOT NULL,
                     who TEXT NOT NULL,
                     title TEXT NOT NULL,
                     head TEXT NOT NULL,
                     undoes INTEGER,
                     state TEXT NOT NULL,
                     why TEXT NOT NULL DEFAULT '',
                     files TEXT NOT NULL DEFAULT '[]',
                     output TEXT NOT NULL DEFAULT '',
                     checked_tree TEXT NOT NULL DEFAULT '',
                     accepted_by TEXT,
                     landed TEXT NOT NULL DEFAULT '',
                     unit TEXT NOT NULL DEFAULT '',
                     tries INTEGER NOT NULL DEFAULT 0,
                     at INTEGER NOT NULL,
                     ended_at INTEGER
                 );
                 CREATE INDEX IF NOT EXISTS changes_of_project ON changes(project_id, id);
                 CREATE TABLE IF NOT EXISTS decisions (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                     person_id INTEGER,
                     device INTEGER NOT NULL,
                     who TEXT NOT NULL,
                     title TEXT NOT NULL,
                     text TEXT NOT NULL,
                     state TEXT NOT NULL DEFAULT 'proposed',
                     decided_by TEXT NOT NULL DEFAULT '',
                     at INTEGER NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS talk (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                     about TEXT NOT NULL,
                     who TEXT NOT NULL,
                     text TEXT NOT NULL,
                     at INTEGER NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS talk_of_project ON talk(project_id, id);",
            )?;
        }
        if version < 10 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS drafts (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     source_id INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
                     receivers TEXT NOT NULL,
                     copies TEXT NOT NULL,
                     subject TEXT NOT NULL,
                     text TEXT NOT NULL,
                     answers TEXT NOT NULL DEFAULT '',
                     answers_title TEXT NOT NULL DEFAULT '',
                     by_agent INTEGER NOT NULL DEFAULT 0,
                     state TEXT NOT NULL DEFAULT 'draft',
                     problem TEXT NOT NULL DEFAULT '',
                     at INTEGER NOT NULL,
                     sent_at INTEGER
                 );",
            )?;
        }
        if version < 11 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS connections (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     name TEXT NOT NULL UNIQUE,
                     command TEXT NOT NULL,
                     url TEXT NOT NULL,
                     secrets TEXT NOT NULL,
                     network INTEGER NOT NULL,
                     folders TEXT NOT NULL,
                     is_on INTEGER NOT NULL DEFAULT 1,
                     state TEXT NOT NULL DEFAULT '',
                     problem TEXT NOT NULL DEFAULT '',
                     fails INTEGER NOT NULL DEFAULT 0,
                     checked_at INTEGER,
                     ok_at INTEGER,
                     tools TEXT NOT NULL,
                     unit TEXT NOT NULL DEFAULT ''
                 );
                 CREATE TABLE IF NOT EXISTS skills (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     name TEXT NOT NULL UNIQUE,
                     about TEXT NOT NULL,
                     place TEXT NOT NULL,
                     is_on INTEGER NOT NULL DEFAULT 1,
                     mark TEXT NOT NULL,
                     careful INTEGER NOT NULL,
                     at INTEGER NOT NULL
                 );",
            )?;
        }
        if version < 12 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS packs (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     name TEXT NOT NULL UNIQUE,
                     place TEXT NOT NULL,
                     mark TEXT NOT NULL,
                     content TEXT NOT NULL,
                     parts TEXT NOT NULL,
                     at INTEGER NOT NULL
                 );",
            )?;
        }
        tx.pragma_update(None, "user_version", SCHEMA)?;
        tx.commit()?;
        Ok(Self {
            conn: Mutex::new(conn),
            terminal: OnceLock::new(),
            dir: dir.to_path_buf(),
        })
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// Where commands of others work. They run as the owner, also where the
    /// server does not.
    pub(crate) fn work_dir(&self) -> &Path {
        if is_apart() && self.dir == Path::new(account::DATA) {
            return Path::new(account::WORK);
        }
        &self.dir
    }

    pub(crate) fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Name of a device; 0 is the terminal.
    pub fn name_of(&self, device: i64) -> Result<String> {
        let found = "SELECT name FROM devices WHERE id = ?1";
        let name = self.conn().query_row(found, [device], |r| r.get(0));
        Ok(name.optional()?.unwrap_or_else(|| "terminal".into()))
    }

    /// Whether this device is still signed in.
    pub fn has_device(&self, id: i64) -> Result<bool> {
        let found = "SELECT EXISTS(SELECT 1 FROM devices WHERE id = ?1)";
        Ok(self.conn().query_row(found, [id], |r| r.get(0))?)
    }

    /// Secret of a link that signs in one browser once, within ten minutes.
    pub fn new_link(&self) -> Result<String> {
        self.new_link_for(None, LINK_LIFE)
    }

    /// The same for somebody else than the owner.
    pub fn new_link_for(&self, person: Option<i64>, life: Duration) -> Result<String> {
        let secret = secret()?;
        let conn = self.conn();
        conn.execute("DELETE FROM links WHERE expires_at < ?1", [now_ms()])?;
        conn.execute(
            "INSERT INTO links(hash, expires_at, person_id) VALUES (?1, ?2, ?3)",
            params![hash(&secret), now_ms() + life.as_millis() as i64, person],
        )?;
        Ok(secret)
    }

    /// Exchange the secret of a link for the secret of a new device.
    pub fn sign_in(&self, link: &str, name: &str) -> Result<Option<String>> {
        let device = secret()?;
        let name: String = name
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_NAME_CHARS)
            .collect();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let used: Option<Option<i64>> = tx
            .query_row(
                "DELETE FROM links WHERE hash = ?1 AND expires_at >= ?2 RETURNING person_id",
                params![hash(link), now_ms()],
                |r| r.get(0),
            )
            .optional()?;
        let Some(person) = used else {
            return Ok(None);
        };
        tx.execute(
            "INSERT INTO devices(name, hash, created_at, last_seen, person_id)
             VALUES (?1, ?2, ?3, ?3, ?4)",
            params![name.trim(), hash(&device), now_ms(), person],
        )?;
        tx.commit()?;
        Ok(Some(device))
    }

    /// The signed-in device with this secret; 0 is the terminal.
    pub fn device(&self, secret: &str) -> Result<Option<i64>> {
        if self.terminal.get() == Some(&hash(secret)) {
            return Ok(Some(0));
        }
        let now = now_ms();
        let conn = self.conn();
        let found: Option<(i64, i64)> = conn
            .query_row(
                "SELECT id, last_seen FROM devices WHERE hash = ?1 AND last_seen >= ?2",
                params![hash(secret), now - DEVICE_LIFE.as_millis() as i64],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((id, seen)) = found else {
            return Ok(None);
        };
        // One write a minute is enough to show when it was used.
        if now - seen > 60_000 {
            conn.execute("UPDATE devices SET last_seen = ?1 WHERE id = ?2", [now, id])?;
        }
        Ok(Some(id))
    }

    pub fn devices(&self) -> Result<Vec<Device>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, name, created_at, last_seen,
                    COALESCE((SELECT name FROM people WHERE people.id = person_id), '')
             FROM devices WHERE last_seen >= ?1 ORDER BY last_seen DESC, id DESC",
        )?;
        let rows = stmt.query_map([now_ms() - DEVICE_LIFE.as_millis() as i64], |r| {
            Ok(Device {
                id: r.get(0)?,
                name: r.get(1)?,
                created_at: r.get(2)?,
                last_seen: r.get(3)?,
                person: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Sign a device out; it cannot come back without a new link.
    pub fn remove_device(&self, id: i64) -> Result<bool> {
        Ok(self
            .conn()
            .execute("DELETE FROM devices WHERE id = ?1", [id])?
            == 1)
    }

    fn backup_dir(&self) -> PathBuf {
        self.dir.join("backups")
    }

    /// The code of a shared project, as it was at the last backup.
    pub fn backup_of_project(&self, id: i64) -> PathBuf {
        self.backup_dir().join(format!("project-{id}.bundle"))
    }

    /// Write a copy, read it back and only then give it its name.
    pub fn backup(&self) -> Result<Backup> {
        let dir = self.backup_dir();
        private_dir(&dir)?;
        let staged = tempfile::NamedTempFile::new_in(&dir)?;
        let path = staged.path().to_str().context("folder name is not text")?;
        self.conn().execute("VACUUM INTO ?1", [path])?;
        check(staged.path())?;
        staged.as_file().sync_all()?;
        let created_at = now_ms();
        let name = format!("server-{created_at}.db");
        staged.persist_noclobber(dir.join(&name))?;
        File::open(&dir)?.sync_all()?;
        Ok(Backup {
            bytes: std::fs::metadata(dir.join(&name))?.len(),
            name,
            created_at,
        })
    }

    /// Newest first.
    pub fn backups(&self) -> Result<Vec<Backup>> {
        let entries = match std::fs::read_dir(self.backup_dir()) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut backups = Vec::new();
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let time = name
                .strip_prefix("server-")
                .and_then(|n| n.strip_suffix(".db"))
                .and_then(|n| n.parse().ok());
            if let Some(created_at) = time {
                backups.push(Backup {
                    bytes: entry.metadata()?.len(),
                    name,
                    created_at,
                });
            }
        }
        backups.sort_by_key(|b| std::cmp::Reverse(b.created_at));
        Ok(backups)
    }
}

/// Whether a file is a whole database of this program.
fn check(path: &Path) -> Result<()> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let state: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .context("this is not a backup of the Cortex server")?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let tables: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('devices', 'links')",
        [],
        |r| r.get(0),
    )?;
    if state != "ok" || tables != 2 || !(1..=SCHEMA).contains(&version) {
        bail!("this is not a whole backup of the Cortex server");
    }
    Ok(())
}

/// Put a backup in place of the data; the server must not run. The replaced
/// data is kept as a file, whose path is returned. All devices have to sign in
/// again: one that was signed out after the backup must not come back.
pub fn restore(dir: &Path, backup: &Path) -> Result<Option<PathBuf>> {
    let _lock = lock(dir)?.context("stop the Cortex server first")?;
    put_back(dir, backup, true)
}

/// The same for a caller that holds the lock. After an update that did not work
/// the devices stay signed in: the backup is only as old as the update.
pub(crate) fn put_back(dir: &Path, backup: &Path, sign_out: bool) -> Result<Option<PathBuf>> {
    let staged = tempfile::NamedTempFile::new_in(dir)?;
    std::fs::copy(backup, staged.path())
        .with_context(|| format!("cannot read {}", backup.display()))?;
    check(staged.path())?;
    {
        let conn = Connection::open(staged.path())?;
        conn.execute_batch("PRAGMA journal_mode = DELETE;")?;
        if sign_out {
            conn.execute_batch("DELETE FROM devices; DELETE FROM links;")?;
        }
    }
    staged.as_file().sync_all()?;
    let live = dir.join("server.db");
    let mut kept = None;
    if live.exists() {
        // Also brings what is still in the write-ahead log into the file.
        let conn = Connection::open(&live)?;
        let path = dir.join(format!("server-before-restore-{}.db", now_ms()));
        conn.execute("VACUUM INTO ?1", [path.to_str().context("folder name")?])?;
        drop(conn);
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        kept = Some(path);
    }
    for suffix in ["-wal", "-shm"] {
        match std::fs::remove_file(dir.join(format!("server.db{suffix}"))) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    staged.persist(&live)?;
    File::open(dir)?.sync_all()?;
    Ok(kept)
}
