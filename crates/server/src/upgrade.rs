//! New versions of this server. Only its owner installs them: the agent has no
//! tool for that, and nothing here asks by itself more than whether there is one.

use std::path::Path;
use std::process::Command;

use anyhow::Result;
use cortex_link::update::{Installed, Updates};
use cortex_privd::SOCKET;
use cortex_privd::account::is_apart;
use cortex_privd::ask::ask;
use http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::acts::new_id;
use crate::web::{Answer, App, data, error};

const PACKAGE: &str = if cfg!(feature = "page") {
    "cortex-server-desktop"
} else {
    "cortex-server"
};

/// `dir` is the folder of the server.
pub fn updates(dir: &Path) -> Result<Updates> {
    let updates = Updates::new(PACKAGE, dir)?;
    Ok(if is_apart() {
        updates.with_root(as_root)
    } else {
        updates
    })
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
                app.store.backup()?;
                let done = if word == "install" {
                    updates.install()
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
