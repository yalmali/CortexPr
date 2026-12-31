//! Tools of other programs, asked over the Model Context Protocol: a program
//! on this computer that is spoken to in lines, or an address.
//!
//! The version of 2026-07-28 is tried first (`server/discover`), then the
//! older handshake. Whatever a tool says about itself or answers is text of
//! strangers. A call that got lost is never repeated: it may have happened.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cortex_core::{CortexError, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use crate::fetch::{clean, is_local, sockets};
use crate::keys::Keys;
use crate::wire::Wire;
use crate::{Head, Piece, Reply};

const VERSION: &str = "2026-07-28";
const OLD_VERSION: &str = "2025-11-25";
/// A program that does not know the new question may say nothing at all.
const SILENCE: Duration = Duration::from_secs(4);
/// The first start of a program can include its download.
const START_TIME: Duration = Duration::from_secs(180);
const LIST_TIME: Duration = Duration::from_secs(30);
const CONNECT_TIME: Duration = Duration::from_secs(10);
const TICK: Duration = Duration::from_millis(250);
const MAX_LINE: u64 = 8 * 1024 * 1024;
const MAX_TOOLS: usize = 500;
const MAX_TEXT: usize = 200_000;
/// The problem of an address that lets nobody in without a token.
pub const SIGN_IN: &str = "mcp_sign_in";
/// The address has forgotten this session and did nothing: begin another one.
pub const ENDED: &str = "mcp_ended";
/// Of what a program writes beside its answers the end is kept.
const LOG: usize = 1000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tool {
    pub name: String,
    pub description: String,
    /// JSON Schema of its input.
    pub input: Value,
    /// It says that it changes nothing. Nobody checks that.
    pub only_reads: bool,
}

#[derive(Debug, PartialEq)]
pub struct Called {
    pub text: String,
    pub failed: bool,
}

/// Whether to go on waiting.
pub type GoesOn<'a> = &'a dyn Fn() -> bool;

enum Way {
    Program {
        child: Child,
        to: Option<ChildStdin>,
        lines: Receiver<String>,
        /// The end of what it wrote beside its answers: why it does not work.
        log: Arc<Mutex<String>>,
    },
    Address {
        url: Url,
        local: bool,
        /// Name and value, some of them secret.
        lines: Vec<(String, String)>,
        session: Option<String>,
    },
}

pub struct Session {
    way: Way,
    count: i64,
    /// The version that both speak; None before that is known.
    version: Option<String>,
    is_new: bool,
}

/// What came back for a question.
enum Answer {
    Result(Value),
    Error { code: i64, message: String },
}

fn gone() -> CortexError {
    CortexError::Unavailable("the program ended or closed the connection".into())
}

fn slow() -> CortexError {
    CortexError::Unavailable("the program needs too long to answer".into())
}

fn stopped() -> CortexError {
    CortexError::Unavailable("stopped".into())
}

fn strange() -> CortexError {
    CortexError::Unavailable("this does not answer like a program with tools (MCP)".into())
}

fn short(text: &str) -> String {
    let line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(300)
        .collect();
    line.trim().to_string()
}

fn answer(message: Value) -> Answer {
    match message.get("error") {
        Some(error) => Answer::Error {
            code: error["code"].as_i64().unwrap_or(0),
            message: short(error["message"].as_str().unwrap_or_default()),
        },
        None => Answer::Result(message["result"].clone()),
    }
}

impl Session {
    /// Speak with a program. The caller says how it is started, and has to see
    /// to it that it ends when this is gone.
    pub fn with_program(mut command: Command, goes_on: GoesOn) -> Result<Self> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let (to, from) = (child.stdin.take(), child.stdout.take());
        let from = from.ok_or_else(gone)?;
        let (send, lines) = channel();
        std::thread::spawn(move || {
            use std::io::Read;
            let mut from = BufReader::new(from);
            loop {
                let mut line = Vec::new();
                match (&mut from).take(MAX_LINE).read_until(b'\n', &mut line) {
                    Ok(n) if n > 0 && line.ends_with(b"\n") => {}
                    _ => return,
                }
                if send
                    .send(String::from_utf8_lossy(&line).into_owned())
                    .is_err()
                {
                    return;
                }
            }
        });
        let log = Arc::new(Mutex::new(String::new()));
        if let Some(mut said) = child.stderr.take() {
            let log = log.clone();
            std::thread::spawn(move || {
                use std::io::Read;
                let mut part = [0; 1024];
                while let Ok(n @ 1..) = said.read(&mut part) {
                    let mut log = log.lock().unwrap_or_else(|e| e.into_inner());
                    log.push_str(&String::from_utf8_lossy(&part[..n]));
                    let extra = log.chars().count().saturating_sub(LOG);
                    *log = log.chars().skip(extra).collect();
                }
            });
        }
        let way = Way::Program {
            child,
            to,
            lines,
            log,
        };
        Self::begin(way, goes_on)
    }

    /// Speak with an address. `lines` are headers such as `Authorization`.
    pub fn with_address(
        address: &str,
        lines: Vec<(String, String)>,
        goes_on: GoesOn,
    ) -> Result<Self> {
        let url = clean(address)?;
        let local = is_local(&url);
        if url.scheme() != "https" && !local {
            return Err(CortexError::security(
                "another network is only asked over https://",
            ));
        }
        let is_plain = |text: &str| text.bytes().all(|b| (b' '..=b'~').contains(&b));
        if !lines
            .iter()
            .all(|(n, v)| is_plain(n) && is_plain(v) && !n.contains([':', ' ']) && !n.is_empty())
        {
            return Err(CortexError::invalid("this is no header"));
        }
        let way = Way::Address {
            url,
            local,
            lines,
            session: None,
        };
        Self::begin(way, goes_on)
    }

    fn begin(way: Way, goes_on: GoesOn) -> Result<Self> {
        let mut session = Self {
            way,
            count: 0,
            version: None,
            is_new: true,
        };
        session.greet(goes_on)?;
        Ok(session)
    }

    fn greet(&mut self, goes_on: GoesOn) -> Result<()> {
        let deadline = Instant::now() + START_TIME;
        let first = self.say("server/discover", json!({}))?;
        let is_program = matches!(self.way, Way::Program { .. });
        let patience = if is_program { SILENCE } else { START_TIME };
        let mut old = None;
        let mut found = match first {
            Said::Answered(answer) => Some(answer),
            Said::Waits(id) => self.wait(&[id], Instant::now() + patience, goes_on)?,
        };
        if found.is_none() {
            // A slow start, or a program that ignores what it does not know.
            // Whichever question it answers first says which one it is.
            let Said::Waits(asked) = self.initialize()? else {
                return Err(strange());
            };
            old = Some(asked);
            found = self.wait(&[asked - 1, asked], deadline, goes_on)?;
        }
        let answered_old = |a: &Value| old.is_some() && a["id"].as_i64() == old;
        let found = found.ok_or_else(slow)?;
        if !answered_old(&found) {
            let supports = |list: &Value| {
                let list = list.as_array().into_iter().flatten();
                list.into_iter().any(|v| v == VERSION)
            };
            if supports(&found["result"]["supportedVersions"]) {
                self.version = Some(VERSION.into());
                return Ok(());
            }
            if found["error"]["code"] == -32022 || !found["result"].is_null() {
                return Err(CortexError::Unavailable(
                    "the program speaks only versions of MCP that are not known here".into(),
                ));
            }
        }
        // An older one.
        self.is_new = false;
        let welcome = if answered_old(&found) {
            found
        } else {
            let asked = match old {
                Some(asked) => Said::Waits(asked),
                None => self.initialize()?,
            };
            match asked {
                Said::Answered(answer) => answer,
                Said::Waits(id) => self.wait(&[id], deadline, goes_on)?.ok_or_else(slow)?,
            }
        };
        let version = match answer(welcome) {
            Answer::Result(result) => result["protocolVersion"].as_str().map(str::to_string),
            Answer::Error { message, .. } => {
                return Err(CortexError::Unavailable(format!(
                    "the program does not start: {message}"
                )));
            }
        };
        self.version = Some(version.ok_or_else(strange)?);
        self.notify("notifications/initialized", json!({}))
    }

    fn initialize(&mut self) -> Result<Said> {
        let me = json!({
            "protocolVersion": OLD_VERSION, "capabilities": {},
            "clientInfo": { "name": "cortex", "version": env!("CARGO_PKG_VERSION") },
        });
        let is_new = std::mem::replace(&mut self.is_new, false);
        let said = self.say("initialize", me);
        self.is_new = is_new;
        said
    }

    fn question(&mut self, method: &str, mut params: Value) -> Value {
        self.count += 1;
        if self.is_new {
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion": VERSION,
                "io.modelcontextprotocol/clientCapabilities": {},
                "io.modelcontextprotocol/clientInfo":
                    { "name": "cortex", "version": env!("CARGO_PKG_VERSION") },
            });
        }
        json!({ "jsonrpc": "2.0", "id": self.count, "method": method, "params": params })
    }

    fn say(&mut self, method: &str, params: Value) -> Result<Said> {
        let message = self.question(method, params);
        self.send(&message)
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<()> {
        let message = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        self.send(&message).map(|_| ())
    }

    fn send(&mut self, message: &Value) -> Result<Said> {
        self.send_until(message, "", &[], Instant::now() + START_TIME, &|| true)
    }

    fn send_until(
        &mut self,
        message: &Value,
        name: &str,
        params: &[(String, String)],
        deadline: Instant,
        goes_on: GoesOn,
    ) -> Result<Said> {
        let id = message["id"].as_i64();
        let version = self.version.clone();
        let is_new = self.is_new;
        match &mut self.way {
            Way::Program { to, .. } => {
                let to = to.as_mut().ok_or_else(gone)?;
                to.write_all(format!("{message}\n").as_bytes())
                    .and_then(|()| to.flush())
                    .map_err(|_| gone())?;
                Ok(Said::Waits(id.unwrap_or(0)))
            }
            Way::Address {
                url,
                local,
                lines,
                session,
            } => {
                let mut head: Vec<(&str, &str)> = lines
                    .iter()
                    .map(|(n, v)| (n.as_str(), v.as_str()))
                    .collect();
                let method = message["method"].as_str().unwrap_or_default();
                if is_new {
                    head.push(("MCP-Protocol-Version", VERSION));
                    head.push(("Mcp-Method", method));
                    if !name.is_empty() {
                        head.push(("Mcp-Name", name));
                    }
                    head.extend(params.iter().map(|(n, v)| (n.as_str(), v.as_str())));
                } else if let Some(version) = &version {
                    head.push(("MCP-Protocol-Version", version));
                }
                if let Some(session) = session {
                    head.push(("Mcp-Session-Id", session));
                }
                let body = message.to_string();
                let (head, found) = post(url, *local, &head, &body, id, deadline, goes_on)?;
                if method == "initialize" {
                    *session = head.value("mcp-session-id").map(str::to_string);
                }
                if matches!(head.status, 401 | 403) {
                    return Err(CortexError::Unavailable(SIGN_IN.into()));
                }
                if head.status == 404 && session.is_some() {
                    return Err(CortexError::Unavailable(ENDED.into()));
                }
                match (id, found) {
                    (None, _) => Ok(Said::Waits(0)),
                    (Some(_), Some(found)) => Ok(Said::Answered(found)),
                    // An older one does not know the first question.
                    (Some(id), None) if method == "server/discover" => {
                        Ok(Said::Answered(json!({ "id": id, "error": { "code": 0 } })))
                    }
                    (Some(_), None) if head.status != 200 => Err(CortexError::Unavailable(
                        format!("the address answered {}", head.status),
                    )),
                    _ => Err(strange()),
                }
            }
        }
    }

    /// Wait for the answer to one of these questions; None if nothing came.
    fn wait(&mut self, ids: &[i64], until: Instant, goes_on: GoesOn) -> Result<Option<Value>> {
        loop {
            let Way::Program { to, lines, log, .. } = &mut self.way else {
                return Ok(None);
            };
            if !goes_on() {
                return Err(stopped());
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            let line = match lines.recv_timeout(left.min(TICK)) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    // Its last words may still be on their way.
                    std::thread::sleep(TICK);
                    let log = log.lock().unwrap_or_else(|e| e.into_inner());
                    let last = log.lines().rev().find(|l| !l.trim().is_empty());
                    return Err(match last {
                        Some(last) => {
                            CortexError::Unavailable(format!("the program ended: {}", short(last)))
                        }
                        None => gone(),
                    });
                }
            };
            // Some write other things between their messages.
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if message.get("method").is_some() {
                if let Some(answer) = refuse(&message)
                    && let Some(to) = to
                {
                    to.write_all(format!("{answer}\n").as_bytes())
                        .and_then(|()| to.flush())
                        .map_err(|_| gone())?;
                }
            } else if message["id"].as_i64().is_some_and(|id| ids.contains(&id)) {
                return Ok(Some(message));
            }
        }
    }

    fn ask(
        &mut self,
        method: &str,
        params: Value,
        (name, lines): (&str, &[(String, String)]),
        time: Duration,
        goes_on: GoesOn,
    ) -> Result<Answer> {
        let deadline = Instant::now() + time;
        let message = self.question(method, params);
        let id = message["id"].clone();
        let found = match self.send_until(&message, name, lines, deadline, goes_on)? {
            Said::Answered(found) => Ok(Some(found)),
            Said::Waits(id) => self.wait(&[id], deadline, goes_on),
        };
        match found {
            Ok(Some(found)) => Ok(answer(found)),
            ended => {
                // Its work is of no use any more.
                let why = json!({ "requestId": id, "reason": "not wanted any more" });
                let _ = self.notify("notifications/cancelled", why);
                Err(ended.err().unwrap_or_else(slow))
            }
        }
    }

    pub fn tools(&mut self, goes_on: GoesOn) -> Result<Vec<Tool>> {
        let mut tools = Vec::new();
        let mut next: Option<String> = None;
        for _ in 0..50 {
            let params = match &next {
                Some(cursor) => json!({ "cursor": cursor }),
                None => json!({}),
            };
            let page = match self.ask("tools/list", params, ("", &[]), LIST_TIME, goes_on)? {
                Answer::Result(page) => page,
                // It has none.
                Answer::Error { code: -32601, .. } => return Ok(tools),
                Answer::Error { message, .. } => return Err(CortexError::Unavailable(message)),
            };
            let list = page["tools"].as_array().ok_or_else(strange)?;
            tools.extend(list.iter().filter_map(tool));
            next = page["nextCursor"].as_str().map(str::to_string);
            if next.is_none() || tools.len() >= MAX_TOOLS {
                break;
            }
        }
        tools.truncate(MAX_TOOLS);
        Ok(tools)
    }

    /// Use a tool, once.
    pub fn call(
        &mut self,
        tool: &Tool,
        input: &Value,
        time: Duration,
        goes_on: GoesOn,
    ) -> Result<Called> {
        let params = json!({ "name": tool.name, "arguments": input });
        let lines = param_lines(&tool.input, input);
        Ok(
            match self.ask("tools/call", params, (&tool.name, &lines), time, goes_on)? {
                Answer::Result(result) => called(&result),
                Answer::Error { code, message } => Called {
                    text: format!("error {code}: {message}"),
                    failed: true,
                },
            },
        )
    }
}

enum Said {
    Answered(Value),
    /// The answer comes later, with this number.
    Waits(i64),
}

fn tool(value: &Value) -> Option<Tool> {
    let name = value["name"].as_str()?;
    let is_name = (1..=128).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-./".contains(&b));
    is_name.then(|| Tool {
        name: name.to_string(),
        description: value["description"].as_str().unwrap_or_default().into(),
        input: value["inputSchema"].clone(),
        only_reads: value["annotations"]["readOnlyHint"] == true,
    })
}

/// Values that an address wants to have in its headers, too. Which ones, the
/// schema of the tool says.
fn param_lines(schema: &Value, input: &Value) -> Vec<(String, String)> {
    let properties = schema["properties"].as_object().into_iter().flatten();
    let lines = properties.filter_map(|(property, about)| {
        let name = about["x-mcp-header"].as_str()?;
        let is_name = name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        let value = match &input[property] {
            Value::String(text) => text.clone(),
            value @ (Value::Bool(_) | Value::Number(_)) => value.to_string(),
            _ => return None,
        };
        let is_plain = value.bytes().all(|b| (b' '..=b'~').contains(&b)) && value.trim() == value;
        let value = if is_plain {
            value
        } else {
            let code = data_encoding::BASE64.encode(value.as_bytes());
            format!("=?base64?{code}?=")
        };
        (is_name && !name.is_empty()).then(|| (format!("Mcp-Param-{name}"), value))
    });
    lines.collect()
}

/// The answer to what a program asks of us: nothing is offered here.
fn refuse(message: &Value) -> Option<Value> {
    let id = message.get("id").filter(|id| !id.is_null())?;
    Some(if message["method"] == "ping" {
        json!({ "jsonrpc": "2.0", "id": id, "result": {} })
    } else {
        json!({ "jsonrpc": "2.0", "id": id,
                "error": { "code": -32601, "message": "not offered" } })
    })
}

fn called(result: &Value) -> Called {
    let kind = result["resultType"].as_str().unwrap_or("complete");
    if kind != "complete" {
        return Called {
            text: "The tool wants to ask a person something first. That is not possible here."
                .into(),
            failed: true,
        };
    }
    let mut parts = Vec::new();
    for part in result["content"].as_array().into_iter().flatten() {
        let text = |value: &Value| value.as_str().map(str::to_string);
        parts.push(match part["type"].as_str().unwrap_or_default() {
            "text" => text(&part["text"]).unwrap_or_default(),
            "resource" => {
                text(&part["resource"]["text"]).unwrap_or_else(|| "(a file, not shown)".into())
            }
            "resource_link" => text(&part["uri"]).unwrap_or_default(),
            other => format!("({}, not shown)", short(other)),
        });
    }
    if parts.is_empty() && !result["structuredContent"].is_null() {
        parts.push(result["structuredContent"].to_string());
    }
    Called {
        text: parts.join("\n").chars().take(MAX_TEXT).collect(),
        failed: result["isError"] == true,
    }
}

/// Send a message to an address and read until the answer to `id` is there.
fn post(
    url: &Url,
    local: bool,
    lines: &[(&str, &str)],
    body: &str,
    id: Option<i64>,
    deadline: Instant,
    goes_on: GoesOn,
) -> Result<(Head, Option<Value>)> {
    let host = url.host_str().unwrap_or_default();
    let name = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    };
    let stream = sockets(url, local)?
        .iter()
        .find_map(|a| TcpStream::connect_timeout(a, CONNECT_TIME).ok())
        .ok_or_else(|| CortexError::Unavailable(format!("nothing answers at {name}")))?;
    stream.set_write_timeout(Some(CONNECT_TIME))?;
    stream.set_read_timeout(Some(CONNECT_TIME))?;
    let mut stream = match (url.scheme(), url.host()) {
        ("https", Some(host)) => Wire::encrypted(stream, &host.to_owned())?,
        _ => Wire::Plain(stream),
    };
    let query = url.query().map(|q| format!("?{q}")).unwrap_or_default();
    let mut head = format!(
        "POST {}{query} HTTP/1.1\r\nHost: {name}\r\nUser-Agent: cortex\r\n\
         Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\n\
         Accept-Encoding: identity\r\nContent-Length: {}\r\nConnection: close\r\n",
        url.path(),
        body.len()
    );
    for (line, value) in lines {
        head.push_str(&format!("{line}: {value}\r\n"));
    }
    stream
        .write_all(format!("{head}\r\n{body}").as_bytes())
        .and_then(|()| stream.flush())
        .map_err(|_| gone())?;
    let mut reply = Reply::new(stream);
    let (mut data, mut read, mut ended) = (Vec::new(), 0, false);
    let is_ours = |message: &Value| id.is_some() && message["id"].as_i64() == id;
    let found = loop {
        let is_stream = reply
            .head
            .as_ref()
            .and_then(|h| h.value("content-type"))
            .is_some_and(|kind| kind.starts_with("text/event-stream"));
        if is_stream {
            // Whole events only; each ends with an empty line.
            let found = events(&data[read..]).find_map(|(end, event)| {
                read += end;
                let message = serde_json::from_str::<Value>(&event).ok()?;
                is_ours(&message).then_some(message)
            });
            if found.is_some() {
                break found;
            }
        }
        if ended {
            // An error may have no number.
            let message = serde_json::from_slice::<Value>(&data).ok();
            break message.filter(|m| is_ours(m) || m["error"].is_object());
        }
        if !goes_on() {
            return Err(stopped());
        }
        let left = deadline.checked_duration_since(Instant::now());
        match reply.next(
            left.ok_or_else(slow)?
                .min(TICK)
                .max(Duration::from_millis(1)),
        )? {
            Piece::Some(bytes) => data.extend_from_slice(&bytes),
            Piece::Quiet => {}
            Piece::End => ended = true,
        }
        if data.len() as u64 > MAX_LINE {
            return Err(strange());
        }
    };
    let head = reply.head.take().ok_or_else(strange)?;
    Ok((head, found))
}

/// The events that are whole: how many bytes each took, and its data.
fn events(data: &[u8]) -> impl Iterator<Item = (usize, String)> {
    let mut rest = data;
    std::iter::from_fn(move || {
        let (mut taken, mut text) = (0, Vec::new());
        loop {
            let end = rest[taken..].iter().position(|b| *b == b'\n')?;
            let line = &rest[taken..taken + end];
            taken += end + 1;
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if line.is_empty() {
                rest = &rest[taken..];
                return Some((taken, text.join("\n")));
            }
            if let Some(data) = line.strip_prefix(b"data:") {
                let data = data.strip_prefix(b" ").unwrap_or(data);
                text.push(String::from_utf8_lossy(data).into_owned());
            }
        }
    })
}

impl Drop for Session {
    fn drop(&mut self) {
        let Way::Program { child, to, .. } = &mut self.way else {
            return;
        };
        // The end of its input tells a program to end.
        drop(to.take());
        for _ in 0..20 {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Keep a secret of a connection under its number and a name such as `API_KEY`.
pub fn keep_secret(keys: &Keys, connection: i64, name: &str, secret: &str) -> Result<()> {
    if secret.len() > 8192 || secret.chars().any(char::is_control) {
        return Err(CortexError::invalid("this does not look like a key"));
    }
    keys.keep(&format!("mcp:{connection}:{name}"), secret)
}

pub fn forget_secret(keys: &Keys, connection: i64, name: &str) -> Result<()> {
    keys.forget(&format!("mcp:{connection}:{name}")).map(|_| ())
}

pub fn forget_secrets(keys: &Keys, connection: i64) -> Result<()> {
    keys.forget_all(&format!("mcp:{connection}:"))
}

/// Start what a connection is, with its secrets. `names` are those of its
/// variables or headers; `program` gives the command to start, if it is one.
pub fn open(
    keys: &Keys,
    connection: i64,
    names: &[String],
    place: Place,
    goes_on: GoesOn,
) -> Result<Session> {
    let mut secrets = Vec::new();
    for name in names {
        let secret = keys.get(&format!("mcp:{connection}:{name}"))?;
        let secret = secret.ok_or_else(|| CortexError::Unavailable(SIGN_IN.into()))?;
        secrets.push((name.clone(), secret));
    }
    match place {
        Place::Program(mut command) => {
            command.envs(secrets);
            Session::with_program(command, goes_on)
        }
        Place::Address(address) => Session::with_address(address, secrets, goes_on),
    }
}

pub enum Place<'a> {
    Program(Command),
    Address(&'a str),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_events_are_read() {
        let data = b": hi\n\ndata: {\"a\":\ndata: 1}\n\r\nid: 3\ndata: x";
        let found: Vec<_> = events(data).collect();
        assert_eq!(found.len(), 2);
        assert_eq!(found[1].1, "{\"a\":\n1}");
        assert_eq!(found[0].0 + found[1].0, data.len() - 13);
    }

    #[test]
    fn results_become_text() {
        let result = json!({ "content": [
            { "type": "text", "text": "a" }, { "type": "image", "data": "x" },
            { "type": "resource", "resource": { "uri": "f", "text": "b" } } ] });
        assert_eq!(called(&result).text, "a\n(image, not shown)\nb");
        let result = json!({ "content": [], "structuredContent": { "n": 1 }, "isError": true });
        assert_eq!(
            called(&result),
            Called {
                text: "{\"n\":1}".into(),
                failed: true
            }
        );
        assert!(called(&json!({ "resultType": "input_required" })).failed);
    }
}
