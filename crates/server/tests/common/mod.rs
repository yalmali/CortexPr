//! A server in a temporary folder, for the tests that use a real connection.
#![allow(dead_code)] // Each test program uses a part of it.

pub mod post;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use cortex_core::CorePaths;
use cortex_link::pair::Code;
use cortex_server::acts::Acts;
use cortex_server::chat::Chats;
use cortex_server::files::Files;
use cortex_server::host::Host;
use cortex_server::landing::Landing;
use cortex_server::network::Network;
use cortex_server::remote::{Desk, Remote};
use cortex_server::store::ServerStore;
use cortex_server::transfer::Tickets;
use cortex_server::trash::Trash;
use cortex_server::web::{App, listen, serve};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Gives one of `answers` after the other and keeps what it was asked.
pub fn model(answers: Vec<Value>) -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    std::thread::spawn(move || {
        let mut answers = answers.into_iter();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut from = BufReader::new(stream.try_clone().unwrap());
            let (mut first, mut length) = (String::new(), 0);
            from.read_line(&mut first).unwrap();
            loop {
                let mut line = String::new();
                from.read_line(&mut line).unwrap();
                if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
                if line.trim().is_empty() {
                    break;
                }
            }
            if first.starts_with("GET") {
                let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\n\r\n");
                continue;
            }
            let mut body = vec![0; length];
            from.read_exact(&mut body).unwrap();
            seen.lock()
                .unwrap()
                .push(serde_json::from_slice(&body).unwrap());
            let delta = answers
                .next()
                .unwrap_or(json!({ "content": "nothing more" }));
            let part = json!({ "choices": [{ "delta": delta, "finish_reason": "stop" }] });
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\n\r\ndata: {part}\n\ndata: [DONE]\n\n"
            );
        }
    });
    (address, asked)
}

pub fn using(tool: &str, input: Value) -> Value {
    json!({ "reasoning_content": "hm", "tool_calls": [{ "index": 0, "id": "c1",
        "type": "function", "function": { "name": tool, "arguments": input.to_string() } }] })
}

pub fn free_port() -> u16 {
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    free.local_addr().unwrap().port()
}

pub struct Running {
    pub dir: tempfile::TempDir,
    pub app: Arc<App>,
    pub port: u16,
    pub task: tokio::task::JoinHandle<()>,
}

pub async fn start() -> Running {
    let dir = tempfile::tempdir().unwrap();
    let listener = listen(0).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let home = dir.path();
    let store = Arc::new(ServerStore::open(&home.join("data")).unwrap());
    let network = Network::new(&home.join("data"), store.clone(), free_port()).unwrap();
    let files = Arc::new(Files::new(&home.join("data"), &home.join("cortex")));
    let acts = Arc::new(Acts::new(
        store.clone(),
        files.clone(),
        &home.join("data"),
        home.to_path_buf(),
        home.join("helper.sock"),
    ));
    let app = Arc::new(App {
        landing: Landing::new(store.clone(), acts.clone(), &home.join("data")),
        files,
        copies: Default::default(),
        trash: Trash::new(&home.join("share")),
        tickets: Tickets::default(),
        remote: Remote::new(Desk::at(home.join("desk")), home.join("cortex-server")),
        network,
        chats: Chats::new(store.clone(), CorePaths::new(home.join("cortex")), acts),
        store,
        host: Host::new(home.join("share"), home.join("config"), "/opt/cs".into()),
        port,
        started: Instant::now(),
        stop,
    });
    let task = tokio::spawn(serve(listener, app.clone(), stopped));
    Running {
        dir,
        app,
        port,
        task,
    }
}

impl Running {
    /// Send bytes as they are and read the whole answer.
    pub async fn bytes(&self, request: &[u8]) -> Vec<u8> {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).await.unwrap();
        stream.write_all(request).await.unwrap();
        let mut answer = Vec::new();
        // A refused request can end with a reset after the answer.
        let _ = stream.read_to_end(&mut answer).await;
        answer
    }

    pub async fn raw(&self, request: &str) -> (u16, String) {
        let answer = self.bytes(request.as_bytes()).await;
        let answer = String::from_utf8_lossy(&answer).into_owned();
        let status = answer.get(9..12).and_then(|s| s.parse().ok()).unwrap_or(0);
        (status, answer)
    }

    pub async fn ask(&self, what: &str, secret: &str, body: Value) -> (u16, Value) {
        let body = body.to_string();
        let (status, answer) = self
            .raw(&format!(
                "{what} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {secret}\r\n\
                 Content-Length: {}\r\n\r\n{body}",
                self.port,
                body.len()
            ))
            .await;
        let data = answer.split_once("\r\n\r\n").map_or("", |(_, data)| data);
        (status, serde_json::from_str(data).unwrap_or_default())
    }

    pub async fn sign_in(&self) -> String {
        let link = self.app.store.new_link().unwrap();
        let body = json!({ "link": link, "name": "Firefox, Linux" });
        let (status, data) = self.ask("POST /api/sign-in", "", body).await;
        assert_eq!(status, 200);
        data["secret"].as_str().unwrap().to_string()
    }
}

impl Running {
    /// Open the port for other computers and make a code for one.
    pub async fn code(&self) -> Code {
        let secret = self.sign_in().await;
        let body = json!({ "address": "127.0.0.1" });
        let (status, made) = self.ask("POST /api/pair", &secret, body).await;
        assert_eq!(status, 200);
        // The port opens in the background.
        for _ in 0..200 {
            if TcpStream::connect(("127.0.0.1", self.app.network.port))
                .await
                .is_ok()
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        made["code"].as_str().unwrap().parse().unwrap()
    }
}
