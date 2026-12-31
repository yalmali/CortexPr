//! New versions of this server. Only its owner installs them: the agent has no
//! tool for that, and nothing here asks by itself more than whether there is one.

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use cortex_link::client::Client;
use cortex_link::update::{Installed, Start, Updates};
use cortex_privd::SOCKET;
use cortex_privd::account::is_apart;
use cortex_privd::ask::ask;
use http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::acts::new_id;
use crate::store::{put_back, terminal_key};
use crate::web::{Answer, App, data, error};

const PACKAGE: &str = if cfg!(feature = "page") {
    "cortex-server-desktop"
} else {
    "cortex-server"
};

/// A new version has to answer for this long.
const PROOF: Duration = Duration::from_secs(20);
/// Longest time until it answers; it may have much data to change first.
const PATIENCE: Duration = Duration::from_secs(10 * 60);

/// `dir` is the folder of the server.
pub fn updates(dir: &Path) -> Result<Updates> {
    let updates = Updates::new(PACKAGE, dir)?;
    Ok(if is_apart() {
        updates.with_root(as_root)
    } else {
        updates
    })
}

/// Before anything reads the data: a new version that did not work gives its
/// place back to the one before, with the data of then. That one knows neither
/// what the new one did to the data, nor could it undo that.
pub fn before_start(dir: &Path, port: u16, updates: &Updates) -> Result<()> {
    match updates.start()? {
        Start::Usual => {}
        Start::OnTrial => {
            let (dir, updates) = (dir.to_path_buf(), self::updates(dir)?);
            std::thread::spawn(move || watch(&dir, port, &updates));
        }
        Start::Failed(backup) => {
            eprintln!("cortex-server: this version did not work; the one before comes back");
            if let Some(kept) = put_back(dir, &backup, false)? {
                eprintln!("cortex-server: its data is kept in {}", kept.display());
            }
            updates.fall_back()?;
            if is_apart() {
                // The helper starts the service again, which ends this program.
                std::thread::sleep(Duration::from_secs(60));
                bail!("the version before was not started");
            }
            use std::os::unix::process::CommandExt;
            let mut before = Command::new(updates.program());
            return Err(before.args(std::env::args_os().skip(1)).exec().into());
        }
    }
    Ok(())
}

/// Ends a server that does not answer; that counts as a start that failed.
fn watch(dir: &Path, port: u16, updates: &Updates) {
    let begun = Instant::now();
    let mut answers_since = None;
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let key = terminal_key(dir).unwrap_or_default();
        let answer = Client::here(port, key).ask("GET", "/api/chats", &Value::Null);
        if answer.is_err() {
            answers_since = None;
        } else if answers_since.get_or_insert_with(Instant::now).elapsed() >= PROOF {
            if let Err(e) = updates.proven() {
                eprintln!("cortex-server: {e}");
            }
            return;
        }
        if begun.elapsed() >= PATIENCE {
            eprintln!("cortex-server: the new version does not answer");
            std::process::exit(1);
        }
    }
}

fn as_root(script: &str) -> std::result::Result<(), String> {
    let run = || -> Result<(Value, String)> {
        let request = json!({ "do": "run", "id": new_id()?, "command": script, "seconds": 900 });
        let mut said = String::new();
        let end = ask(Path::new(SOCKET), &request, |out| said.push_str(out))?;
        Ok((end, said))
    };
    let (end, said) = run().map_err(|e| format!("{e:#}"))?;
    if end["end"].as_i64() == Some(0) {
        return Ok(());
    }
    let why = end["error"].as_str().unwrap_or(said.trim());
    Err(why.to_string())
}

/// Start again as the program that is in place now. Without a service the next
/// command in the terminal does it. Gives whether it starts by itself.
fn begin_again(app: &App) -> bool {
    if is_apart() {
        return true;
    }
    let mut again = Command::new("systemctl");
    again.args(["--user", "--no-block", "restart", crate::host::UNIT]);
    // It belongs to the service, so the restart can end it before it is done.
    let asked = |s: std::process::ExitStatus| s.success() || s.code().is_none();
    app.host.has_service() && again.status().is_ok_and(asked)
}

pub(crate) fn api(app: &App, method: &Method, path: &str, input: &Value) -> Option<Result<Answer>> {
    if path != "/api/update" {
        return None;
    }
    Some(answer(app, method, input))
}

fn answer(app: &App, method: &Method, input: &Value) -> Result<Answer> {
    let updates = updates(app.store.dir())?;
    let mut view = json!({});
    if method == Method::POST {
        let done = match input["do"].as_str() {
            Some("look") => updates.look().map(|_| ()),
            Some(word @ ("on" | "off")) => updates.set_off(word == "off"),
            Some(word @ ("install" | "back")) => {
                app.landing.backup()?;
                let backup = app.store.backup()?.name;
                let backup = app.store.dir().join("backups").join(backup);
                let done = if word == "install" {
                    updates.install(Some(&backup))
                } else {
                    updates.back().map(|_| Installed::Done)
                };
                done.map(|installed| match installed {
                    Installed::Done => view["restarts"] = json!(begin_again(app)),
                    Installed::Command(command) => view["command"] = json!(command),
                })
            }
            _ => return Ok(error(StatusCode::BAD_REQUEST, "not_understood")),
        };
        if let Err(why) = done {
            let why = json!({ "error": "upgrade", "detail": why.to_string() });
            return Ok(data(StatusCode::CONFLICT, &why));
        }
    }
    let known = updates.view();
    for (name, value) in known.as_object().into_iter().flatten() {
        view[name] = value.clone();
    }
    Ok(data(StatusCode::OK, &view))
}
