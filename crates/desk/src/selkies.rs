//! The program that shows the desktop: one exact version, checked by its hash.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use cortex_link::fetch::download;
use sha2::{Digest, Sha256};

/// A new one needs a look at its security notes and a new trial first.
pub const VERSION: &str = "2.3.2";
pub const SIZE: u64 = if cfg!(target_arch = "aarch64") {
    45_841_201
} else {
    47_861_952
};
const HASH: &str = if cfg!(target_arch = "aarch64") {
    "31f1e5835a039d2fd0bcb3d91048092c52f35850c501b18680c7db57a361c985"
} else {
    "781328904f983c90be4971f82d9f4202e6507c5ebc0115eda7a7620a5ef35ae1"
};

fn name() -> String {
    format!("selkies-{VERSION}-{}-linux-gnu", std::env::consts::ARCH)
}

pub fn address() -> String {
    let name = name();
    format!("https://github.com/selkies-project/selkies/releases/download/{VERSION}/{name}.tar.gz")
}

/// `~/.local/share/cortex-desk`
pub fn folder() -> Result<PathBuf> {
    if let Some(data) = std::env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(data).join("cortex-desk"));
    }
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home).join(".local/share/cortex-desk"))
}

/// The folder with its programs, if it is here.
pub fn programs(folder: &Path) -> Option<PathBuf> {
    let bin = folder.join(name()).join("bin");
    bin.join("selkies").is_file().then_some(bin)
}

struct Hashed<W> {
    to: W,
    hash: Sha256,
}

impl<W: Write> Write for Hashed<W> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let n = self.to.write(data)?;
        self.hash.update(&data[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.to.flush()
    }
}

/// Fetch it, or take it from `file`; check it; unpack it.
pub fn get(folder: &Path, file: Option<&Path>) -> Result<()> {
    std::fs::create_dir_all(folder)?;
    let new = folder.join(".new");
    let _ = std::fs::remove_dir_all(&new);
    std::fs::create_dir(&new)?;
    let done = fetch_into(&new, file).and_then(|()| {
        let to = folder.join(name());
        let _ = std::fs::remove_dir_all(&to);
        Ok(std::fs::rename(new.join(name()), to)?)
    });
    let _ = std::fs::remove_dir_all(&new);
    done?;
    // Earlier versions have known faults.
    for entry in std::fs::read_dir(folder)?.flatten() {
        let old = entry.file_name();
        if old.to_string_lossy().starts_with("selkies-") && old != *name() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    Ok(())
}

fn fetch_into(new: &Path, file: Option<&Path>) -> Result<()> {
    let archive = new.join("archive");
    let mut to = Hashed {
        to: std::fs::File::create(&archive)?,
        hash: Sha256::new(),
    };
    match file {
        Some(file) => {
            let file = std::fs::File::open(file)?;
            std::io::copy(&mut file.take(SIZE + 1), &mut to)?;
        }
        None => download(&address(), SIZE, &mut to)?,
    }
    let hash: String = to
        .hash
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    ensure!(
        hash == HASH,
        "this is not Selkies {VERSION}; nothing was unpacked"
    );
    let mut tar = Command::new("tar");
    tar.arg("-xzf").arg(&archive).arg("-C").arg(new);
    tar.args(["--no-same-owner", "--no-same-permissions"]);
    if !tar.status().context("tar is missing")?.success() {
        bail!("it could not be unpacked");
    }
    ensure!(programs(new).is_some(), "the archive has another content");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_file_is_not_unpacked() {
        let dir = tempfile::tempdir().unwrap();
        let wrong = dir.path().join("wrong.tar.gz");
        std::fs::write(&wrong, "something else").unwrap();
        let folder = dir.path().join("desk");
        let why = get(&folder, Some(&wrong)).unwrap_err().to_string();
        assert!(why.contains("not Selkies"), "{why}");
        assert!(programs(&folder).is_none());
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
    }
}
