//! Whole folders, to the server and back.
//!
//! They go file by file through the same requests as single files, so that a
//! break costs at most one file: whoever sends the folder again only sends what
//! is missing. Nothing that is there is replaced unless it was asked for, and
//! links are not followed, so nothing from outside of the folder goes along.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Component, Path};

use cortex_core::{CortexError, Result};
use serde_json::{Value, json};

use crate::client::{Client, plain};
use crate::files::{Progress, decode, size, stopped, taken};

/// Files that a transfer has not ended yet, here and on the server.
const PARTS: [&str; 2] = [".cortex-upload-", ".cortex-download-"];
/// So many names of files with a problem are told.
const TOLD: usize = 5;

/// What became of a folder.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Sum {
    pub files: u64,
    pub bytes: u64,
    /// There already with the same name and size.
    pub same: u64,
    /// There already, but different. They were left as they are.
    pub other: Vec<String>,
    /// With the reason.
    pub failed: Vec<(String, String)>,
    /// Links and devices, which do not go along.
    pub skipped: u64,
}

impl Sum {
    /// In lines for a terminal.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![format!("{} files, {}", self.files, size(self.bytes))];
        if self.same > 0 {
            lines.push(format!(
                "{} were there already with the same size",
                self.same
            ));
        }
        if self.skipped > 0 {
            lines.push(format!("{} links were left out", self.skipped));
        }
        let more = |all: usize| match all.saturating_sub(TOLD) {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        if !self.other.is_empty() {
            let names = self.other[..self.other.len().min(TOLD)].join(", ");
            let more = more(self.other.len());
            lines.push(format!(
                "different ones are there and were left: {}{more}",
                plain(&names)
            ));
        }
        for (name, why) in self.failed.iter().take(TOLD) {
            lines.push(format!("not transferred: {}: {why}", plain(name)));
        }
        if self.failed.len() > TOLD {
            lines.push(format!("not transferred:{}", more(self.failed.len())));
        }
        lines
    }
}

/// Bytes of the files in a folder, for showing how far a transfer is.
pub fn measure(folder: &Path) -> u64 {
    let mut open = vec![folder.to_path_buf()];
    let mut bytes = 0;
    while let Some(folder) = open.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => open.push(entry.path()),
                Ok(kind) if kind.is_file() => bytes += entry.metadata().map_or(0, |m| m.len()),
                _ => {}
            }
        }
    }
    bytes
}

fn is_part(name: &str) -> bool {
    PARTS.iter().any(|part| name.starts_with(part))
}

/// The server chooses the names, so none may lead out of the folder.
fn is_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!((parts.next(), parts.next()), (Some(Component::Normal(one)), None) if one == name)
}

fn joined(above: &str, name: &str) -> String {
    if above.is_empty() {
        name.to_string()
    } else {
        format!("{above}/{name}")
    }
}

impl Client {
    /// Everything in a folder of the server, by its name.
    fn entries(&self, path: &str) -> Result<HashMap<String, Value>> {
        let mut all = HashMap::new();
        let mut from = 0;
        loop {
            let query = format!("/api/files?path={path}&dots=true&from={from}");
            let list = self.ask("GET", &query, &Value::Null)?;
            let some = list["entries"].as_array().map_or(&[][..], Vec::as_slice);
            from += some.len() as u64;
            for entry in some {
                let name = entry["name"].as_str().unwrap_or_default();
                all.insert(name.to_string(), entry.clone());
            }
            if some.is_empty() || from >= list["total"].as_u64().unwrap_or(0) {
                return Ok(all);
            }
        }
    }

    /// Whether a path of the server, as it writes it, is a folder.
    pub fn is_folder(&self, path: &str) -> bool {
        self.ask("GET", &format!("/api/files?path={path}"), &Value::Null)
            .is_ok()
    }

    fn make_folder(&self, above: &str, name: &str) -> Result<String> {
        let input = json!({ "folder": above, "name": name });
        let made = self.ask("POST", "/api/files/folder", &input)?;
        Ok(made["path"].as_str().unwrap_or_default().to_string())
    }

    /// Whether to go on after a file could not be transferred: not when the
    /// user stopped it or the server is gone.
    fn goes_on(&self, why: CortexError) -> Result<String> {
        if is_stopped(&why) || self.ask("GET", "/api/state", &Value::Null).is_err() {
            return Err(why);
        }
        Ok(why.to_string())
    }

    /// Send a folder with everything below it into `into`, a folder of the
    /// server as it writes it. Gives its place there back.
    pub fn send_folder(
        &self,
        folder: &Path,
        into: &str,
        replace: bool,
        progress: Progress,
    ) -> Result<(String, Sum)> {
        // `.` has a name, too.
        let folder = folder.canonicalize()?;
        let name = folder.file_name().and_then(|n| n.to_str());
        let name = name.ok_or_else(|| CortexError::invalid("this folder cannot be sent"))?;
        let (top, fresh) = match self.entries(into)?.get(name) {
            None => (self.make_folder(into, name)?, true),
            Some(there) if there["kind"] == "folder" => (path_of(there), false),
            Some(_) => {
                let why = format!("{} on the server is not a folder", plain(name));
                return Err(CortexError::invalid(why));
            }
        };
        let mut sum = Sum::default();
        let mut have = 0;
        let mut open = vec![(folder, top.clone(), String::new(), fresh)];
        while let Some((near, far, shown, fresh)) = open.pop() {
            let there = if fresh {
                HashMap::new()
            } else {
                self.entries(&far)?
            };
            let mut entries =
                match fs::read_dir(&near).and_then(|e| e.collect::<std::io::Result<Vec<_>>>()) {
                    Ok(entries) => entries,
                    Err(why) => {
                        sum.failed.push((shown, why.to_string()));
                        continue;
                    }
                };
            entries.sort_by_key(fs::DirEntry::file_name);
            for entry in entries {
                let name = entry.file_name();
                let shown = joined(&shown, &name.to_string_lossy());
                let kind = entry.file_type()?;
                let Some(name) = name.to_str() else {
                    let why = "its name is not readable text".to_string();
                    sum.failed.push((shown, why));
                    continue;
                };
                if is_part(name) {
                    continue;
                }
                let old = there.get(name);
                if kind.is_dir() {
                    match old {
                        Some(old) if old["kind"] == "folder" => {
                            open.push((entry.path(), path_of(old), shown, false));
                        }
                        Some(_) => sum.other.push(shown),
                        None => match self.make_folder(&far, name) {
                            Ok(far) => open.push((entry.path(), far, shown, true)),
                            Err(why) => sum.failed.push((shown, self.goes_on(why)?)),
                        },
                    }
                    continue;
                }
                if !kind.is_file() {
                    sum.skipped += 1;
                    continue;
                }
                let begun = File::open(entry.path()).and_then(|f| Ok((f.metadata()?.len(), f)));
                let (long, mut file) = match begun {
                    Ok(begun) => begun,
                    Err(why) => {
                        sum.failed.push((shown, why.to_string()));
                        continue;
                    }
                };
                match old {
                    Some(old) if old["kind"] != "file" => sum.other.push(shown),
                    Some(old) if !replace && old["size"] == long => sum.same += 1,
                    Some(_) if !replace => sum.other.push(shown),
                    _ => {
                        let input = json!({
                            "folder": far, "name": name, "size": long, "replace": replace,
                        });
                        let before = have;
                        let sent = self
                            .ask("POST", "/api/files/upload", &input)
                            .and_then(|up| {
                                self.send_pieces(&mut file, up, &mut |n| progress(before + n))
                            });
                        match sent {
                            Ok(()) => {
                                sum.files += 1;
                                sum.bytes += long;
                            }
                            Err(why) => sum.failed.push((shown, self.goes_on(why)?)),
                        }
                    }
                }
                have += long;
                if !progress(have) {
                    return Err(stopped());
                }
            }
        }
        Ok((top, sum))
    }

    /// Fetch a folder of the server, whose path is as it writes it, as the
    /// folder `into` of this computer. If that is there, only what it lacks.
    pub fn receive_folder(&self, path: &str, into: &Path, progress: Progress) -> Result<Sum> {
        let mut sum = Sum::default();
        let mut have = 0;
        let mut ahead = Some(self.entries(path)?);
        make_here(into)?;
        let mut open = vec![(path.to_string(), into.to_path_buf(), String::new())];
        while let Some((far, near, shown)) = open.pop() {
            let entries = match ahead.take().map_or_else(|| self.entries(&far), Ok) {
                Ok(entries) => entries,
                Err(why) => {
                    sum.failed.push((shown, self.goes_on(why)?));
                    continue;
                }
            };
            let mut entries: Vec<_> = entries.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            for (name, entry) in entries {
                let shown = joined(&shown, &name);
                if is_part(&name) {
                    continue;
                }
                if !is_name(&name) {
                    let why = "this name is not possible here".to_string();
                    sum.failed.push((shown, why));
                    continue;
                }
                let target = near.join(&name);
                if entry["kind"] == "folder" {
                    match make_here(&target) {
                        Ok(()) => open.push((path_of(&entry), target, shown)),
                        Err(why) => sum.failed.push((shown, why.to_string())),
                    }
                    continue;
                }
                if entry["kind"] != "file" {
                    sum.skipped += 1;
                    continue;
                }
                let long = entry["size"].as_u64().unwrap_or(0);
                if let Ok(old) = fs::symlink_metadata(&target) {
                    if old.is_file() && old.len() == long {
                        sum.same += 1;
                    } else {
                        sum.other.push(shown);
                    }
                } else {
                    let input = json!({ "path": path_of(&entry) });
                    let before = have;
                    let got = self
                        .ask("POST", "/api/files/download", &input)
                        .and_then(|made| {
                            let ticket = made["ticket"].as_str().unwrap_or_default();
                            self.receive(ticket, &name, &near, &mut |n| progress(before + n))
                        });
                    match got {
                        Ok(_) => {
                            sum.files += 1;
                            sum.bytes += long;
                        }
                        Err(why) => sum.failed.push((shown, self.goes_on(why)?)),
                    }
                }
                have += long;
                if !progress(have) {
                    return Err(stopped());
                }
            }
        }
        Ok(sum)
    }

    /// Send a file or a folder into a folder of the server, for a terminal.
    pub fn put(&self, path: &Path, into: &str, replace: bool) -> Result<Sum> {
        if !path.is_dir() {
            self.send(path, into, replace)?;
            return Ok(Sum::default());
        }
        let into = self.place(into)?;
        Ok(self.send_folder(path, &into, replace, &mut |_| true)?.1)
    }

    /// Fetch a folder of the server into a folder of this computer. Nothing
    /// where the path is no folder.
    pub fn get_folder(&self, path: &str, into: &Path) -> Result<Option<(String, Sum)>> {
        let path = self.place(path)?;
        if !self.is_folder(&path) {
            return Ok(None);
        }
        let name = decode(&path);
        let name = name.trim_end_matches('/').rsplit('/').next();
        let name = name.filter(|n| is_name(n)).unwrap_or("server");
        let target = into.join(name);
        let sum = self.receive_folder(&path, &target, &mut |_| true)?;
        Ok(Some((target.display().to_string(), sum)))
    }
}

fn path_of(entry: &Value) -> String {
    entry["path"].as_str().unwrap_or_default().to_string()
}

pub fn is_stopped(why: &CortexError) -> bool {
    why.to_string() == stopped().to_string()
}

/// A folder that is there stays; a link to one is not followed.
fn make_here(folder: &Path) -> Result<()> {
    match fs::create_dir(folder) {
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            match fs::symlink_metadata(folder)?.is_dir() {
                true => Ok(()),
                false => Err(taken(folder)),
            }
        }
        done => Ok(done?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_of_the_server_stays_in_the_folder() {
        for bad in ["", ".", "..", "a/b", "/a", "../a", "a/"] {
            assert!(!is_name(bad), "{bad}");
        }
        for good in ["a", ".a", "a b.txt", "...", "ş"] {
            assert!(is_name(good), "{good}");
        }
    }

    #[test]
    fn a_long_list_of_problems_is_cut() {
        let names = (0..8).map(|n| format!("f{n}")).collect();
        let sum = Sum {
            files: 2,
            bytes: 2048,
            other: names,
            ..Sum::default()
        };
        let lines = sum.lines();
        assert_eq!(lines[0], "2 files, 2.0 KB");
        assert!(lines[1].ends_with("f0, f1, f2, f3, f4 and 3 more"));
    }
}
