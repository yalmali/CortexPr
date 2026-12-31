//! The remote desktop, a separate program (`cortex-desk`) that nobody has to
//! install. This starts and stops it, gives each signed-in device a token of
//! its own, and passes connections of paired computers on to it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, bail};
pub use cortex_desk::Desk;
use cortex_desk::{Guest, Status, beside, read_status};
use cortex_link::desk::port_beside;
use cortex_privd::account::as_owner;
use http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::Semaphore;

use crate::web::{Answer, App, data, error};

pub const LINE: &str = "/api/desk/line";
/// How long a device that was removed can still see something.
const LOOK_AGAIN: Duration = Duration::from_secs(3);

/// The window of one browser needs a few.
static LINES: Semaphore = Semaphore::const_new(32);

pub struct Remote {
    pub desk: Desk,
    /// This program; `cortex-desk` is looked for beside it, each time anew.
    pub own: PathBuf,
    fetch: Arc<Mutex<Fetch>>,
}

/// Fetching takes longer than an answer may.
#[derive(Default, Clone)]
struct Fetch {
    is_running: bool,
    problem: Option<String>,
}

fn run(own: &Path, words: &[&str]) -> Result<Vec<u8>> {
    let program = beside(own).context("the package `cortex-desk` is not installed")?;
    let program = program.to_str().context("its folder has an unusual name")?;
    let done = as_owner(program).args(words).output()?;
    if !done.status.success() {
        let why = String::from_utf8_lossy(&done.stderr);
        bail!("{}", why.trim().trim_start_matches("cortex-desk: "));
    }
    Ok(done.stdout)
}

impl Remote {
    pub fn of_user() -> Self {
        Self::new(Desk::of_user(), std::env::current_exe().unwrap_or_default())
    }

    pub fn new(desk: Desk, own: PathBuf) -> Self {
        let fetch = Default::default();
        Self { desk, own, fetch }
    }

    fn fetched(&self) -> std::sync::MutexGuard<'_, Fetch> {
        self.fetch.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn get(&self) {
        let now = Fetch {
            is_running: true,
            problem: None,
        };
        if std::mem::replace(&mut *self.fetched(), now).is_running {
            return;
        }
        let (own, fetch) = (self.own.clone(), self.fetch.clone());
        std::thread::spawn(move || {
            let problem = run(&own, &["get", "--yes"]).err();
            *fetch.lock().unwrap_or_else(PoisonError::into_inner) = Fetch {
                is_running: false,
                problem: problem.map(|why| format!("{why:#}")),
            };
        });
    }

    fn state(&self) -> Result<Value> {
        let program = beside(&self.own);
        let status = match program {
            Some(_) => read_status(&run(&self.own, &["status", "--json"])?)?,
            None => Status::default(),
        };
        let fetch = self.fetched().clone();
        let mut guests = Vec::new();
        if status.on {
            let shown = |g: &Guest| json!({ "name": g.name, "control": g.control });
            guests.extend(self.desk.guests().values().map(shown));
        }
        Ok(json!({
            "program": program.is_some(), "ready": status.ready, "on": status.on,
            "guests": guests, "fetching": fetch.is_running, "problem": fetch.problem,
        }))
    }

    fn change(&self, input: &Value, port: u16) -> Result<Value> {
        let port = format!("--port={}", port_beside(port));
        let mut words = match input["do"].as_str() {
            Some("get") => {
                self.get();
                return self.state();
            }
            Some("on") => vec!["on", &port],
            Some("off") => vec!["off"],
            _ => bail!("not understood"),
        };
        if words[0] == "on" {
            for (name, word) in [("clipboard", "--clipboard"), ("sound", "--sound")] {
                if input[name] == true {
                    words.push(word);
                }
            }
        }
        run(&self.own, &words)?;
        self.state()
    }
}

pub(crate) fn api(
    app: &App,
    method: &Method,
    path: &str,
    this: i64,
    input: &Value,
) -> Option<Result<Answer>> {
    let done = match (method.as_str(), path) {
        ("GET", "/api/desk") => app.remote.state(),
        ("POST", "/api/desk") => app.remote.change(input, app.port),
        ("POST", "/api/desk/open") => enter(app, this, input),
        _ => return None,
    };
    Some(Ok(match done {
        Ok(value) => data(StatusCode::OK, &value),
        Err(why) => {
            let why = json!({ "error": "desk", "detail": format!("{why:#}") });
            data(StatusCode::CONFLICT, &why)
        }
    }))
}

/// The key of a device in the list of guests.
fn key(device: i64) -> String {
    format!("device-{device}")
}

fn enter(app: &App, this: i64, input: &Value) -> Result<Value> {
    let desk = &app.remote.desk;
    if !desk.is_on() {
        bail!("the remote desktop is off");
    }
    let name = app.store.devices()?.into_iter().find(|d| d.id == this);
    let name = name.map_or_else(|| "Terminal".to_string(), |d| d.name);
    let token = desk.let_in(&key(this), &name, input["control"] == true)?;
    desk.wait_for(&token)?;
    Ok(json!({ "token": token, "port": desk.port()? }))
}

/// Devices that were removed or signed out lose the desktop, too.
pub fn tend(app: &App) -> Result<()> {
    let desk = &app.remote.desk;
    if desk.guests().is_empty() {
        return Ok(());
    }
    let devices: Vec<String> = app.store.devices()?.iter().map(|d| key(d.id)).collect();
    desk.keep(|guest| {
        !guest.starts_with("device-") || guest == key(0) || devices.iter().any(|d| d == guest)
    })
}

/// The device behind a request, if it is one of the owner.
fn owner(app: &App, request: &Request<Vec<u8>>) -> Result<bool> {
    let secret = request.headers().get(header::AUTHORIZATION);
    let secret = secret.and_then(|h| h.to_str().ok()?.strip_prefix("Bearer "));
    let Some(device) = secret.map(|s| app.store.device(s)).transpose()?.flatten() else {
        return Ok(false);
    };
    Ok(app.store.caller(device)?.person.is_none())
}

/// Pass on whatever comes, both ways, as long as the device may.
pub(crate) async fn line(
    app: &App,
    request: &Request<Vec<u8>>,
    mut stream: impl AsyncRead + AsyncWrite + Unpin,
) {
    let desk = match owner(app, request) {
        Ok(true) => UnixStream::connect(app.remote.desk.socket()).await.ok(),
        _ => None,
    };
    let (Some(mut desk), Ok(_place)) = (desk, LINES.try_acquire()) else {
        let refused = error(StatusCode::FORBIDDEN, "desk");
        let _ = crate::http1::write(&mut stream, refused).await;
        return;
    };
    let head = b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: desk\r\n\r\n";
    if stream.write_all(head).await.is_err() || stream.flush().await.is_err() {
        return;
    }
    let mut stop = app.stop.subscribe();
    let removed = async {
        loop {
            tokio::time::sleep(LOOK_AGAIN).await;
            if !matches!(owner(app, request), Ok(true)) {
                return;
            }
        }
    };
    tokio::select! {
        _ = tokio::io::copy_bidirectional(&mut stream, &mut desk) => {}
        () = removed => {}
        _ = stop.wait_for(|stop| *stop) => {}
    }
}
