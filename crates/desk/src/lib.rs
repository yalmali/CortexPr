//! Who may see the remote desktop, and where it answers.
//!
//! The desktop itself is Selkies, an own program that `cortex-desk` fetches,
//! starts and stops. It shows a desktop of its own, not one that somebody sits
//! at, and lets in only who has a token from the table that is written here.
//! This part is also in `cortex-server`, which gives each signed-in device a
//! token of its own.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const UNIT: &str = "cortex-desk.service";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Guest {
    /// For the owner to read.
    pub name: String,
    /// Mouse and keyboard, too.
    pub control: bool,
    token: String,
}

/// The folder of a running desktop. It is gone after a restart of the
/// computer, and only its owner can look into it.
pub struct Desk {
    dir: PathBuf,
}

impl Desk {
    pub fn of_user() -> Self {
        let user = rustix::process::geteuid().as_raw();
        Self::at(format!("/run/user/{user}/cortex-desk"))
    }

    /// Where a browser on the same computer finds it.
    pub fn port(&self) -> Result<u16> {
        let port = std::fs::read_to_string(self.dir.join("port"));
        Ok(port.context("the remote desktop is off")?.trim().parse()?)
    }

    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn socket(&self) -> PathBuf {
        self.dir.join("socket")
    }

    /// In the words of Selkies.
    pub fn table(&self) -> PathBuf {
        self.dir.join("tokens.json")
    }

    fn list(&self) -> PathBuf {
        self.dir.join("guests.json")
    }

    pub fn prepare(&self, port: u16) -> Result<()> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)?;
        let _ = std::fs::remove_file(self.socket());
        std::fs::write(self.dir.join("port"), port.to_string())?;
        self.write(&BTreeMap::new())
    }

    /// The status of an answer of Selkies.
    fn status(&self, path: &str, token: &str) -> Option<String> {
        let ask = || -> std::io::Result<String> {
            let mut stream = UnixStream::connect(self.socket())?;
            stream.set_read_timeout(Some(Duration::from_secs(3)))?;
            let ask = format!(
                "GET {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\n\
                 Connection: close\r\n\r\n"
            );
            stream.write_all(ask.as_bytes())?;
            let mut start = [0u8; 12];
            stream.read_exact(&mut start)?;
            Ok(String::from_utf8_lossy(&start[9..]).into_owned())
        };
        ask().ok()
    }

    /// Whether it answers.
    pub fn is_on(&self) -> bool {
        self.status("/api/health", "").as_deref() == Some("200")
    }

    /// Selkies looks at the table from time to time. A browser that comes
    /// earlier would be sent away.
    pub fn wait_for(&self, token: &str) -> Result<()> {
        let since = Instant::now();
        while since.elapsed() < Duration::from_secs(15) {
            let status = self.status("/api/screenshot", token);
            if status.is_some_and(|s| s != "401") {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        bail!("the remote desktop does not take the new token")
    }

    /// By a key that the caller chooses, such as the number of a device.
    pub fn guests(&self) -> BTreeMap<String, Guest> {
        let data = std::fs::read(self.list()).unwrap_or_default();
        serde_json::from_slice(&data).unwrap_or_default()
    }

    /// A new token. An earlier one of the same guest ends, and with it the
    /// window that used it.
    pub fn let_in(&self, key: &str, name: &str, control: bool) -> Result<String> {
        let mut random = [0u8; 32];
        getrandom::fill(&mut random).map_err(|e| anyhow::anyhow!("no random numbers: {e}"))?;
        let token: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let guest = Guest {
            name: name.to_string(),
            control,
            token: token.clone(),
        };
        self.change(|guests| {
            guests.insert(key.to_string(), guest);
        })?;
        Ok(token)
    }

    /// Only those stay for whom `may` says so. Selkies ends the others at once.
    pub fn keep(&self, may: impl Fn(&str) -> bool) -> Result<()> {
        if self.guests().keys().all(|key| may(key)) {
            return Ok(());
        }
        self.change(|guests| guests.retain(|key, _| may(key)))
    }

    fn change(&self, work: impl FnOnce(&mut BTreeMap<String, Guest>)) -> Result<()> {
        // The server and the terminal may both do this.
        let lock = File::create(self.dir.join("lock")).context("the remote desktop is off")?;
        lock.lock()?;
        let mut guests = self.guests();
        work(&mut guests);
        self.write(&guests)
    }

    fn write(&self, guests: &BTreeMap<String, Guest>) -> Result<()> {
        let table: BTreeMap<&str, Value> = guests
            .values()
            .map(|g| {
                let role = if g.control { "controller" } else { "viewer" };
                (g.token.as_str(), json!({ "role": role, "slot": null }))
            })
            .collect();
        for (path, text) in [
            (self.list(), serde_json::to_string(guests)?),
            (self.table(), serde_json::to_string(&table)?),
        ] {
            let new = path.with_extension("new");
            let _ = std::fs::remove_file(&new);
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&new)?;
            file.write_all(text.as_bytes())?;
            std::fs::rename(&new, &path)?;
        }
        Ok(())
    }
}

/// `cortex-desk` beside `program`, or where packages put it.
pub fn beside(program: &Path) -> Option<PathBuf> {
    let near = program.with_file_name("cortex-desk");
    let places = [near, PathBuf::from("/usr/bin/cortex-desk")];
    places.into_iter().find(|p| p.is_file())
}

/// What `cortex-desk status --json` says.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Status {
    /// The version of Selkies that is here.
    pub ready: Option<String>,
    pub on: bool,
}

pub fn read_status(output: &[u8]) -> Result<Status> {
    let status = serde_json::from_slice(output);
    ensure!(status.is_ok(), "cortex-desk gave no clear answer");
    Ok(status?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_table_has_one_token_for_each_guest_and_nobody_else_reads_it() {
        let dir = tempfile::tempdir().unwrap();
        let desk = Desk::at(dir.path().join("desk"));
        assert!(desk.let_in("1", "Phone", false).is_err(), "it is off");
        desk.prepare(1).unwrap();
        let first = desk.let_in("1", "Phone", false).unwrap();
        let second = desk.let_in("1", "Phone", true).unwrap();
        let other = desk.let_in("2", "Laptop", false).unwrap();
        let table =
            || -> Value { serde_json::from_slice(&std::fs::read(desk.table()).unwrap()).unwrap() };
        assert!(table().get(&first).is_none());
        assert_eq!(table()[&second]["role"], "controller");
        assert_eq!(table()[&other]["role"], "viewer");

        desk.keep(|key| key == "2").unwrap();
        assert!(table().get(&second).is_none());
        assert_eq!(desk.guests()["2"].name, "Laptop");
        for path in [desk.table(), desk.list()] {
            let mode = std::fs::metadata(path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // A new start lets in nobody of before.
        desk.prepare(1).unwrap();
        assert_eq!(table(), json!({}));
        assert!(!desk.is_on());
    }
}
