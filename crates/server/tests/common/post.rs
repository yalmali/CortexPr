//! An invented mail server: it keeps what programs say to it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub const PASSWORD: &str = "abcd efgh ijkl mnop";
pub const PLAIN: &str = "abcdefghijklmnop";

#[derive(Default)]
pub struct Post {
    pub messages: Vec<String>,
    pub folder: u32,
    /// What programs said, for both servers.
    pub heard: Vec<String>,
    pub sent: Vec<String>,
    /// End the connection instead of taking a message.
    pub breaks: bool,
}

pub struct MailServer {
    pub imap: String,
    pub smtp: String,
    pub post: Arc<Mutex<Post>>,
}

fn listen(post: &Arc<Mutex<Post>>, talk: fn(TcpStream, &Mutex<Post>)) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let place = listener.local_addr().unwrap().to_string();
    let post = post.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            talk(stream.unwrap(), &post);
        }
    });
    place
}

pub fn mail_server() -> MailServer {
    let post = Arc::new(Mutex::new(Post {
        folder: 5,
        ..Post::default()
    }));
    MailServer {
        imap: listen(&post, imap),
        smtp: listen(&post, smtp),
        post,
    }
}

fn line(from: &mut BufReader<TcpStream>) -> Option<String> {
    let mut line = String::new();
    let n = from.read_line(&mut line).ok()?;
    (n > 0).then(|| line.trim_end().to_string())
}

fn imap(mut to: TcpStream, post: &Mutex<Post>) {
    let mut from = BufReader::new(to.try_clone().unwrap());
    let mut say = |text: &str| to.write_all(text.as_bytes()).unwrap();
    say("* OK ready\r\n");
    while let Some(mut said) = line(&mut from) {
        // Names and passwords come in pieces.
        while said.ends_with('}') {
            let at = said.rfind('{').unwrap();
            let n: usize = said[at + 1..said.len() - 1].parse().unwrap();
            said.truncate(at);
            say("+ go on\r\n");
            let mut piece = vec![0; n];
            from.read_exact(&mut piece).unwrap();
            said.push_str(&String::from_utf8(piece).unwrap());
            said.push_str(&line(&mut from).unwrap());
        }
        let mut post = post.lock().unwrap();
        post.heard.push(said.clone());
        let (tag, command) = said.split_once(' ').unwrap();
        let words: Vec<&str> = command.split(' ').collect();
        match words.as_slice() {
            ["LOGIN", user, password] if (*user, *password) != ("ada@example.org", PLAIN) => {
                say(&format!("{tag} NO [AUTHENTICATIONFAILED] wrong\r\n"));
                continue;
            }
            ["EXAMINE", _] => say(&format!(
                "* {} EXISTS\r\n* OK [UIDVALIDITY {}] x\r\n* OK [UIDNEXT {}] x\r\n",
                post.messages.len(),
                post.folder,
                post.messages.len() + 1
            )),
            ["UID", "SEARCH", rest @ ..] => {
                let all = 1..=post.messages.len();
                let first = match rest {
                    ["UID", range] => range.split(':').next().unwrap().parse().unwrap(),
                    _ => 1,
                };
                // As the standard has it: `*` is the last one, however old.
                let first = first.min(post.messages.len());
                let found: Vec<String> =
                    all.filter(|n| *n >= first).map(|n| n.to_string()).collect();
                say(&format!("* SEARCH {}\r\n", found.join(" ")));
            }
            ["UID", "FETCH", n, ..] => {
                let text = &post.messages[n.parse::<usize>().unwrap() - 1];
                say(&format!(
                    "* {n} FETCH (UID {n} BODY[]<0> {{{}}}\r\n{text})\r\n",
                    text.len()
                ));
            }
            _ => {}
        }
        say(&format!("{tag} OK done\r\n"));
    }
}

fn smtp(mut to: TcpStream, post: &Mutex<Post>) {
    let mut from = BufReader::new(to.try_clone().unwrap());
    let mut say = |text: &str| {
        let _ = to.write_all(text.as_bytes());
    };
    say("220 hello\r\n");
    while let Some(said) = line(&mut from) {
        post.lock().unwrap().heard.push(said.clone());
        if said.starts_with("EHLO") {
            say("250-here\r\n250-SIZE 1000\r\n250 AUTH LOGIN PLAIN\r\n");
        } else if said.starts_with("AUTH PLAIN ") {
            say("235 ok\r\n");
        } else if said == "RCPT TO:<nobody@example.org>" {
            say("550 no such user\r\n");
        } else if said == "DATA" {
            say("354 go\r\n");
            let mut message = String::new();
            while let Some(said) = line(&mut from).filter(|l| l != ".") {
                message.push_str(&said);
                message.push('\n');
            }
            let mut post = post.lock().unwrap();
            post.sent.push(message);
            if post.breaks {
                return;
            }
            say("250 taken\r\n");
        } else {
            say("250 ok\r\n");
        }
    }
}

pub fn message(id: &str, title: &str, text: &str) -> String {
    format!(
        "From: Ben <ben@example.org>\r\nTo: ada@example.org\r\nSubject: {title}\r\n\
         Message-ID: <{id}@example.org>\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{text}\r\n"
    )
}

/// Every test of a program keeps its passwords in one folder, as a server does.
pub fn keep_keys() -> PathBuf {
    let program = std::env::current_exe().unwrap();
    let folder = program.parent().unwrap().join("test-keys");
    cortex_link::keys::keep_in(&folder);
    folder
}
