//! The server over a real connection, in temporary folders only.

use cortex_link::pair::{Code, Servers};
mod common;

use common::start;
#[cfg(feature = "page")]
use cortex_server::host::Host;
use cortex_server::network::Network;
use cortex_server::store::{ServerStore, lock, now_ms, restore};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

#[tokio::test]
async fn nothing_is_told_or_done_without_signing_in() {
    let s = start().await;
    for what in [
        "GET /api/state",
        "POST /api/link",
        "POST /api/network",
        "POST /api/pair",
        "GET /api/files",
        "GET /api/files/trash",
        "POST /api/files/download",
        "POST /api/files/delete",
        "PUT /api/files/upload/x?from=0",
        "GET /api/machine",
        "GET /api/machine/log",
        "POST /api/backup",
        "POST /api/boot",
        "POST /api/page-at-start",
        "POST /api/stop",
        "DELETE /api/devices/1",
        "POST /api/model",
        "POST /api/model/names",
        "POST /api/model/key",
        "POST /api/search-model",
        "POST /api/spending",
        "GET /api/chats",
        "POST /api/chats",
        "GET /api/chats/1",
        "DELETE /api/chats/1",
        "GET /api/messages/2/0",
        "POST /api/messages/2/stop",
        "GET /api/anything",
    ] {
        for secret in ["", "wrong"] {
            let (status, data) = s.ask(what, secret, json!({ "on": true })).await;
            assert_eq!((status, &data["error"]), (401, &json!("sign_in")), "{what}");
        }
    }
    assert!(s.app.store.backups().unwrap().is_empty());
    assert!(!*s.app.stop.borrow());
}

#[tokio::test]
async fn a_link_signs_in_one_browser_once() {
    let s = start().await;
    let link = s.app.store.new_link().unwrap();
    let body = json!({ "link": link, "name": "A\u{7}\nB" });
    let (first, data) = s.ask("POST /api/sign-in", "", body.clone()).await;
    let (second, refused) = s.ask("POST /api/sign-in", "", body).await;
    assert_eq!((first, second), (200, 401));
    assert_eq!(refused["error"], "link_not_valid");
    let secret = data["secret"].as_str().unwrap();
    let (status, state) = s.ask("GET /api/state", secret, json!({})).await;
    assert_eq!(status, 200);
    assert_eq!(state["devices"][0]["name"], "AB");
    // Neither secret is in the files.
    s.app.store.backup().unwrap();
    let data = s.dir.path().join("data");
    for file in ["server.db", "server.db-wal"] {
        let bytes = std::fs::read(data.join(file)).unwrap();
        for plain in [&link, secret] {
            assert!(!bytes.windows(plain.len()).any(|w| w == plain.as_bytes()));
        }
    }
}

#[tokio::test]
async fn old_links_and_unused_devices_end() {
    let s = start().await;
    let secret = s.sign_in().await;
    let link = s.app.store.new_link().unwrap();
    let conn = rusqlite::Connection::open(s.dir.path().join("data/server.db")).unwrap();
    conn.execute("UPDATE links SET expires_at = ?1", [now_ms() - 1])
        .unwrap();
    assert!(s.app.store.sign_in(&link, "x").unwrap().is_none());
    assert!(s.app.store.device(&secret).unwrap().is_some());
    let month = 30 * 24 * 60 * 60 * 1000;
    conn.execute("UPDATE devices SET last_seen = ?1", [now_ms() - month - 1])
        .unwrap();
    assert!(s.app.store.device(&secret).unwrap().is_none());
    assert!(s.app.store.devices().unwrap().is_empty());
}

#[tokio::test]
async fn a_removed_browser_is_out_at_once() {
    let s = start().await;
    let (one, two) = (s.sign_in().await, s.sign_in().await);
    let (_, state) = s.ask("GET /api/state", &two, json!({})).await;
    let what = format!("DELETE /api/devices/{}", state["thisDevice"]);
    assert_eq!(s.ask(&what, &one, json!({})).await.0, 200);
    assert_eq!(s.ask(&what, &one, json!({})).await.0, 404);
    assert_eq!(s.ask("GET /api/state", &two, json!({})).await.0, 401);
    assert_eq!(s.ask("GET /api/state", &one, json!({})).await.0, 200);
}

#[tokio::test]
async fn pages_of_other_sites_are_refused() {
    let s = start().await;
    let port = s.port;
    let get = |headers: String| format!("GET / HTTP/1.1\r\n{headers}\r\n");
    for (headers, expected) in [
        (format!("Host: 127.0.0.1:{port}\r\n"), 200),
        // The other end of a tunnel.
        ("Host: localhost:9000\r\n".into(), 200),
        (
            "Host: localhost:9000\r\nOrigin: http://localhost:9000\r\n".into(),
            200,
        ),
        (format!("Host: evil.example:{port}\r\n"), 403),
        (format!("Host: 127.0.0.1.evil.example:{port}\r\n"), 403),
        (
            format!("Host: 127.0.0.1:{port}\r\nOrigin: http://evil.example\r\n"),
            403,
        ),
        (
            format!("Host: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:1\r\n"),
            403,
        ),
        (format!("Host: 127.0.0.1:{port}\r\nOrigin: null\r\n"), 403),
        (String::new(), 403),
    ] {
        assert_eq!(s.raw(&get(headers.clone())).await.0, expected, "{headers}");
    }
}

#[tokio::test]
async fn unclear_and_too_large_requests_are_refused() {
    let s = start().await;
    let host = format!("Host: 127.0.0.1:{}\r\n", s.port);
    let post = |rest: &str| format!("POST /api/sign-in HTTP/1.1\r\n{host}{rest}");
    for (request, expected) in [
        (post("Transfer-Encoding: chunked\r\n\r\n0\r\n\r\n"), 411),
        (
            post("Content-Length: 1\r\nContent-Length: 2\r\n\r\n{}"),
            400,
        ),
        (post("Content-Length: +2\r\n\r\n{}"), 400),
        (post("Content-Length: 99999999\r\n\r\n"), 413),
        (
            post("Content-Length: 2\r\n\r\n{}GET / HTTP/1.1\r\n\r\n"),
            400,
        ),
        (post(&format!("X: {}\r\n\r\n", "a".repeat(40_000))), 431),
        (post(&format!("{host}\r\n")), 400),
        ("nonsense\r\n\r\n".into(), 400),
        (post("Content-Length: 5\r\n\r\n[1,2]"), 401),
    ] {
        let short: String = request.chars().take(120).collect();
        assert_eq!(s.raw(&request).await.0, expected, "{short}");
    }
}

#[tokio::test]
async fn every_answer_forbids_foreign_scripts() {
    let s = start().await;
    for path in [
        "/",
        "/text.js",
        "/chat.js",
        "/model.js",
        "/server.js",
        "/mail.js",
        "/app.js",
        "/app.css",
        "/icon.png",
        "/api/state",
    ] {
        let request = format!("GET {path} HTTP/1.1\r\nHost: localhost:{}\r\n\r\n", s.port);
        let answer = s.raw(&request).await.1.to_lowercase();
        assert!(
            answer.contains("default-src 'none'; script-src 'self'"),
            "{path}"
        );
        assert!(answer.contains("frame-ancestors 'none'"), "{path}");
        assert!(answer.contains("x-content-type-options: nosniff"), "{path}");
        assert!(!answer.contains("access-control-allow-origin"), "{path}");
    }
}

/// This copy was built here and knows no address for new versions.
#[tokio::test]
async fn the_owner_sees_the_version_and_can_end_the_weekly_look() {
    let server = start().await;
    assert_eq!(server.ask("GET /api/update", "", json!({})).await.0, 401);
    let secret = server.sign_in().await;
    let (status, view) = server.ask("GET /api/update", &secret, json!({})).await;
    assert_eq!(status, 200);
    assert_eq!(view["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        (&view["set"], &view["newer"]),
        (&json!(false), &serde_json::Value::Null)
    );
    let press = |what| server.ask("POST /api/update", &secret, json!({ "do": what }));
    assert_eq!(press("off").await.1["off"], true);
    assert_eq!(press("on").await.1["off"], false);
    assert_eq!(press("else").await.0, 400);
    for what in ["look", "install", "back"] {
        let (status, why) = press(what).await;
        assert_eq!((status, &why["error"]), (409, &json!("upgrade")), "{what}");
    }
}

#[tokio::test]
async fn stopping_from_the_page_ends_the_server() {
    let s = start().await;
    let secret = s.sign_in().await;
    assert_eq!(s.ask("POST /api/stop", &secret, json!({})).await.0, 200);
    let end = tokio::time::timeout(std::time::Duration::from_secs(5), s.task);
    end.await.expect("still running").unwrap();
    assert!(TcpStream::connect(("127.0.0.1", s.port)).await.is_err());
}

#[test]
fn a_backup_comes_back_without_old_sign_ins() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let store = ServerStore::open(&data).unwrap();
    let link = store.new_link().unwrap();
    let secret = store.sign_in(&link, "one").unwrap().unwrap();
    let backup = store.backup().unwrap();
    assert_eq!(store.backups().unwrap(), [backup]);
    let file = std::fs::read_dir(data.join("backups")).unwrap().next();
    let file = file.unwrap().unwrap().path();
    drop(store);

    let running = lock(&data).unwrap().unwrap();
    assert!(
        restore(&data, &file).is_err(),
        "replaced under a running server"
    );
    drop(running);

    let kept = restore(&data, &file).unwrap().unwrap();
    let store = ServerStore::open(&data).unwrap();
    assert!(store.device(&secret).unwrap().is_none());
    let old = rusqlite::Connection::open(kept).unwrap();
    let devices: i64 = old
        .query_row("SELECT COUNT(*) FROM devices", [], |r| r.get(0))
        .unwrap();
    assert_eq!(devices, 1);
}

#[test]
fn a_broken_or_foreign_file_does_not_replace_the_data() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let link = ServerStore::open(&data).unwrap().new_link().unwrap();
    let text = dir.path().join("text.db");
    std::fs::write(&text, "not a database").unwrap();
    let foreign = dir.path().join("foreign.db");
    rusqlite::Connection::open(&foreign)
        .unwrap()
        .execute_batch("CREATE TABLE a(b); PRAGMA user_version = 1;")
        .unwrap();
    for file in [text, foreign, dir.path().join("missing.db")] {
        assert!(restore(&data, &file).is_err(), "{}", file.display());
    }
    let store = ServerStore::open(&data).unwrap();
    assert!(store.sign_in(&link, "x").unwrap().is_some());
}

#[test]
fn the_data_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    ServerStore::open(&data).unwrap().backup().unwrap();
    for path in [data.clone(), data.join("backups")] {
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "{}", path.display());
    }
}

#[cfg(feature = "page")]
#[test]
fn the_menu_entry_starts_this_program() {
    let dir = tempfile::tempdir().unwrap();
    let (share, config) = (dir.path().join("share"), dir.path().join("config"));
    let host = |program: &str| Host::new(share.clone(), config.clone(), program.into());
    let entry = host("/opt/my apps/cortex-server").add_menu_entry().unwrap();
    let text = std::fs::read_to_string(entry).unwrap();
    assert!(text.contains("\nExec=\"/opt/my apps/cortex-server\" open\n"));
    assert!(
        share
            .join("icons/hicolor/128x128/apps/cortex-server.png")
            .is_file()
    );
    for odd in ["/opt/a\"b", "/opt/a%b", "/opt/a\nb", "/opt/$HOME"] {
        assert!(host(odd).add_menu_entry().is_err(), "{odd:?}");
    }
}

/// A computer connects over the encrypted port, with this code.
async fn connect(folder: &std::path::Path, code: &str) -> cortex_core::Result<Servers> {
    let (folder, code) = (folder.to_path_buf(), code.to_string());
    let work = move || {
        let servers = Servers::in_folder(&folder);
        servers.connect(&code.parse()?, "home", "laptop")?;
        Ok(servers)
    };
    tokio::task::spawn_blocking(work).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_computer_connects_once_with_a_code_and_can_be_put_out() {
    let s = start().await;
    let closed = TcpStream::connect(("127.0.0.1", s.app.network.port)).await;
    assert!(closed.is_err(), "open before anybody asked for it");
    let code = s.code().await;
    let computer = tempfile::tempdir().unwrap();
    let servers = connect(computer.path(), &code.to_string()).await.unwrap();
    let file = computer.path().join("servers.json");
    let mode = std::fs::metadata(&file).unwrap().permissions();
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777,
        0o600
    );

    // The code is used up.
    let other = tempfile::tempdir().unwrap();
    let again = connect(other.path(), &code.to_string()).await;
    let why = again.err().unwrap().to_string();
    assert!(why.contains("code was used"), "{why}");
    assert!(!other.path().join("servers.json").exists());

    let client = servers.find(None).unwrap().client();
    let state = tokio::task::spawn_blocking(move || client.state())
        .await
        .unwrap();
    let this = state.unwrap()["thisDevice"].as_i64().unwrap();
    let laptop = |d: &cortex_server::store::Device| d.id == this && d.name == "laptop";
    assert!(s.app.store.devices().unwrap().iter().any(laptop));

    assert!(s.app.store.remove_device(this).unwrap());
    let client = servers.find(Some("home")).unwrap().client();
    let state = tokio::task::spawn_blocking(move || client.state())
        .await
        .unwrap();
    let why = state.unwrap_err().to_string();
    assert!(why.contains("does not know this computer"), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn another_server_at_the_same_address_gets_nothing() {
    let real = start().await;
    let stranger = start().await;
    let code = stranger.code().await;
    let wrong = Code {
        place: cortex_link::pair::Place {
            pin: real.code().await.place.pin,
            ..code.place
        },
        link: code.link,
    };
    let computer = tempfile::tempdir().unwrap();
    let refused = connect(computer.path(), &wrong.to_string()).await;
    let why = refused.err().unwrap().to_string();
    assert!(why.contains("nothing was sent"), "{why}");
    // The link still works, so it never reached the stranger.
    let link = json!({ "link": wrong.link, "name": "x" });
    assert_eq!(stranger.ask("POST /api/sign-in", "", link).await.0, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_key_of_the_server_stays_and_the_port_closes_when_turned_off() {
    let s = start().await;
    let code = s.code().await;
    let again = Network::new(&s.dir.path().join("data"), s.app.store.clone(), 1).unwrap();
    let pin = again.new_code(None).unwrap().place.pin;
    assert_eq!(pin, code.place.pin);
    let secret = s.sign_in().await;
    let off = s.ask("POST /api/network", &secret, json!({ "on": false }));
    assert_eq!(off.await.0, 200);
    let port = s.app.network.port;
    let mut open = true;
    for _ in 0..200 {
        open = TcpStream::connect(("127.0.0.1", port)).await.is_ok();
        if !open {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(!open);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_page_of_the_server_is_shown_on_the_computer() {
    let s = start().await;
    let code = s.code().await;
    let computer = tempfile::tempdir().unwrap();
    let servers = connect(computer.path(), &code.to_string()).await.unwrap();
    let server = servers.find(None).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || server.serve_page(&listener));
    let ask = async |request: String| {
        let mut browser = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        browser.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        browser.read_to_string(&mut answer).await.unwrap();
        answer
    };
    let page = ask(format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")).await;
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    // The package for the terminal says that it has no page.
    let expected = if cfg!(feature = "page") {
        "<!doctype html>"
    } else {
        "without its page"
    };
    assert!(page.contains(expected), "{page}");
    // Another site that points its name here, and a page without a sign-in.
    let foreign = ask("GET /api/state HTTP/1.1\r\nHost: evil.example\r\n\r\n".into()).await;
    assert!(foreign.starts_with("HTTP/1.1 403"), "{foreign}");
    let body = r#"{"on":false}"#;
    let post = ask(format!(
        "POST /api/network HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    ));
    assert!(post.await.starts_with("HTTP/1.1 401"));
    assert!(s.app.network.is_on());
}
