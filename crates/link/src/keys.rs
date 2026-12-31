//! Keys for model providers.
//!
//! They lie in a file of their own that only its owner can read, never in the
//! database: so they are in no backup, export or list of settings. Nothing
//! outside this crate gets a key back; one can only be replaced or removed.
//! Each key belongs to one address and is sent to no other.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use cortex_core::{CortexError, Result};
use serde::Serialize;
use serde::de::DeserializeOwned;

const FILE_NAME: &str = "model-keys.json";
pub(crate) const WANTED: &str = "asks for a key";
const MAX_KEY_BYTES: usize = 4096;

static FOLDER: OnceLock<PathBuf> = OnceLock::new();

/// Called once by each program: the folder of Cortex's data.
pub fn keep_in(folder: &Path) {
    let _ = FOLDER.set(folder.to_path_buf());
}

/// Read a file with secrets; one that does not exist is empty.
pub(crate) fn read_private<T: DeserializeOwned + Default>(path: &Path) -> Result<T> {
    match std::fs::read(path) {
        // The reason of a broken file would quote it, and so a secret.
        Ok(text) => serde_json::from_slice(&text)
            .map_err(|_| CortexError::Unavailable(format!("{} is damaged", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e.into()),
    }
}

/// Replace a file with secrets as a whole; only its owner can read it.
pub(crate) fn write_private(path: &Path, value: &impl Serialize) -> Result<()> {
    let folder = path.parent().unwrap_or(Path::new("."));
    cortex_core::config::ensure_private_dir(folder)?;
    // `tempfile` creates files that only their owner can read.
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(&serde_json::to_vec(value)?)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// A key as it was typed or pasted; None for an empty one.
pub(crate) fn clean(key: &str) -> Result<Option<String>> {
    let key = key.trim();
    if key.len() > MAX_KEY_BYTES || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(CortexError::invalid("this does not look like a key"));
    }
    Ok((!key.is_empty()).then(|| key.to_string()))
}

/// Whether the other side wants another key than the one it got, or one at all.
pub fn is_wanted(error: &CortexError) -> bool {
    matches!(error, CortexError::Unavailable(why) if why.contains(WANTED))
}

/// Let the person at the terminal type a key without showing it; from a pipe
/// one line is read. Not taken as an argument: that would be in the history of
/// the shell and in the list of processes.
pub fn ask() -> Result<String> {
    ask_for("Key")
}

pub(crate) fn ask_for(what: &str) -> Result<String> {
    use std::io::IsTerminal;
    if std::io::stdin().is_terminal() {
        return Ok(rpassword::prompt_password(format!("{what} (not shown): "))?);
    }
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line)
}

pub struct Keys {
    path: PathBuf,
}

impl Keys {
    pub fn in_folder(folder: &Path) -> Self {
        Self {
            path: folder.join(FILE_NAME),
        }
    }

    /// The keys of this program, once it said where they are.
    pub fn own() -> Option<Self> {
        FOLDER.get().map(|folder| Self::in_folder(folder))
    }

    fn read(&self) -> Result<BTreeMap<String, String>> {
        read_private(&self.path)
    }

    pub(crate) fn get(&self, origin: &str) -> Result<Option<String>> {
        Ok(self.read()?.remove(origin))
    }

    /// The text without any of these keys.
    pub fn cross_out(&self, text: &str) -> Result<String> {
        let keys = self.read()?.into_values();
        Ok(keys
            // A very short one is no secret, and would cross out half a text.
            .filter(|key| key.len() >= 8)
            .fold(text.to_string(), |text, key| {
                text.replace(&key, "(a key, not shown)")
            }))
    }

    /// Keep another secret under a name of its own, with a colon in it; the
    /// keys of providers have an address there.
    pub(crate) fn keep(&self, name: &str, secret: &str) -> Result<()> {
        let mut keys = self.read()?;
        keys.insert(name.to_string(), secret.to_string());
        write_private(&self.path, &keys)
    }

    pub(crate) fn forget(&self, name: &str) -> Result<()> {
        let mut keys = self.read()?;
        match keys.remove(name) {
            Some(_) => write_private(&self.path, &keys),
            None => Ok(()),
        }
    }

    /// Forget all secrets whose names begin like this.
    pub(crate) fn forget_all(&self, start: &str) -> Result<()> {
        let mut keys = self.read()?;
        let before = keys.len();
        keys.retain(|name, _| !name.starts_with(start));
        if keys.len() == before {
            return Ok(());
        }
        write_private(&self.path, &keys)
    }

    /// Whether there is a key for this address.
    pub fn has(&self, address: &str) -> Result<bool> {
        let origin = crate::Address::parse(address)?.origin();
        Ok(self.read()?.contains_key(&origin))
    }

    /// Like `set`, but a key that is not accepted leaves the earlier one.
    pub fn change(&self, address: &str, key: &str) -> Result<()> {
        if clean(key)?.is_some() {
            crate::ModelLink::new(address, "")?
                .with_key(key)?
                .check_key()?;
        }
        self.set(address, key)
    }

    /// Keep a key for this address in place of an earlier one; an empty key
    /// removes it.
    pub fn set(&self, address: &str, key: &str) -> Result<()> {
        let origin = crate::Address::parse(address)?.origin();
        let key = clean(key)?;
        let mut keys = self.read()?;
        match key {
            Some(key) => keys.insert(origin, key),
            None if !keys.contains_key(&origin) => return Ok(()),
            None => keys.remove(&origin),
        };
        write_private(&self.path, &keys)
    }
}
