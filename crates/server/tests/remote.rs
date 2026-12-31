//! The remote desktop from the side of the server and of a paired computer.
//! In the place of Selkies stands something that gives back what it gets.

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::time::Duration;

use common::{Running, start};
use cortex_link::pair::Servers;
use cortex_server::clock;
use serde_json::{Value, json};

/// Answers "is it on?", and to everything else with the same bytes.
fn desktop(r: &Running) {
    let desk = &r.app.remote.desk;
    desk.prepare(48_615).unwrap();
    let listener = UnixListener::bind(desk.socket()).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            std::thread::spawn(move || {
                let mut data = vec![0u8; 50_000];
                while let Ok(n @ 1..) = stream.read(&mut data) {
                    if data.starts_with(b"GET /api/") {
                        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n");
                        return;
                    }
                    if stream.write_all(&data[..n]).is_err() {
                        return;
                    }
                }
            });
        }
    });
}

fn paired(r: &Running, code: &cortex_link::pair::Code) -> cortex_link::client::Client {
    let servers = Servers::in_folder(&r.dir.path().join("near"));
    servers.connect(code, "home", "laptop").unwrap().client()
}

fn port_of(page: &str) -> u16 {
    let rest = page.strip_prefix("http://127.0.0.1:").unwrap();
    rest.split('/').next().unwrap().parse().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paired_computer_sees_it_until_it_is_removed() {
    let r = start().await;
    let code = r.code().await;
    desktop(&r);
    let near = tokio::task::block_in_place(|| paired(&r, &code));
    let (page, port) = tokio::task::block_in_place(|| near.show_desk(true, None)).unwrap();
    assert_eq!(port_of(&page), port);
    let guests = r.app.remote.desk.guests();
    let guest = guests.values().next().unwrap();
    assert_eq!((guest.name.as_str(), guest.control), ("laptop", true));

    tokio::task::block_in_place(|| {
        // Much at once in both directions, as pictures and moves are.
        let mut browser = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let wait = Duration::from_secs(20);
        browser.set_read_timeout(Some(wait)).unwrap();
        let sent: Vec<u8> = (0..6_000_000u32).map(|n| (n % 251) as u8).collect();
        let mut out = browser.try_clone().unwrap();
        let all = sent.clone();
        let writer = std::thread::spawn(move || out.write_all(&all).unwrap());
        let mut back = vec![0u8; sent.len()];
        browser.read_exact(&mut back).unwrap();
        writer.join().unwrap();
        assert!(back == sent, "something was changed on the way");

        // The second window uses the same port, the first token ends.
        let (_, same) = near.show_desk(false, Some(port)).unwrap();
        assert_eq!(same, port);
        let guests = r.app.remote.desk.guests();
        assert_eq!(guests.len(), 1);
        assert!(!guests.values().next().unwrap().control);

        let devices = r.app.store.devices().unwrap();
        let laptop = devices.iter().find(|d| d.name == "laptop").unwrap();
        r.app.store.remove_device(laptop.id).unwrap();
        // What was open closes by itself.
        assert_eq!(browser.read(&mut back).unwrap_or(0), 0);
        clock::by_time(&r.app).unwrap();
        assert!(r.app.remote.desk.guests().is_empty());
        let mut again = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut answer = String::new();
        again.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 502"), "{answer}");
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_else_gets_in() {
    let r = start().await;
    let secret = r.sign_in().await;
    let ask = json!({ "control": true });
    let (status, why) = r.ask("POST /api/desk/open", &secret, ask.clone()).await;
    assert_eq!((status, &why["error"]), (409, &json!("desk")), "it is off");
    desktop(&r);
    let (status, _) = r.ask("POST /api/desk/open", "wrong", ask.clone()).await;
    assert_eq!(status, 401);

    // Somebody who works on a shared project is not the owner.
    let (_, made) = r
        .ask("POST /api/people", &secret, json!({ "name": "Ada" }))
        .await;
    let code = made["code"].as_str().unwrap();
    let link = code.rsplit('/').next().unwrap();
    let sign = json!({ "link": link, "name": "Ada's computer" });
    let (_, ada) = r.ask("POST /api/sign-in", "", sign).await;
    let ada = ada["secret"].as_str().unwrap();
    let (status, _) = r.ask("POST /api/desk/open", ada, ask).await;
    assert!(status >= 400, "{status}");
    assert!(r.app.remote.desk.guests().is_empty());
    for (who, first) in [(ada, "403"), ("wrong", "403"), (secret.as_str(), "101")] {
        let line = format!(
            "GET /api/desk/line HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {who}\r\n\r\n"
        );
        let mut stream = TcpStream::connect(("127.0.0.1", r.port)).unwrap();
        stream.write_all(line.as_bytes()).unwrap();
        let mut start = [0u8; 12];
        tokio::task::block_in_place(|| stream.read_exact(&mut start)).unwrap();
        assert_eq!(&start[9..], first.as_bytes());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_uses_the_program_beside_it() {
    let r = start().await;
    let secret = r.sign_in().await;
    let home = r.dir.path();
    let program = home.join("cortex-desk");
    let text = format!(
        "#!/bin/sh\necho \"$*\" >> {0}/words\ncase $1 in\nstatus) echo '{{\"ready\":\"1\",\"on\":true}}';;\n\
         get) echo 'cortex-desk: no way there' >&2; exit 1;;\nesac\n",
        home.display()
    );
    std::fs::write(&program, text).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let on = json!({ "do": "on", "clipboard": true, "sound": "yes; reboot" });
    let (status, state): (u16, Value) = r.ask("POST /api/desk", &secret, on).await;
    assert_eq!(status, 200, "{state}");
    assert_eq!(
        (&state["program"], &state["on"]),
        (&json!(true), &json!(true))
    );
    let words = std::fs::read_to_string(home.join("words")).unwrap();
    let port = r.port.checked_add(1000).unwrap_or(r.port - 1000);
    assert_eq!(
        words,
        format!("on --port={port} --clipboard\nstatus --json\n")
    );
    let (_, mut state) = r
        .ask("POST /api/desk", &secret, json!({ "do": "get" }))
        .await;
    while state["fetching"] == true {
        tokio::time::sleep(Duration::from_millis(20)).await;
        state = r.ask("GET /api/desk", &secret, json!({})).await.1;
    }
    assert_eq!(state["problem"], "no way there");
    let (status, _) = r
        .ask("POST /api/desk", &secret, json!({ "do": "serve" }))
        .await;
    assert_eq!(status, 409);
}
