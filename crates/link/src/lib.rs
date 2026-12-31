//! Speaks to the model that the user chose: a program on this computer or a
//! provider on the internet.
//!
//! Ollama, LM Studio, llama.cpp and most providers answer the same requests,
//! `/v1/embeddings` and `/v1/chat/completions`. On this computer they are asked
//! over plain HTTP. Any other address needs `https://`, with a certificate
//! that this computer trusts. Redirects are not followed, so what is sent goes
//! to the address that the user typed and to no other.

pub mod agent;
pub mod chat;
pub mod client;
#[cfg(feature = "terminal")]
pub mod daily;
pub mod desk;
pub mod fetch;
pub mod fhir;
pub mod files;
pub mod folders;
pub mod keys;
#[cfg(feature = "terminal")]
pub mod know_words;
pub mod mail;
#[cfg(feature = "terminal")]
pub mod mail_words;
pub mod mcp;
pub mod pair;
pub mod settings;
pub mod shared;
#[cfg(feature = "terminal")]
pub mod shared_words;
pub mod tasks;
pub mod update;
mod wire;

use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use cortex_core::meaning::TextModel;
use cortex_core::{CorePaths, CortexError, Result, Store};
use serde::Deserialize;
use url::{Host, Url};

use crate::wire::Wire;

/// A key for where nothing should be stored. A stored one goes before it.
pub const KEY_VARIABLE: &str = "CORTEX_MODEL_KEY";
const CONNECT_TIME: Duration = Duration::from_millis(500);
const CONNECT_TIME_FAR: Duration = Duration::from_secs(5);
const MAX_HEAD_BYTES: usize = 64 * 1024;
const MAX_ANSWER_BYTES: usize = 64 * 1024 * 1024;

/// Prepares new memories and code for search by meaning in the background, for
/// one project or for all. Does nothing until the user connects a model.
pub fn keep_ready(paths: CorePaths, project_id: Option<String>) {
    const PAUSE: Duration = Duration::from_secs(60);
    std::thread::spawn(move || {
        loop {
            // The searches themselves say when the model does not answer.
            let _ = prepare(&paths, project_id.as_deref(), PAUSE);
            std::thread::sleep(PAUSE);
        }
    });
}

fn prepare(paths: &CorePaths, project_id: Option<&str>, time: Duration) -> Result<()> {
    if !paths.db_path.is_file() {
        return Ok(()); // Cortex was never used here.
    }
    let store = Store::open(paths)?;
    if !store.has_text_model() {
        return Ok(());
    }
    let projects = match project_id {
        Some(id) => vec![id.to_string()],
        None => store.list_projects()?.into_iter().map(|p| p.id).collect(),
    };
    for id in projects {
        store.build_meaning(&id, time, |_, _| {})?;
    }
    Ok(())
}

/// Where a model is asked.
#[derive(Debug, Clone, PartialEq)]
pub struct Address {
    host: Host<String>,
    port: u16,
    /// Path in front of `/embeddings`, usually `/v1`.
    base: String,
    /// Another computer, asked over an encrypted connection.
    far: bool,
}

impl Address {
    pub fn parse(address: &str) -> Result<Self> {
        let address = address.trim();
        let full = if address.contains("://") {
            address.to_string()
        } else {
            format!("http://{address}")
        };
        let url = Url::parse(&full)
            .map_err(|e| CortexError::invalid(format!("model address is not valid: {e}")))?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(CortexError::invalid(
                "write the model address as http://localhost:PORT or https://PROVIDER/v1",
            ));
        }
        let host = url
            .host()
            .ok_or_else(|| CortexError::invalid("model address is not valid"))?
            .to_owned();
        let far = url.scheme() == "https";
        let here = match &host {
            Host::Domain(d) => d.eq_ignore_ascii_case("localhost"),
            Host::Ipv4(ip) => ip.is_loopback(),
            Host::Ipv6(ip) => ip.is_loopback(),
        };
        if !far && !here {
            return Err(CortexError::security(
                "another computer is only asked over https://, because the text and the key \
                 would be readable on the way",
            ));
        }
        let base = match url.path().trim_end_matches('/') {
            "" => "/v1",
            path => path
                .trim_end_matches("/embeddings")
                .trim_end_matches("/chat/completions"),
        };
        if !base.is_ascii() || base.contains(char::is_whitespace) {
            return Err(CortexError::invalid("model address is not valid"));
        }
        Ok(Self {
            port: url.port_or_known_default().unwrap_or(80),
            base: base.to_string(),
            host,
            far,
        })
    }

    /// Whether what is sent leaves this computer.
    pub fn is_far(&self) -> bool {
        self.far
    }

    /// `Host` header: some programs refuse a name they do not know.
    fn name(&self) -> String {
        match (self.far, self.port) {
            (true, 443) => self.host.to_string(),
            _ => format!("{}:{}", self.host, self.port),
        }
    }

    /// What a key belongs to.
    fn origin(&self) -> String {
        let scheme = if self.far { "https" } else { "http" };
        format!("{scheme}://{}:{}", self.host, self.port)
    }

    fn sockets(&self) -> Result<Vec<SocketAddr>> {
        let ips: Vec<IpAddr> = match &self.host {
            // Not looked up: the name could lead elsewhere.
            Host::Domain(_) if !self.far => {
                vec![Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()]
            }
            Host::Domain(name) => {
                let found = (name.as_str(), self.port).to_socket_addrs().map_err(|_| {
                    CortexError::Unavailable(format!(
                        "{name} was not found; is this computer online?"
                    ))
                })?;
                return Ok(found.collect());
            }
            Host::Ipv4(ip) => vec![(*ip).into()],
            Host::Ipv6(ip) => vec![(*ip).into()],
        };
        Ok(ips.into_iter().map(|ip| (ip, self.port).into()).collect())
    }
}

/// Whether both addresses lead to the same program or provider, and so to the
/// same key.
pub fn same_place(one: &str, other: &str) -> bool {
    let origin = |address| Address::parse(address).map(|a| a.origin()).ok();
    origin(one).is_some() && origin(one) == origin(other)
}

/// Whether texts sent to this address leave the computer.
pub fn leaves_this_computer(address: &str) -> Result<bool> {
    Ok(Address::parse(address)?.is_far())
}

pub struct ModelLink {
    address: Address,
    model: String,
    /// Tried in place of the kept one.
    new_key: Option<String>,
}

/// Fits [`cortex_core::meaning::Connect`].
pub fn connect(address: &str, model: &str) -> Result<Box<dyn TextModel>> {
    Ok(Box::new(ModelLink::new(address, model)?))
}

impl ModelLink {
    pub fn new(address: &str, model: &str) -> Result<Self> {
        Ok(Self {
            address: Address::parse(address)?,
            model: model.to_string(),
            new_key: None,
        })
    }

    /// Use this key without keeping it, to see whether it is accepted.
    pub fn with_key(mut self, key: &str) -> Result<Self> {
        self.new_key = keys::clean(key)?;
        Ok(self)
    }

    pub fn is_far(&self) -> bool {
        self.address.far
    }

    fn key(&self) -> Result<Option<String>> {
        if self.new_key.is_some() {
            return Ok(self.new_key.clone());
        }
        let kept = match keys::Keys::own() {
            Some(keys) => keys.get(&self.address.origin())?,
            None => None,
        };
        let usable = |key: &String| !key.is_empty() && key.bytes().all(|b| b.is_ascii_graphic());
        Ok(kept
            .or_else(|| std::env::var(KEY_VARIABLE).ok())
            .filter(usable))
    }

    /// Send a request; `body` makes it a POST.
    fn send(&self, path: &str, body: Option<&[u8]>, time: Duration) -> Result<Reply> {
        self.send_to(&format!("{}{path}", self.address.base), body, time)
    }

    fn send_to(&self, path: &str, body: Option<&[u8]>, time: Duration) -> Result<Reply> {
        let far = self.address.far;
        let connect_time = if far {
            CONNECT_TIME_FAR.min(time)
        } else {
            CONNECT_TIME
        };
        let host = self.address.name();
        let stream = self
            .address
            .sockets()?
            .iter()
            .find_map(|a| TcpStream::connect_timeout(a, connect_time).ok())
            .ok_or_else(|| CortexError::Unavailable(format!("nothing answers at {host}")))?;
        stream.set_write_timeout(Some(time))?;
        stream.set_read_timeout(Some(time))?;
        let mut stream = if far {
            Wire::encrypted(stream, &self.address.host)?
        } else {
            Wire::Plain(stream)
        };
        let key = match self.key()? {
            // Here a bearer is only taken for questions, not for the list.
            Some(key) if host == "api.anthropic.com" && body.is_none() => {
                format!("x-api-key: {key}\r\nanthropic-version: 2023-06-01\r\n")
            }
            Some(key) => format!("Authorization: Bearer {key}\r\n"),
            None => String::new(),
        };
        let method = if body.is_some() { "POST" } else { "GET" };
        let body = body.unwrap_or_default();
        let head = format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\n\
             Accept: application/json\r\nUser-Agent: cortex\r\nContent-Length: {}\r\n\
             Connection: close\r\n{key}\r\n",
            body.len()
        );
        stream
            .write_all(head.as_bytes())
            .and_then(|()| stream.write_all(body))
            .and_then(|()| stream.flush())
            .map_err(broken)?;
        Ok(Reply::new(stream))
    }

    /// Why a program did not do what it was asked.
    fn refusal(&self, status: u16, body: &[u8]) -> CortexError {
        // Google says 400 for a wrong key.
        let about_key = status == 400 && reason(body).contains("API key");
        match status {
            _ if about_key || matches!(status, 401 | 403) => CortexError::Unavailable(format!(
                "{} {}, or does not accept the one it got{}",
                self.address.name(),
                keys::WANTED,
                reason(body)
            )),
            402 => CortexError::Unavailable(format!(
                "the provider wants to be paid first{}",
                reason(body)
            )),
            429 => CortexError::Unavailable(format!(
                "the provider's limit is reached; try again later{}",
                reason(body)
            )),
            404 => CortexError::Unavailable(format!(
                "no model '{}' at {}{}",
                self.model,
                self.address.name(),
                reason(body)
            )),
            400 | 413 | 422 | 500 => {
                CortexError::validation(format!("the model refused the text{}", reason(body)))
            }
            other => CortexError::Unavailable(format!(
                "the model program answered {other}{}",
                reason(body)
            )),
        }
    }

    /// How many tokens the model reads at once, if the program is Ollama: it
    /// drops what does not fit without saying so. Others refuse such a text.
    pub fn reads(&self) -> Option<usize> {
        if self.address.far {
            return None;
        }
        let deadline = Instant::now() + CONNECT_TIME;
        let reply = self.send_to("/api/ps", None, CONNECT_TIME).ok()?;
        let (status, body) = reply.all(deadline).ok()?;
        let loaded: serde_json::Value = serde_json::from_slice(&body).ok()?;
        let models = loaded["models"].as_array().filter(|_| status == 200)?;
        let with_tag = format!("{}:latest", self.model);
        let own = models.iter().find(|m| {
            let name = m["name"].as_str();
            name == Some(&self.model) || name == Some(&with_tag)
        });
        let tokens = own.and_then(|m| m["context_length"].as_u64());
        // Not loaded yet: what Ollama uses on a computer without a large
        // graphics card, unless it was told otherwise.
        Some(tokens.map_or(4_096, |t| t as usize))
    }

    /// Whether the other side accepts the key. Who offers no list of models
    /// says it only when it is asked something.
    pub fn check_key(&self) -> Result<()> {
        const TIME: Duration = Duration::from_secs(15);
        let deadline = Instant::now() + TIME;
        let (status, body) = self.send("/models", None, TIME)?.all(deadline)?;
        let refusal = self.refusal(status, &body);
        if status != 200 && keys::is_wanted(&refusal) {
            return Err(refusal);
        }
        Ok(())
    }

    /// Names of the models that the program offers.
    pub fn names(&self, patience: Duration) -> Result<Vec<String>> {
        let deadline = Instant::now() + patience;
        let (status, body) = self.send("/models", None, patience)?.all(deadline)?;
        if status != 200 {
            return Err(self.refusal(status, &body));
        }
        let list: serde_json::Value = serde_json::from_slice(&body).map_err(|_| unreadable())?;
        let models = list["data"].as_array().ok_or_else(unreadable)?;
        Ok(models
            .iter()
            .filter_map(|m| m["id"].as_str().map(str::to_string))
            .collect())
    }
}

fn too_slow() -> CortexError {
    CortexError::Unavailable("the model needs too long to answer".into())
}

fn broken(e: std::io::Error) -> CortexError {
    match e.kind() {
        ErrorKind::WouldBlock | ErrorKind::TimedOut => too_slow(),
        // What the encryption says: a certificate that is not trusted, above all.
        ErrorKind::InvalidData => CortexError::security(format!("the connection is not safe: {e}")),
        _ => CortexError::Unavailable("the model program closed the connection".into()),
    }
}

fn left(deadline: Instant) -> Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(too_slow)
}

fn unreadable() -> CortexError {
    CortexError::Unavailable("this address does not answer like a model program".into())
}

/// An answer that is read piece by piece.
struct Reply {
    stream: Wire,
    /// Read, but not given out yet.
    data: Vec<u8>,
    head: Option<Head>,
    /// Of the current chunk, with the line break behind it.
    chunk_left: usize,
    /// Bytes of the body given out so far.
    taken: usize,
}

enum Piece {
    Some(Vec<u8>),
    /// Nothing came in time; ask again.
    Quiet,
    End,
}

impl Reply {
    fn new(stream: Wire) -> Self {
        Self {
            stream,
            data: Vec::new(),
            head: None,
            chunk_left: 0,
            taken: 0,
        }
    }

    /// The next part of the body. The status is known once this gave a piece
    /// or the end.
    fn next(&mut self, wait: Duration) -> Result<Piece> {
        loop {
            if let Some(piece) = self.take()? {
                return Ok(piece);
            }
            let mut chunk = [0u8; 16 * 1024];
            self.stream.set_read_timeout(Some(wait))?;
            match self.stream.read(&mut chunk) {
                // Without a length the end of the connection is the end.
                Ok(0) => {
                    return match &self.head {
                        Some(h) if h.length.is_none() && !h.chunked => Ok(Piece::End),
                        _ => Err(broken(ErrorKind::UnexpectedEof.into())),
                    };
                }
                Ok(n) => self.data.extend_from_slice(&chunk[..n]),
                Err(e) => match e.kind() {
                    ErrorKind::Interrupted => {}
                    ErrorKind::WouldBlock | ErrorKind::TimedOut => return Ok(Piece::Quiet),
                    _ => return Err(broken(e)),
                },
            }
        }
    }

    /// What can be given out of the bytes that are here.
    fn take(&mut self) -> Result<Option<Piece>> {
        if self.head.is_none() {
            let Some(end) = self.data.windows(4).position(|w| w == b"\r\n\r\n") else {
                return if self.data.len() > MAX_HEAD_BYTES {
                    Err(unreadable())
                } else {
                    Ok(None)
                };
            };
            self.head = Some(Head::parse(&self.data[..end]).ok_or_else(unreadable)?);
            self.data.drain(..end + 4);
        }
        let Some(head) = &self.head else {
            return Ok(None);
        };
        // These have no body, whatever their lines say.
        if matches!(head.status, 204 | 304) {
            return Ok(Some(Piece::End));
        }
        if head.chunked {
            return self.take_chunk();
        }
        let left = head.length.map_or(usize::MAX, |n| n - self.taken);
        if left == 0 {
            return Ok(Some(Piece::End));
        }
        Ok(self.give(left))
    }

    fn take_chunk(&mut self) -> Result<Option<Piece>> {
        // The last two are the line break behind the chunk.
        if (1..=2).contains(&self.chunk_left) {
            let n = self.chunk_left.min(self.data.len());
            self.data.drain(..n);
            self.chunk_left -= n;
        }
        if self.chunk_left == 0 {
            let Some(end) = self.data.windows(2).position(|w| w == b"\r\n") else {
                return if self.data.len() > MAX_HEAD_BYTES {
                    Err(unreadable())
                } else {
                    Ok(None)
                };
            };
            let size = std::str::from_utf8(&self.data[..end])
                .ok()
                .and_then(|s| usize::from_str_radix(s.split(';').next()?.trim(), 16).ok())
                .filter(|n| *n <= MAX_ANSWER_BYTES)
                .ok_or_else(unreadable)?;
            self.data.drain(..end + 2);
            if size == 0 {
                return Ok(Some(Piece::End));
            }
            self.chunk_left = size + 2;
        }
        let piece = self.give(self.chunk_left.saturating_sub(2));
        if let Some(Piece::Some(bytes)) = &piece {
            self.chunk_left -= bytes.len();
        }
        Ok(piece)
    }

    fn give(&mut self, most: usize) -> Option<Piece> {
        let n = most.min(self.data.len());
        if n == 0 {
            return None;
        }
        self.taken += n;
        Some(Piece::Some(self.data.drain(..n).collect()))
    }

    fn status(&self) -> u16 {
        self.head.as_ref().map_or(0, |h| h.status)
    }

    /// Status and whole body.
    fn all(mut self, deadline: Instant) -> Result<(u16, Vec<u8>)> {
        let mut body = Vec::new();
        loop {
            match self.next(left(deadline)?)? {
                Piece::Some(bytes) => body.extend_from_slice(&bytes),
                Piece::Quiet => return Err(too_slow()),
                Piece::End => return Ok((self.status(), body)),
            }
            if body.len() > MAX_ANSWER_BYTES {
                return Err(unreadable());
            }
        }
    }
}

struct Head {
    status: u16,
    length: Option<usize>,
    chunked: bool,
    lines: Vec<(String, String)>,
}

impl Head {
    /// A line by its name in small letters.
    fn value(&self, name: &str) -> Option<&str> {
        let line = self.lines.iter().find(|(n, _)| n == name);
        line.map(|(_, value)| value.as_str())
    }

    fn parse(bytes: &[u8]) -> Option<Self> {
        // Some sites write names of files in the letters of their country.
        let text = String::from_utf8_lossy(bytes);
        let mut lines = text.split("\r\n");
        let status = lines
            .next()?
            .strip_prefix("HTTP/1.")?
            .split(' ')
            .nth(1)?
            .parse()
            .ok()?;
        let mut head = Self {
            status,
            length: None,
            chunked: false,
            lines: Vec::new(),
        };
        for line in lines {
            let (name, value) = line.split_once(':')?;
            let value = value.trim();
            if name.eq_ignore_ascii_case("content-length") {
                head.length = Some(value.parse().ok().filter(|n| *n <= MAX_ANSWER_BYTES)?);
            } else if name.eq_ignore_ascii_case("transfer-encoding") {
                head.chunked = value.to_ascii_lowercase().ends_with("chunked");
            }
            head.lines
                .push((name.to_ascii_lowercase(), value.to_string()));
        }
        if head.chunked {
            head.length = None;
        }
        Some(head)
    }
}

#[derive(Deserialize)]
struct Answer {
    data: Vec<Row>,
}

#[derive(Deserialize)]
struct Row {
    #[serde(default)]
    index: usize,
    embedding: Vec<f32>,
}

/// The reason a program gives, on one line.
fn reason(body: &[u8]) -> String {
    let value: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
    // Google puts the error into a list.
    let value = value.get(0).unwrap_or(&value);
    let error = &value["error"];
    // Mistral has no `error` around it.
    let bare = value["detail"].as_str().or(value["message"].as_str());
    let text = error["message"]
        .as_str()
        .or(error.as_str())
        .or(bare)
        .unwrap_or("");
    let line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(160)
        .collect();
    if line.is_empty() {
        String::new()
    } else {
        format!(": {line}")
    }
}

impl TextModel for ModelLink {
    fn embed(&self, texts: &[String], patience: Duration) -> Result<Vec<Vec<f32>>> {
        let body = serde_json::to_vec(&serde_json::json!({
            "model": self.model,
            "input": texts,
            "encoding_format": "float",
        }))?;
        let deadline = Instant::now() + patience;
        let reply = self.send("/embeddings", Some(&body), patience)?;
        let (status, body) = reply.all(deadline)?;
        if status != 200 {
            return Err(self.refusal(status, &body));
        }
        let mut answer: Answer = serde_json::from_slice(&body).map_err(|_| unreadable())?;
        answer.data.sort_by_key(|r| r.index); // stable: all 0 when it is left out
        Ok(answer.data.into_iter().map(|r| r.embedding).collect())
    }
}
