//! The program as its user runs it, in a temporary home and with stand-ins for
//! `systemctl` and `loginctl`: nothing here reaches the real ones.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use cortex_server::store::ServerStore;

struct Home {
    dir: tempfile::TempDir,
    port: u16,
}

/// Below the range from which Linux gives out ports, so that no other program
/// gets it between the choice and the start.
fn own_port() -> u16 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    loop {
        let count = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // Two for each server: the second is for other computers.
        let port = 10_000 + (std::process::id() * 32 + count * 2) % 20_000;
        let port = u16::try_from(port).unwrap();
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        // `start` fails, so that no test needs the usual port.
        let stand_in = "#!/bin/sh\necho \"${0##*/} $*\" >> \"$HOME/calls\"\ncase \"$*\" in\n\
             *is-enabled*) test -f \"$HOME/enabled\";;\n*enable-linger*) ;;\n\
             *' enable '*) touch \"$HOME/enabled\";;\n*' disable '*) rm -f \"$HOME/enabled\";;\n\
             *' start '*) exit 1;;\nesac\n";
        for name in ["systemctl", "loginctl"] {
            let path = bin.join(name);
            std::fs::write(&path, stand_in).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let port = own_port();
        Self { dir, port }
    }

    fn command(&self, args: &[&str]) -> Command {
        self.command_of(env!("CARGO_BIN_EXE_cortex-server").as_ref(), args)
    }

    fn command_of(&self, program: &Path, args: &[&str]) -> Command {
        let home = self.dir.path();
        let path = std::env::var("PATH").unwrap();
        let mut command = Command::new(program);
        command
            .args(args)
            .env("HOME", home)
            .env("PATH", format!("{}:{path}", home.join("bin").display()));
        for name in [
            "XDG_DATA_HOME",
            "XDG_CONFIG_HOME",
            "CORTEX_HOME",
            "CORTEX_SERVER_DATA",
            "CORTEX_SERVER_PORT",
            "DISPLAY",
            "WAYLAND_DISPLAY",
        ] {
            command.env_remove(name);
        }
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// With a port of its own, so that it does not become a service.
    fn own(&self, args: &[&str]) -> (bool, String, String) {
        let port = self.port.to_string();
        let out = self
            .command(args)
            .env("CORTEX_SERVER_PORT", port)
            .output()
            .unwrap();
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        (out.status.success(), text(&out.stdout), text(&out.stderr))
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("calls")).unwrap_or_default()
    }

    fn page_entry(&self) -> PathBuf {
        let config = self.dir.path().join(".config");
        config.join("autostart/cortex-server.desktop")
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        self.own(&["stop"]);
    }
}

#[test]
fn the_first_start_sets_the_service_but_never_the_page() {
    let home = Home::new();
    home.run(&["start"]);
    let calls = home.calls();
    assert!(
        calls.contains("systemctl --user enable cortex-server.service"),
        "{calls}"
    );
    assert!(calls.contains("loginctl enable-linger"));
    assert!(!home.page_entry().exists());
    let unit = home
        .dir
        .path()
        .join(".config/systemd/user/cortex-server.service");
    let unit = std::fs::read_to_string(unit).unwrap();
    assert!(unit.contains(" serve\n") && !unit.contains(" open"));
}

#[test]
fn a_server_told_not_to_start_by_itself_stays_so() {
    let home = Home::new();
    // Also when it is said before the first start.
    assert!(home.run(&["autostart", "off"]).status.success());
    home.run(&["start"]);
    let calls = home.calls();
    assert!(calls.contains(" start cortex-server.service"), "{calls}");
    assert!(!calls.contains(" enable cortex-server.service"), "{calls}");
    let said = home.run(&["autostart"]).stdout;
    assert_eq!(said, b"starts with the computer: off\n");
}

#[cfg(feature = "page")]
#[test]
fn the_page_opens_at_login_only_when_asked_and_only_with_the_server() {
    let home = Home::new();
    assert!(!home.run(&["autostart-page", "on"]).status.success());
    assert!(!home.page_entry().exists());
    assert!(home.run(&["autostart", "on"]).status.success());
    assert!(home.run(&["autostart-page", "on"]).status.success());
    let entry = std::fs::read_to_string(home.page_entry()).unwrap();
    assert!(entry.contains(" open\n"), "{entry}");
    assert!(home.run(&["autostart", "off"]).status.success());
    assert!(!home.page_entry().exists());
}

#[cfg(not(feature = "page"))]
#[test]
fn without_the_page_there_is_nothing_to_open() {
    let home = Home::new();
    for command in ["open", "link", "install", "autostart-page"] {
        assert!(!home.run(&[command]).status.success(), "{command}");
    }
    let (ok, out, err) = home.own(&["start"]);
    assert!(ok, "{err}");
    assert!(
        out.contains("running at port") && !out.contains("page"),
        "{out}"
    );
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", home.port)).unwrap();
    let ask = format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n", home.port);
    stream.write_all(ask.as_bytes()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    assert!(answer.contains("cortex-server --help") && !answer.contains("<html"));
}

/// Answers each request with `text`.
fn model_program(text: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut data = Vec::new();
            let mut chunk = [0u8; 65536];
            while !String::from_utf8_lossy(&data).contains("\r\n\r\n{") && !data.starts_with(b"GET")
            {
                let n = stream.read(&mut chunk).unwrap();
                data.extend_from_slice(&chunk[..n]);
            }
            let body = if data.starts_with(b"GET") {
                r#"{"data":[{"id":"small"}]}"#.to_string()
            } else {
                let piece = serde_json::json!({ "choices": [{ "delta": { "content": text } }] });
                let end = r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#;
                format!("data: {piece}\n\ndata: {end}\n\ndata: [DONE]\n\n")
            };
            let _ = write!(stream, "HTTP/1.1 200 OK\r\n\r\n{body}");
        }
    });
    address
}

#[test]
fn everything_for_a_chat_works_in_the_terminal() {
    let home = Home::new();
    let address = model_program("Merhaba\u{1b}[2J ğ");
    let (ok, _, err) = home.own(&["chat", "hi"]);
    assert!(!ok && err.contains("no model is connected"), "{err}");
    let (ok, out, err) = home.own(&["model", "list", "--address", &address]);
    assert!(ok && out == "small\n", "{out}{err}");
    let (ok, _, err) = home.own(&["model", "use", "small", "--address", &address]);
    assert!(ok, "{err}");
    let (ok, out, err) = home.own(&["chat", "how", "are", "you"]);
    assert!(ok, "{err}");
    assert_eq!(out, "Merhaba[2J ğ\n");
    let (ok, out, _) = home.own(&["chat", "--chat", "1", "again"]);
    assert!(ok && out.contains("Merhaba"));
    assert_eq!(home.own(&["chats"]).1, "1\thow are you\n");
    let (ok, _, err) = home.own(&["chat", "--project", "nowhere", "x"]);
    assert!(!ok && err.contains("choose one project"), "{err}");
    assert!(home.own(&["chats", "--delete", "1"]).0);
    assert_eq!(home.own(&["chats"]).1, "");
    // Only the owner can read the key of the terminal.
    let key = home
        .dir
        .path()
        .join(".local/share/cortex-server/terminal-key");
    let mode = std::fs::metadata(&key).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    // Another port than the usual one never becomes a service.
    assert!(!home.calls().contains("enable"));
}

#[test]
fn a_replaced_program_takes_over() {
    let home = Home::new();
    let program = home.dir.path().join("cortex-server");
    let lock = home.dir.path().join(".local/share/cortex-server/lock");
    let install = || {
        let new = program.with_extension("new");
        // Copied by another process: a child that a test beside this one starts
        // could inherit the open file, and Linux does not run such a program.
        let copied = Command::new("cp")
            .arg(env!("CARGO_BIN_EXE_cortex-server"))
            .arg(&new)
            .status();
        assert!(copied.unwrap().success());
        std::fs::rename(new, &program).unwrap();
    };
    let start = || {
        let port = home.port.to_string();
        let mut command = home.command_of(&program, &["start"]);
        let out = command.env("CORTEX_SERVER_PORT", port).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        std::fs::read_to_string(&lock).unwrap()
    };
    install();
    let first = start();
    assert_eq!(start(), first);
    install();
    assert_ne!(start(), first);
}

#[test]
fn another_program_at_the_port_is_not_taken_for_the_server() {
    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = other.local_addr().unwrap().port();
    let mut home = Home::new();
    home.port = port;
    std::thread::spawn(move || other.incoming().for_each(drop));
    let port = home.port.to_string();
    let mut start = home.command(&["start"]);
    let out = start.env("CORTEX_SERVER_PORT", port).output().unwrap();
    let text = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
    assert!(!out.status.success(), "{text}");
    assert!(text.contains("in use by another program"), "{text}");
}

#[test]
fn a_key_goes_in_and_never_comes_out() {
    let home = Home::new();
    let address = model_program("ok");
    let give = |args: &[&str], key: &str| {
        let mut child = home
            .command(args)
            .env("CORTEX_SERVER_PORT", home.port.to_string())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "{key}").unwrap();
        let out = child.wait_with_output().unwrap();
        let text = [out.stdout, out.stderr].concat();
        (out.status.success(), String::from_utf8(text).unwrap())
    };
    let kept = home.dir.path().join(".local/share/cortex/model-keys.json");
    let (ok, out) = give(&["model", "key", &address], "not-a-real-key");
    assert!(ok && !out.contains("not-a-real-key"), "{out}");
    let file = std::fs::read_to_string(&kept).unwrap();
    assert!(file.contains("not-a-real-key"));
    let mode = std::fs::metadata(&kept).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let (ok, out) = give(&["model", "key", &address], "two words");
    assert!(!ok, "{out}");
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), file);
    assert!(home.own(&["model", "key", &address, "--remove"]).0);
    let file = std::fs::read_to_string(&kept).unwrap_or_default();
    assert!(!file.contains("not-a-real-key"));
}

/// Whether it opens the window beside it, and the browser where that ends at
/// once because it finds no graphics card.
#[cfg(feature = "page")]
#[test]
fn the_window_opens_or_else_the_browser() {
    let home = Home::new();
    let folder = home.dir.path().join("cortex");
    std::fs::create_dir(&folder).unwrap();
    let program = folder.join("cortex-server");
    std::fs::copy(env!("CARGO_BIN_EXE_cortex-server"), &program).unwrap();
    let script = |path: PathBuf, text: &str| {
        std::fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    let said = "echo \"${0##*/} $1 $CORTEX_SERVER_PORT\" >> \"$HOME/opened\"";
    script(home.dir.path().join("bin/xdg-open"), said);
    let opened = |args: &[&str]| {
        let done = home
            .command_of(&program, args)
            .env("CORTEX_SERVER_PORT", home.port.to_string())
            .env("DISPLAY", ":0")
            .output()
            .unwrap();
        assert!(done.status.success(), "{done:?}");
        let file = home.dir.path().join("opened");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(file).unwrap();
        text
    };

    script(folder.join("cortex-app"), said);
    let window = format!("cortex-app --server {}\n", home.port);
    assert_eq!(opened(&["open"]), window);
    assert!(opened(&["open", "--browser"]).starts_with("xdg-open http://"));

    script(folder.join("cortex-app"), &format!("{said}\nexit 1"));
    let both = opened(&["open"]);
    let browser = both.strip_prefix(&window).unwrap();
    assert!(browser.starts_with("xdg-open http://"), "{both}");

    let mut stopped = home.command_of(&program, &["stop"]);
    stopped.env("CORTEX_SERVER_PORT", home.port.to_string());
    assert!(stopped.output().unwrap().status.success());
}

/// A new version that ends at every start, as after a fault in it. The one
/// before is a stand-in that says how it was started.
#[test]
fn a_new_version_that_does_not_start_gives_its_place_back() {
    let home = Home::new();
    let data = home.dir.path().join("data");
    let (programs, before) = (home.dir.path().join("programs"), "programs/.cortex-before");
    let before = home.dir.path().join(before);
    std::fs::create_dir_all(&before).unwrap();
    let program = programs.join("cortex-server");
    std::fs::copy(env!("CARGO_BIN_EXE_cortex-server"), &program).unwrap();
    let earlier = "#!/bin/sh\necho \"$*\" > \"$HOME/earlier\"\n";
    std::fs::write(before.join("cortex-server"), earlier).unwrap();
    std::fs::set_permissions(
        before.join("cortex-server"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    std::fs::write(before.join("version"), "0.0.9").unwrap();

    let store = ServerStore::open(&data).unwrap();
    let link = store.new_link().unwrap();
    let device = store.sign_in(&link, "laptop").unwrap().unwrap();
    store.set_reading("before", 1).unwrap();
    let backup = data.join("backups").join(store.backup().unwrap().name);
    store.set_reading("after", 2).unwrap();
    drop(store);
    let trial = serde_json::json!({ "trial": {
        "version": env!("CARGO_PKG_VERSION"), "backup": backup, "starts": 0 } });
    std::fs::write(data.join("update.json"), trial.to_string()).unwrap();

    // Another program holds its port, so it ends.
    let _held = TcpListener::bind(("127.0.0.1", home.port)).unwrap();
    let port = home.port.to_string();
    let args = [
        "--data-dir",
        data.to_str().unwrap(),
        "--port",
        &port,
        "serve",
    ];
    for _ in 0..2 {
        let out = home.command_of(&program, &args).output().unwrap();
        assert!(!out.status.success());
        assert!(!home.dir.path().join("earlier").exists(), "too early");
    }
    let out = home.command_of(&program, &args).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    let earlier = std::fs::read_to_string(home.dir.path().join("earlier")).unwrap();
    assert_eq!(earlier.trim(), args.join(" "));
    assert!(!before.exists());
    let store = ServerStore::open(&data).unwrap();
    assert_eq!(store.reading().unwrap().0, "before", "the data of then");
    assert!(store.device(&device).unwrap().is_some(), "still signed in");
    let state = std::fs::read_to_string(data.join("update.json")).unwrap();
    let state: serde_json::Value = serde_json::from_str(&state).unwrap();
    assert_eq!(state["trial"], serde_json::Value::Null);
    assert_eq!(
        state["left"],
        env!("CARGO_PKG_VERSION"),
        "not offered again"
    );
    let kept = std::fs::read_dir(&data).unwrap().flatten();
    let kept = kept.filter(|e| e.file_name().to_string_lossy().contains("before-restore"));
    assert_eq!(kept.count(), 1, "nothing is lost");
}

#[test]
fn a_new_version_that_ends_in_order_has_proven_itself() {
    let home = Home::new();
    let programs = home.dir.path().join("programs");
    std::fs::create_dir_all(programs.join(".cortex-before")).unwrap();
    std::fs::write(programs.join(".cortex-before/version"), "0.0.9").unwrap();
    let program = programs.join("cortex-server");
    std::fs::copy(env!("CARGO_BIN_EXE_cortex-server"), &program).unwrap();
    let data = home.dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let trial = serde_json::json!({ "trial": {
        "version": env!("CARGO_PKG_VERSION"), "backup": "/none", "starts": 1 } });
    std::fs::write(data.join("update.json"), trial.to_string()).unwrap();
    let port = home.port.to_string();
    let run = |what: &str| {
        let args = ["--data-dir", data.to_str().unwrap(), "--port", &port, what];
        home.command_of(&program, &args).output().unwrap()
    };
    let started = run("start");
    assert!(
        started.status.success(),
        "{}",
        String::from_utf8_lossy(&started.stderr)
    );
    assert!(run("stop").status.success());
    let state = std::fs::read_to_string(data.join("update.json")).unwrap();
    assert!(state.contains("\"trial\":null"), "{state}");
}

/// The scripts of the page share one space for names: a second function with
/// the same name takes the place of the first without a word.
#[test]
fn the_scripts_of_the_page_declare_each_name_once() {
    let web = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("web");
    let mut seen = std::collections::HashMap::new();
    for entry in std::fs::read_dir(web).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "js") {
            continue;
        }
        let file = path.file_name().unwrap().to_string_lossy().into_owned();
        for line in std::fs::read_to_string(&path).unwrap().lines() {
            let line = line.strip_prefix("async ").unwrap_or(line);
            let kinds = ["function ", "const ", "let ", "class "];
            let Some(rest) = kinds.iter().find_map(|k| line.strip_prefix(k)) else {
                continue;
            };
            let end = rest.find(|c: char| !c.is_alphanumeric() && c != '_' && c != '$');
            let name = rest[..end.unwrap_or(rest.len())].to_string();
            let before = seen.insert(name.clone(), file.clone());
            assert!(
                name.is_empty() || before.is_none(),
                "{name}: {before:?} and {file}"
            );
        }
    }
    assert!(seen.len() > 100);
}
