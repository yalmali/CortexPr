//! Files of the server from a terminal, and what its machine does.

use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use cortex_core::{CortexError, Result};
use serde_json::{Value, json};

use crate::client::{Client, plain};

const PIECE: usize = 512 * 1024;
const TRIES: u32 = 6;

/// Told how many bytes have passed; `false` as its answer stops the transfer.
pub type Progress<'a> = &'a mut dyn FnMut(u64) -> bool;

/// `println!`, but the end of a program that reads it, as `head`, is no error.
macro_rules! out {
    ($($text:tt)*) => {
        match writeln!(std::io::stdout(), $($text)*) {
            Err(e) if e.kind() == ErrorKind::BrokenPipe => return Ok(()),
            done => done?,
        }
    };
}

fn broken(why: impl std::fmt::Display) -> CortexError {
    CortexError::Unavailable(why.to_string())
}

pub(crate) fn stopped() -> CortexError {
    CortexError::invalid("stopped")
}

pub(crate) fn taken(path: &Path) -> CortexError {
    CortexError::invalid(format!("{} is there already", path.display()))
}

/// A typed path as the server wants it: bytes, not text.
pub fn encode(path: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"/.-_~".contains(&b);
    let one = |b: u8| {
        if plain(b) {
            char::from(b).to_string()
        } else {
            format!("%{b:02X}")
        }
    };
    path.bytes().map(one).collect()
}

pub fn decode(path: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = path.as_bytes();
    while let [first, after @ ..] = rest {
        let hex = after.get(..2).filter(|_| *first == b'%');
        let hex = hex.and_then(|h| std::str::from_utf8(h).ok());
        if let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            bytes.push(byte);
            rest = &after[2..];
        } else {
            bytes.push(*first);
            rest = after;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

pub(crate) fn size(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let step = (bytes.max(1).ilog2() as usize / 10).min(units.len() - 1);
    let value = bytes as f64 / 1024f64.powi(step as i32);
    let digits = usize::from(step > 0 && value < 10.0);
    format!("{value:.digits$} {}", units[step])
}

/// Takes the lengths out of an answer that comes in pieces. An answer without
/// its end is an error.
struct Pieces<R> {
    from: R,
    left: u64,
    ended: bool,
}

impl<R: Read> Pieces<R> {
    fn line(&mut self) -> std::io::Result<String> {
        let mut line = Vec::new();
        let mut byte = [0];
        while !line.ends_with(b"\r\n") {
            self.from.read_exact(&mut byte)?;
            line.push(byte[0]);
            if line.len() > 64 {
                return Err(ErrorKind::InvalidData.into());
            }
        }
        Ok(String::from_utf8_lossy(&line).trim().to_string())
    }
}

impl<R: Read> Read for Pieces<R> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        if self.ended || into.is_empty() {
            return Ok(0);
        }
        if self.left == 0 {
            let length = self.line()?;
            let wrong = |_| std::io::Error::from(ErrorKind::InvalidData);
            self.left = u64::from_str_radix(&length, 16).map_err(wrong)?;
            if self.left == 0 {
                self.ended = true;
                return Ok(0);
            }
        }
        let most = into
            .len()
            .min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let n = self.from.read(&mut into[..most])?;
        if n == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        self.left -= n as u64;
        if self.left == 0 {
            self.line()?;
        }
        Ok(n)
    }
}

impl Client {
    /// Where a typed path leads: without `/` at the beginning, into the home
    /// folder of the server.
    pub(crate) fn place(&self, path: &str) -> Result<String> {
        if path.starts_with('/') {
            return Ok(encode(path));
        }
        let home = self.ask("GET", "/api/files", &Value::Null)?;
        let home = home["path"].as_str().unwrap_or_default();
        Ok(format!("{home}/{}", encode(path))
            .trim_end_matches('/')
            .to_string())
    }

    /// The folder, or the home folder of the server without one.
    pub fn list_files(&self, folder: &str, dots: bool) -> Result<()> {
        let path = self.place(folder)?;
        let mut from = 0;
        loop {
            let query = format!("/api/files?path={path}&dots={dots}&from={from}");
            let list = self.ask("GET", &query, &Value::Null)?;
            if from == 0 {
                eprintln!("{}", plain(&decode(&path)));
            }
            let entries = list["entries"].as_array().map_or(&[][..], Vec::as_slice);
            for entry in entries {
                let name = plain(entry["name"].as_str().unwrap_or_default());
                if entry["kind"] == "folder" {
                    out!("{:>8}  {name}/", "");
                } else {
                    out!("{:>8}  {name}", size(entry["size"].as_u64().unwrap_or(0)));
                }
            }
            from += entries.len() as u64;
            if entries.is_empty() || from >= list["total"].as_u64().unwrap_or(0) {
                break;
            }
        }
        Ok(())
    }

    pub fn find_files(&self, folder: &str, name: &str) -> Result<()> {
        let query = format!(
            "/api/files/find?path={}&name={}",
            self.place(folder)?,
            encode(name)
        );
        let found = self.ask("GET", &query, &Value::Null)?;
        for entry in found["entries"].as_array().into_iter().flatten() {
            let path = entry["path"].as_str().unwrap_or_default();
            out!("{}", plain(&decode(path)));
        }
        if found["whole"] == false {
            eprintln!("there may be more; search in a folder below");
        }
        Ok(())
    }

    /// The lines of text files with `words` in them, in a folder and below.
    pub fn search_files(&self, folder: &str, words: &str) -> Result<()> {
        let (path, words) = (self.place(folder)?, encode(words));
        let query = format!("/api/files/search?path={path}&text={words}");
        let found = self.ask("GET", &query, &Value::Null)?;
        for hit in found["hits"].as_array().into_iter().flatten() {
            let path = decode(hit["entry"]["path"].as_str().unwrap_or_default());
            let text = hit["text"].as_str().unwrap_or_default();
            out!("{}:{}: {}", plain(&path), hit["line"], plain(text));
        }
        if found["whole"] == false {
            eprintln!("there may be more; search in a folder below");
        }
        Ok(())
    }

    /// Fetch a file, or a folder as a ZIP file, into `folder`. Nothing that is
    /// there is overwritten.
    pub fn fetch(&self, path: &str, folder: &Path) -> Result<PathBuf> {
        let made = self.ask(
            "POST",
            "/api/files/download",
            &json!({ "path": self.place(path)? }),
        )?;
        let ticket = made["ticket"].as_str().unwrap_or_default();
        self.receive(ticket, path, folder, &mut |_| true)
    }

    /// Fetch what a ticket is for; it gets the last part of `path` as its name.
    pub fn receive(
        &self,
        ticket: &str,
        path: &str,
        folder: &Path,
        progress: Progress,
    ) -> Result<PathBuf> {
        let name = path.trim_end_matches('/').rsplit('/').next();
        let name = name.filter(|n| !n.is_empty()).unwrap_or("server");
        let mut file = tempfile::Builder::new();
        file.prefix(".cortex-download-");
        #[cfg(unix)] // As for any other new file, not only for the owner.
        file.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
        let mut file = file.tempfile_in(folder)?;
        let target = |zipped| folder.join(format!("{name}{}", if zipped { ".zip" } else { "" }));
        let mut have = 0u64;
        let mut version = String::new();
        let mut zipped = false;
        let mut failed = 0;
        loop {
            let lines = if have > 0 {
                format!("Range: bytes={have}-\r\nIf-Range: {version}\r\n")
            } else {
                String::new()
            };
            let done = self
                .open("GET", &format!("/download/{ticket}"), &lines, &[])
                .and_then(|(head, body)| {
                    if head.status == 206 {
                        file.as_file_mut().seek(SeekFrom::Start(have))?;
                    } else if head.status == 200 {
                        have = 0;
                        file.as_file_mut().set_len(0)?;
                        file.as_file_mut().rewind()?;
                    } else {
                        return Err(CortexError::NotFound("the file is gone".into()));
                    }
                    version = head.value("etag").unwrap_or_default().to_string();
                    zipped = head.value("transfer-encoding").is_some();
                    if target(zipped).exists() {
                        return Err(taken(&target(zipped)));
                    }
                    let mut left = 0;
                    let mut body: Box<dyn Read> = if zipped {
                        Box::new(Pieces {
                            from: body,
                            left: 0,
                            ended: false,
                        })
                    } else {
                        let length = head.value("content-length").and_then(|l| l.parse().ok());
                        left = length.ok_or_else(|| broken("an unclear answer"))?;
                        Box::new(body.take(left))
                    };
                    let mut data = vec![0; 64 * 1024];
                    loop {
                        let n = body.read(&mut data)?;
                        if n == 0 {
                            break;
                        }
                        file.as_file_mut().write_all(&data[..n])?;
                        have += n as u64;
                        left = left.saturating_sub(n as u64);
                        if !progress(have) {
                            return Err(stopped());
                        }
                    }
                    if left > 0 {
                        return Err(broken("the connection ended"));
                    }
                    Ok(())
                });
            match done {
                Ok(()) => break,
                // A folder is packed anew each time and cannot go on.
                Err(e) if zipped || version.is_empty() || failed == TRIES => return Err(e),
                Err(e @ (CortexError::NotFound(_) | CortexError::InvalidInput(_))) => {
                    return Err(e);
                }
                Err(_) => {
                    failed += 1;
                    std::thread::sleep(Duration::from_millis(250 << failed));
                }
            }
        }
        file.as_file().sync_all()?;
        let target = target(zipped);
        file.persist_noclobber(&target)
            .map_err(|e| match e.error.kind() {
                ErrorKind::AlreadyExists => taken(&target),
                _ => e.error.into(),
            })?;
        Ok(target)
    }

    /// Send a file into a folder of the server.
    pub fn send(&self, path: &Path, folder: &str, replace: bool) -> Result<()> {
        let mut file = File::open(path)?;
        let meta = file.metadata()?;
        let name = path.file_name().and_then(|n| n.to_str());
        let Some(name) = name.filter(|_| meta.is_file()) else {
            return Err(CortexError::invalid("this is not a file that can be sent"));
        };
        let input = json!({
            "folder": self.place(folder)?, "name": name, "size": meta.len(), "replace": replace,
        });
        let up = self.ask("POST", "/api/files/upload", &input)?;
        self.send_pieces(&mut file, up, &mut |_| true)
    }

    /// Send a file whose upload has begun as `up`.
    pub fn send_pieces(&self, file: &mut File, mut up: Value, progress: Progress) -> Result<()> {
        let id = up["id"].as_str().unwrap_or_default().to_string();
        let mut piece = vec![0; PIECE];
        let mut failed = 0;
        while up["done"] != true {
            let have = up["have"].as_u64().unwrap_or(0);
            let goes_on = progress(have);
            file.seek(SeekFrom::Start(have))?;
            let mut n = 0;
            while n < PIECE {
                match file.read(&mut piece[n..])? {
                    0 => break,
                    more => n += more,
                }
            }
            if n == 0 || !goes_on {
                let _ = self.ask("DELETE", &format!("/api/files/upload/{id}"), &Value::Null);
                return Err(if goes_on {
                    CortexError::invalid("the file became shorter meanwhile")
                } else {
                    stopped()
                });
            }
            let path = format!("/api/files/upload/{id}?from={have}");
            match self.exchange("PUT", &path, &piece[..n]) {
                Ok(answer) => {
                    up = answer?;
                    failed = 0;
                }
                Err(e) if failed == TRIES => return Err(e),
                Err(_) => {
                    failed += 1;
                    std::thread::sleep(Duration::from_millis(250 << failed));
                }
            }
        }
        Ok(())
    }

    /// What the machine does, in some lines.
    fn machine(&self) -> Result<()> {
        let m = self.ask("GET", "/api/machine", &Value::Null)?;
        let text = |v: &Value| plain(v.as_str().unwrap_or_default());
        let bytes = |v: &Value| size(v.as_u64().unwrap_or(0));
        out!(
            "{}: {}, Linux {}",
            text(&m["name"]),
            text(&m["system"]),
            text(&m["kernel"])
        );
        let hours = m["upSeconds"].as_u64().unwrap_or(0) / 3600;
        out!("on for {} days {} hours", hours / 24, hours % 24);
        let warm = m["temperature"].as_f64();
        let warm = warm.map_or(String::new(), |t| format!(", {t} °C"));
        out!(
            "processor: {:.0} %{warm}",
            m["busy"].as_f64().unwrap_or(0.0)
        );
        out!(
            "memory: {} of {}",
            bytes(&m["memoryUsed"]),
            bytes(&m["memory"])
        );
        for disk in m["disks"].as_array().into_iter().flatten() {
            let (free, all) = (bytes(&disk["free"]), bytes(&disk["size"]));
            out!("disk {}: {free} of {all} free", text(&disk["folder"]));
        }
        for wanted in m["attention"].as_array().into_iter().flatten() {
            let detail = text(&wanted["detail"]);
            out!(
                "! {}",
                match text(&wanted["code"]).as_str() {
                    "disk" => format!("the disk at {detail} is nearly full"),
                    "memory" => "the memory is nearly full".into(),
                    "hot" => "the processor is very hot".into(),
                    "service" => format!("the service {detail} has failed"),
                    "restart" => "an update waits for a restart".into(),
                    other => format!("{other} {detail}"),
                }
            );
        }
        Ok(())
    }

    /// What a command asks for: a list, or without one how the machine does.
    pub fn show_machine(
        &self,
        what: Option<&str>,
        service: Option<&str>,
        errors: bool,
    ) -> Result<()> {
        match what {
            None if service.is_none() && !errors => self.machine(),
            what => self.machine_list(what.unwrap_or("log"), service, errors),
        }
    }

    /// The services, the log, the open ports or the waiting updates.
    fn machine_list(&self, what: &str, service: Option<&str>, errors: bool) -> Result<()> {
        let read = |path: &str| self.ask("GET", &format!("/api/machine/{path}"), &Value::Null);
        let text = |v: &Value| plain(v.as_str().unwrap_or_default());
        let rows = |list: Value, name: &str| list[name].as_array().cloned().unwrap_or_default();
        match what {
            "services" => {
                for s in rows(read("services")?, "services") {
                    let (state, name) = (text(&s["active"]), text(&s["name"]));
                    out!("{state:<10} {name}  {}", text(&s["text"]));
                }
            }
            "log" => {
                let mut query = format!("log?errors={errors}");
                if let Some(wanted) = service {
                    let all = rows(read("services")?, "services");
                    let named = |s: &&Value| {
                        let name = s["name"].as_str().unwrap_or_default();
                        name == wanted || name.strip_suffix(".service") == Some(wanted)
                    };
                    let found = all.iter().find(named);
                    let found = found.ok_or_else(|| {
                        CortexError::NotFound(format!("a service named {}", plain(wanted)))
                    })?;
                    let name = encode(found["name"].as_str().unwrap_or_default());
                    query += &format!("&service={name}&own={}", found["own"]);
                }
                // The newest line last, next to the prompt.
                for l in rows(read(&query)?, "lines").iter().rev() {
                    out!("{}: {}", text(&l["from"]), text(&l["text"]));
                }
            }
            "ports" => {
                for p in rows(read("ports")?, "ports") {
                    let open = if p["outside"] == true {
                        "also outside"
                    } else {
                        "only here"
                    };
                    let program = text(&p["program"]);
                    out!("{} {:<6} {open:<13} {program}", text(&p["kind"]), p["port"]);
                }
            }
            _ => {
                let updates = read("updates")?;
                for p in rows(updates.clone(), "packages") {
                    out!("{} {}", text(&p[0]), text(&p[1]));
                }
                let count = updates["packages"].as_array().map_or(0, Vec::len);
                let manager = text(&updates["manager"]);
                eprintln!("{count} updates wait, as of the last look of {manager}");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_in_pieces_is_whole_or_an_error() {
        let read = |data: &'static [u8]| {
            let mut out = Vec::new();
            let mut pieces = Pieces {
                from: data,
                left: 0,
                ended: false,
            };
            pieces.read_to_end(&mut out).map(|_| out)
        };
        let whole = b"3\r\nabc\r\nA\r\n0123456789\r\n0\r\n\r\n";
        assert_eq!(read(whole).unwrap(), b"abc0123456789");
        for cut in [3, 6, 8, 15, whole.len() - 5] {
            assert!(read(&whole[..cut]).is_err(), "{cut}");
        }
    }

    #[test]
    fn a_path_and_a_size_are_written_as_expected() {
        assert_eq!(encode("/a b/ş%"), "/a%20b/%C5%9F%25");
        assert_eq!(decode("/a%20b/%C5%9F%25%2"), "/a b/ş%%2");
        assert_eq!((size(0), size(1536)), ("0 B".into(), "1.5 KB".into()));
    }
}
