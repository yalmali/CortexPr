//! A task on its whole way: from the function that an agent's call ends in,
//! over the encrypted port, to an invented model, and a file back.

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Running, start};
use cortex_core::server_task::Order;
use cortex_link::pair::Servers;
use cortex_link::tasks::give;
use serde_json::{Value, json};

/// Answers each request with the next of `answers`, after `delay`.
fn model(answers: Vec<Value>, delay: u64) -> (String, Arc<Mutex<Vec<Value>>>) {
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
            let body = serde_json::from_slice(&body).unwrap();
            seen.lock().unwrap().push(body);
            std::thread::sleep(Duration::from_millis(delay));
            let delta = answers.next().unwrap_or(json!({ "content": "no more" }));
            let part = json!({ "choices": [{ "delta": delta, "finish_reason": "stop" }] });
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\n\r\ndata: {part}\n\ndata: [DONE]\n\n"
            );
        }
    });
    (address, asked)
}

fn using(tool: &str, input: Value) -> Value {
    json!({ "content": "I look.", "tool_calls": [{ "index": 0, "id": "c", "type": "function",
        "function": { "name": tool, "arguments": input.to_string() } }] })
}

/// The data folder of a computer that is connected with the server.
async fn computer(server: &Running) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let code = server.code().await;
    let place = dir.path().to_path_buf();
    tokio::task::spawn_blocking(move || {
        Servers::in_folder(&place).connect(&code, "home", "work PC")
    })
    .await
    .unwrap()
    .unwrap();
    dir
}

async fn say(data: &tempfile::TempDir, order: Order) -> cortex_core::Result<String> {
    let data = data.path().to_path_buf();
    tokio::task::spawn_blocking(move || give(&data, &order))
        .await
        .unwrap()
}

fn order(text: &str) -> Order {
    Order {
        text: text.into(),
        patience: Some(Duration::from_secs(15)),
        ..Default::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_is_found_on_the_server_and_comes_back() {
    let server = start().await;
    let wanted = server.dir.path().join("bill ü.txt");
    std::fs::write(&wanted, "42 euros").unwrap();
    let (address, asked) = model(
        vec![
            using("give_file", json!({ "path": wanted })),
            json!({ "content": "Here is the bill." }),
            json!({ "content": "It is from May." }),
        ],
        0,
    );
    server.app.store.set_model(&address, "m").unwrap().unwrap();
    let data = computer(&server).await;
    let note = data.path().join("note.txt");
    std::fs::write(&note, "from the computer").unwrap();

    let first = Order {
        files: vec![note],
        ..order("find the bill")
    };
    let said = say(&data, first).await.unwrap();
    assert!(said.starts_with("server task 1 (home): done"), "{said}");
    assert!(said.contains("Here is the bill.") && !said.contains("I look."));
    let line = said.lines().find_map(|l| l.strip_prefix("file: ")).unwrap();
    assert_eq!(std::fs::read_to_string(line).unwrap(), "42 euros");
    assert!(line.starts_with(data.path().to_str().unwrap()));

    // The model knows who speaks, and where the file is that came along.
    let sent = asked.lock().unwrap()[0].clone();
    let system = sent["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("another agent") && system.contains("work PC"));
    let question = sent["messages"][1]["content"].as_str().unwrap();
    let folder = question.rsplit("are in ").next().unwrap();
    let arrived = std::path::Path::new(folder).join("note.txt");
    assert_eq!(
        std::fs::read_to_string(arrived).unwrap(),
        "from the computer"
    );

    // The same task goes on, and an old look does not fetch twice.
    let more = Order {
        id: Some(1),
        ..order("from when?")
    };
    let said = say(&data, more).await.unwrap();
    assert!(said.contains("task 1") && said.contains("It is from May."));
    assert!(!said.contains("file: "));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_computer_that_gave_a_task_cannot_allow_it() {
    let server = start().await;
    let (address, _) = model(
        vec![using("run", json!({ "command": "true", "reason": "r" }))],
        0,
    );
    server.app.store.set_model(&address, "m").unwrap().unwrap();
    let data = computer(&server).await;
    let said = say(&data, order("update everything")).await.unwrap();
    assert!(said.contains("waits for the owner") && said.contains("command: true"));

    let servers = Servers::in_folder(data.path());
    let refused = tokio::task::spawn_blocking(move || {
        let client = servers.find(None).unwrap().client();
        client.ask("POST", "/api/actions/1/allow", &json!({}))
    });
    let refused = refused.await.unwrap().unwrap_err().to_string();
    assert!(refused.contains("cannot allow it"), "{refused}");
    let state = || server.app.store.action(1).unwrap().unwrap().state;
    assert_eq!(state(), "waiting");

    // The owner's browser can. The list says where the task comes from.
    let browser = server.sign_in().await;
    let (_, list) = server.ask("GET /api/tasks", &browser, json!({})).await;
    assert_eq!(list["tasks"][0]["by"], "work PC");
    assert_eq!(list["tasks"][0]["waits"], true);
    let (status, _) = server
        .ask("POST /api/actions/1/deny", &browser, json!({}))
        .await;
    assert_eq!(status, 200);
    assert_eq!(state(), "denied");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_order_twice_is_one_task_and_a_loop_ends() {
    let server = start().await;
    let (address, _) = model(vec![], 300);
    server.app.store.set_model(&address, "m").unwrap().unwrap();
    let chats = &server.app.chats;
    let first = chats.give_task(None, 7, "do it").unwrap().unwrap();
    assert_eq!(chats.give_task(None, 7, "do it").unwrap(), Ok(first));
    let other = chats.give_task(None, 8, "do it").unwrap().unwrap();
    assert_ne!(first, other);
    let mut last = Ok(0);
    for n in 0..45 {
        last = chats.give_task(None, 7, &format!("order {n}")).unwrap();
    }
    assert_eq!(last.unwrap_err().code(), "too_many");
    // Only tasks can be gone on with like this, not a chat of the owner.
    let own = server.app.store.chats().unwrap().len() as i64 + 100;
    let found = chats.give_task(Some(own), 9, "x").unwrap();
    assert_eq!(found.unwrap_err().code(), "not_found");
}
