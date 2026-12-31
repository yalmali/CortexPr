//! The server from a terminal, on the same machine or from another computer.
//! The commands ask the running server, as the page does, so an answer goes on
//! when the terminal is closed.

use std::io::{BufRead, BufReader, IsTerminal, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use cortex_core::{CortexError, Result};
use serde_json::{Value, json};

use crate::pair::Place;

/// Version of the requests; raised when older programs can no longer use them.
pub const API: u64 = 1;

const MAX_HEAD_BYTES: u64 = 64 * 1024;

enum Way {
    /// The server runs here, with this port.
    Here(u16),
    Far(Place),
}

pub struct Client {
    way: Way,
    /// Signs the requests in.
    key: String,
}

fn no_answer() -> CortexError {
    CortexError::Unavailable("no Cortex server answers there".into())
}

/// Beginning of an answer; the content is read separately.
pub(crate) struct Reply {
    pub status: u16,
    lines: Vec<(String, String)>,
}

impl Reply {
    fn read(from: &mut impl BufRead) -> Result<Self> {
        let mut head = from.take(MAX_HEAD_BYTES);
        let mut line = || -> Result<String> {
            let mut line = String::new();
            head.read_line(&mut line)?;
            Ok(line.trim_end().to_string())
        };
        let status = line()?.split(' ').nth(1).and_then(|s| s.parse().ok());
        let status = status.ok_or_else(no_answer)?;
        let mut lines = Vec::new();
        loop {
            let line = line()?;
            if line.is_empty() {
                return Ok(Self { status, lines });
            }
            let (name, value) = line.split_once(':').ok_or_else(no_answer)?;
            lines.push((name.to_ascii_lowercase(), value.trim().to_string()));
        }
    }

    pub fn value(&self, name: &str) -> Option<&str> {
        let line = self.lines.iter().find(|(n, _)| n == name);
        line.map(|(_, value)| value.as_str())
    }
}

impl Client {
    pub fn here(port: u16, key: String) -> Self {
        let way = Way::Here(port);
        Self { way, key }
    }

    pub(crate) fn far(place: Place, key: String) -> Self {
        let way = Way::Far(place);
        Self { way, key }
    }

    /// Where the server is, unless it runs here, and what signs in there.
    pub(crate) fn far_place(&self) -> Option<(&Place, &str)> {
        match &self.way {
            Way::Here(_) => None,
            Way::Far(place) => Some((place, &self.key)),
        }
    }

    fn is_far(&self) -> bool {
        matches!(self.way, Way::Far(_))
    }

    /// Send a request, with these additional lines in its head, and read the
    /// beginning of the answer.
    pub(crate) fn open(
        &self,
        method: &str,
        path: &str,
        lines: &str,
        body: &[u8],
    ) -> Result<(Reply, Box<dyn BufRead>)> {
        let head = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\n\
             Content-Length: {}\r\n{lines}\r\n",
            self.key,
            body.len()
        );
        let request = [head.as_bytes(), body].concat();
        let mut answer: Box<dyn BufRead> = match &self.way {
            Way::Here(port) => {
                let mut stream = TcpStream::connect(("127.0.0.1", *port)).map_err(|_| {
                    CortexError::Unavailable(format!("no server answers at port {port}"))
                })?;
                stream.set_read_timeout(Some(Duration::from_secs(60)))?;
                stream.write_all(&request)?;
                Box::new(BufReader::new(stream))
            }
            Way::Far(place) => {
                let mut stream = place.connect()?;
                stream.write_all(&request)?;
                stream.flush()?;
                Box::new(BufReader::new(stream))
            }
        };
        let reply = Reply::read(&mut answer)?;
        Ok((reply, answer))
    }

    /// The answer, or as `Err` what the server says when it refuses. The outer
    /// error is one of the connection, which can be worth another try.
    pub fn answer(
        &self,
        method: &str,
        path: &str,
        body: &[u8],
    ) -> Result<std::result::Result<Value, Value>> {
        let (reply, mut from) = self.open(method, path, "", body)?;
        let mut data = Vec::new();
        from.read_to_end(&mut data)?;
        let value: Value = serde_json::from_slice(&data).map_err(|_| no_answer())?;
        Ok(if reply.status == 200 {
            Ok(value)
        } else {
            Err(value)
        })
    }

    pub(crate) fn exchange(&self, method: &str, path: &str, body: &[u8]) -> Result<Result<Value>> {
        let answer = self.answer(method, path, body)?;
        Ok(answer.map_err(|why| CortexError::Unavailable(self.reason(&why))))
    }

    pub fn ask(&self, method: &str, path: &str, input: &Value) -> Result<Value> {
        self.exchange(method, path, input.to_string().as_bytes())?
    }

    /// What is set on the server. Refuses one that speaks a newer language.
    pub fn state(&self) -> Result<Value> {
        let state = self.ask("GET", "/api/state", &Value::Null)?;
        if state["api"].as_u64().unwrap_or(1) > API {
            return Err(CortexError::Unavailable(
                "the server is newer than this program; update Cortex here".into(),
            ));
        }
        Ok(state)
    }

    /// Ask in a chat (a new one without `chat`) and print the answer while it
    /// is written. Gives the chat back.
    fn question(&self, chat: Option<i64>, project: &str, agent: bool, text: &str) -> Result<i64> {
        let input = json!({ "chat": chat, "project": project, "agent": agent, "text": text });
        let sent = self.ask("POST", "/api/chats", &input)?;
        let chat = sent["chat"].as_i64().ok_or_else(no_answer)?;
        let now = self.ask("GET", &format!("/api/chats/{chat}"), &Value::Null)?;
        let last = now["messages"].as_array().and_then(|m| m.last());
        let id = last.and_then(|m| m["id"].as_i64()).ok_or_else(no_answer)?;
        let mut from = 0;
        let mut seen = Vec::new();
        let state = loop {
            let path = format!("/api/messages/{id}/{from}");
            let news = self.ask("GET", &path, &Value::Null)?;
            print!("{}", plain(news["text"].as_str().unwrap_or_default()));
            std::io::stdout().flush()?;
            from = news["next"].as_u64().unwrap_or(from);
            self.follow_actions(&news, &mut seen)?;
            if news["state"] != "running" {
                break news;
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        println!();
        match state["state"].as_str().unwrap_or_default() {
            "done" => {}
            "failed" => {
                let why = match state["error"].as_str().unwrap_or_default() {
                    "steps" => "it worked for 40 steps and was stopped; ask it to go on".into(),
                    code @ ("limit" | "no_price") => reason(&json!({ "error": code })),
                    why => plain(why),
                };
                return Err(CortexError::Unavailable(why));
            }
            "cut" => eprintln!("(the model stopped at its length limit)"),
            _ => eprintln!("(stopped before the end)"),
        }
        let now = self.ask("GET", &format!("/api/chats/{chat}"), &Value::Null)?;
        let messages = now["messages"].as_array().into_iter().flatten();
        let sources = messages.last().and_then(|m| m["sources"].as_array());
        for title in sources.into_iter().flatten().filter_map(Value::as_str) {
            eprintln!("memory: {}", plain(title));
        }
        Ok(chat)
    }

    /// One question, or without `text` a conversation, one line each.
    /// With `agent` a new chat is one of the agent, which works on the server.
    pub fn chat(
        &self,
        chat: Option<i64>,
        project: Option<&str>,
        agent: bool,
        text: &str,
    ) -> Result<()> {
        let project = match project {
            Some(name) => self.project(name)?,
            None => String::new(),
        };
        let mut chat = chat;
        if !text.trim().is_empty() {
            chat = Some(self.question(chat, &project, agent, text)?);
        } else {
            let input = std::io::stdin();
            let shown = input.is_terminal();
            loop {
                if shown {
                    eprint!("> ");
                }
                let mut line = String::new();
                if input.lock().read_line(&mut line)? == 0 {
                    break;
                }
                if !line.trim().is_empty() {
                    match self.question(chat, &project, agent, &line) {
                        Ok(id) => chat = Some(id),
                        Err(e) if shown => eprintln!("error: {e:#}"),
                        Err(e) => return Err(e),
                    }
                }
            }
        }
        if let Some(chat) = chat {
            let program = if self.is_far() {
                "cortex server"
            } else {
                "cortex-server"
            };
            eprintln!("go on with: {program} chat --chat {chat}");
        }
        Ok(())
    }

    fn project(&self, wanted: &str) -> Result<String> {
        let state = self.state()?;
        let projects: Vec<(&str, &str)> = state["projects"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| Some((p["id"].as_str()?, p["name"].as_str()?)))
            .collect();
        let fits: Vec<_> = projects
            .iter()
            .filter(|(id, name)| *id == wanted || *name == wanted)
            .collect();
        match fits.as_slice() {
            [(id, _)] => Ok(id.to_string()),
            found => {
                let list = if found.is_empty() {
                    projects
                } else {
                    found.iter().map(|p| **p).collect()
                };
                let list: Vec<String> = list.iter().map(|(i, n)| format!("{i} {n}")).collect();
                let list = plain(&list.join(", "));
                Err(CortexError::invalid(format!("choose one project: {list}")))
            }
        }
    }

    pub fn list_chats(&self) -> Result<()> {
        let found = self.ask("GET", "/api/chats", &Value::Null)?;
        for chat in found["chats"].as_array().into_iter().flatten() {
            let title = chat["title"].as_str().unwrap_or_default();
            println!("{}\t{}", chat["id"], plain(title));
        }
        Ok(())
    }

    fn reason(&self, answer: &Value) -> String {
        let why = reason(answer);
        // The commands that it names are those of the server.
        let there = self.is_far() && why.contains("`cortex-server");
        why + if there { " on the server" } else { "" }
    }
}

pub(crate) fn reason(answer: &Value) -> String {
    let known = match answer["error"].as_str().unwrap_or_default() {
        "no_model" => "no model is connected; `cortex-server model use NAME` does it",
        "sign_in" => "the server does not know this computer any more; connect it again",
        "link_not_valid" => "the code was used or is too old; make a new one on the server",
        "address" => "this is not an address; give only a name or number, without a port",
        "busy" => "this chat is being answered, or too many others are",
        "too_long" => "the text is too long",
        "not_found" => "not found",
        "empty" => "nothing was asked",
        "limit" => {
            "with this question the limit for this month could be passed; see `cortex-server spending`"
        }
        "no_price" => {
            "there is a limit, but no price of this model; see `cortex-server spending --help`"
        }
        "amount" => "give both prices with the limit, none below zero",
        "key" => {
            "the provider wants a key, or another one; `cortex-server model key ADDRESS` sets it"
        }
        "no_access" => "the server may not do this: it runs without administrator rights",
        "exists" => "something with this name is there already",
        "not_allowed" => {
            "not possible there: the name is not valid, or the place belongs to the system or to the secrets of the server"
        }
        "disk_full" => "there is not enough space on the disk of the server",
        "wrong_kind" => "this is not a file that can be opened",
        "no_tool" => "the system of the server has no program for this",
        "halted" => "the agent is stopped; `cortex-server agent resume` lets it work again",
        "own_task" => {
            "this computer gave the task, so it cannot allow it, too; use the page or a terminal of the server"
        }
        "too_many" => "too many orders in one hour; wait before the next one",
        "decided" => "this was already decided",
        "went_back" => "it had already gone back",
        "undo_changed" => {
            let files = answer["files"].as_array().into_iter().flatten();
            let files: Vec<&str> = files.filter_map(Value::as_str).collect();
            return plain(&format!(
                "changed again since, so not undone: {}",
                files.join(", ")
            ));
        }
        "no_feed" => "there is no feed and no calendar at this address, and the page names none",
        "exists_already" => "this is connected already",
        "too_many_sources" => "there are too many connections",
        "mail_password" => {
            "the mail server does not accept this password; most providers want an app password"
        }
        "mail_microsoft" => {
            "Outlook, Hotmail and Live do not let other programs in with a password any more"
        }
        "mail_unknown" => "the connection ended while the mail was going out; it may have arrived",
        "no_mail_address" => "one of the addresses is no mail address",
        "no_mailbox" => "connect a mailbox first",
        "no_event" => "check the title and the times: the end cannot be before the start",
        "no_job" => "check the name, the order and the time, which has to be in the future",
        "not_for_you" => "your place in this project does not allow that",
        "name_taken" => "this name is taken",
        "name" => "this name does not fit",
        "no_git" => "the server has no git; install the package `git` there",
        "old_git" => "the git of the server is too old; it needs 2.38 or newer",
        "empty_project" => "the project is still empty; its owner has to share the code first",
        "nothing_new" => "the project already has all of this",
        "not_a_change" => "the server could not read this change",
        "incomplete" => {
            "this copy does not have its whole history; get a new one with `project get`"
        }
        "too_large" => "this is too large",
        "not_own" => {
            "whoever sent something cannot accept it: another person does it or, for the owner, another device, such as the page"
        }
        "not_open" => "this is not possible any more; look at its state",
        "is_first" => "the beginning of a project cannot be undone",
        "taken" => "somebody else is at this; with --over you take it over",
        "needs_check" => "without a check somebody has to look at each change",
        "undo_not_kept" => "the earlier file was too large to keep",
        "undo_unknown" => "the earlier state is no longer kept",
        code => return plain(answer["detail"].as_str().unwrap_or(code)),
    };
    known.to_string()
}

/// A model or a title must not steer the terminal.
pub fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_text_cannot_steer_the_terminal() {
        let text = "a\u{1b}]52;c;eA==\u{7}b\r\u{9b}2Jc\n\td";
        assert_eq!(super::plain(text), "a]52;c;eA==b2Jc\n\td");
    }
}
