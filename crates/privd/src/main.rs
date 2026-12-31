//! `cortex-privd`: administrator rights for the Cortex server, if the owner
//! wants that. `sudo cortex-privd on` sets it up, `sudo cortex-privd off`
//! takes it back.

mod network;
mod setup;

use std::fs::{self, File};
use std::io::{BufRead, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use cortex_privd::account;
use cortex_privd::ask::MAX_LINE;
use cortex_privd::kept::{Kept, No};
use cortex_privd::run::{self, Order};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::network::Network;

/// Records, earlier contents and what waits for a confirmation.
const DATA: &str = "/var/lib/cortex-privd";
/// Time to confirm that the server can still be reached.
const RETURN_AFTER: u64 = 5 * 60;
const LONGEST_COMMAND: u64 = 6 * 60 * 60;
/// Who can read these can sign in as anybody.
const NEVER_SHOWN: [&str; 5] = [
    "/etc/shadow",
    "/etc/gshadow",
    "/etc/shadow-",
    DATA,
    account::DATA,
];

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let done = match words[..] {
        ["on"] => setup::on(),
        ["off"] => setup::off(),
        ["serve"] => serve(),
        ["return", id] => go_back(id),
        ["return"] => all_waiting().and_then(|ids| ids.iter().try_for_each(|id| go_back(id))),
        ["--version"] => {
            println!("cortex-privd {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => {
            println!(
                "Administrator rights for the agent of the Cortex server.\n\n\
                 sudo cortex-privd on    let the server of this user use them\n\
                 sudo cortex-privd off   take them back; the record of changes stays"
            );
            Ok(())
        }
    };
    if let Err(e) = done {
        eprintln!("cortex-privd: {e:#}");
        std::process::exit(1);
    }
}

fn say(value: &Value) {
    // The server may be gone; the work goes on and is recorded.
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{value}").and_then(|()| out.flush());
}

/// One request; standard input and output are the connection.
fn serve() -> Result<()> {
    let mut line = String::new();
    let input = std::io::stdin().lock();
    input.take(MAX_LINE).read_line(&mut line)?;
    let answer = serde_json::from_str(&line)
        .context("not understood")
        .and_then(|request| handle(&request));
    say(&answer.unwrap_or_else(|e| json!({ "error": format!("{e:#}") })));
    Ok(())
}

fn kept() -> Kept {
    Kept::new(&Path::new(DATA).join("kept"))
}

fn waiting(id: &str) -> PathBuf {
    Path::new(DATA).join("waiting").join(id)
}

fn all_waiting() -> Result<Vec<String>> {
    match fs::read_dir(Path::new(DATA).join("waiting")) {
        Ok(items) => Ok(items
            .flatten()
            .filter_map(|i| i.file_name().into_string().ok())
            .filter(|id| run::is_id(id))
            .collect()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

/// One change after the other: each compares before and after.
fn alone() -> Result<File> {
    let file = File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .open(Path::new(DATA).join("lock"))?;
    file.lock()?;
    Ok(file)
}

fn handle(request: &Value) -> Result<Value> {
    let text = |name: &str| request[name].as_str().unwrap_or_default();
    let id = text("id");
    let needs_id = matches!(
        text("do"),
        "run" | "look" | "write" | "undo" | "keep" | "stop"
    );
    if needs_id && !run::is_id(id) {
        bail!("no valid id");
    }
    let hidden: Vec<String> = request["hidden"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p.as_str().map(str::to_string))
        .chain(NEVER_SHOWN.map(str::to_string))
        .chain([cortex_privd::SOCKET.to_string()])
        .collect();
    let folder = Path::new(text("folder"));
    let order = Order {
        id,
        script: text("command"),
        seconds: request["seconds"]
            .as_u64()
            .unwrap_or(60)
            .min(LONGEST_COMMAND),
        folder: if folder.is_dir() {
            folder
        } else {
            Path::new("/")
        },
        hidden: &hidden,
    };
    match text("do") {
        "hello" => Ok(json!({
            "end": 0,
            "version": env!("CARGO_PKG_VERSION"),
            "waiting": all_waiting()?,
        })),
        "look" => Ok(json!({ "end": stream(run::look_everywhere(&order))? })),
        "run" => change(id, request, || stream(run::as_root(&order))),
        "write" => write(id, request),
        "undo" => undo(id),
        "keep" => {
            let _alone = alone()?;
            let was = fs::remove_file(waiting(id)).is_ok();
            end_timer(id);
            if was {
                record(json!({ "id": id, "do": "keep" }))?;
            }
            Ok(json!({ "end": 0, "kept": was }))
        }
        "stop" => {
            systemctl(&["stop", &run::unit(id)]);
            Ok(json!({ "end": 0 }))
        }
        "halt" => {
            systemctl(&["stop", &format!("{}*", run::UNITS)]);
            record(json!({ "do": "halt" }))?;
            Ok(json!({ "end": 0 }))
        }
        "autostart" => {
            let on = request["on"].as_bool().context("on or off")?;
            let word = if on { "enable" } else { "disable" };
            if !systemctl(&[word, account::SERVICE]) {
                bail!("systemd did not accept it");
            }
            Ok(json!({ "end": 0 }))
        }
        "log" => {
            let (lines, whole) = read_record()?;
            Ok(json!({ "end": 0, "lines": lines, "whole": whole }))
        }
        _ => bail!("not known"),
    }
}

/// Run and pass on what it prints. Gives the exit code.
fn stream(mut command: Command) -> Result<i32> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("systemd-run is missing")?;
    if let Some(mut out) = child.stdout.take() {
        let mut data = vec![0; 16 * 1024];
        let mut rest = Vec::new();
        loop {
            let n = out.read(&mut data)?;
            rest.extend_from_slice(&data[..n]);
            // A letter can be cut between two pieces.
            let end = match std::str::from_utf8(&rest) {
                Err(e) if n > 0 && e.error_len().is_none() => e.valid_up_to(),
                _ => rest.len(),
            };
            let piece: Vec<u8> = rest.drain(..end).collect();
            if !piece.is_empty() {
                say(&json!({ "out": String::from_utf8_lossy(&piece) }));
            }
            if n == 0 {
                break;
            }
        }
    }
    Ok(child.wait()?.code().unwrap_or(-1))
}

/// Do something as root whose effect is not known in advance. What it changes
/// in `/etc` can be undone; if it touches how the server is reached, it is
/// undone by itself unless the owner confirms in time.
fn change(id: &str, request: &Value, work: impl FnOnce() -> Result<i32>) -> Result<Value> {
    let _alone = alone()?;
    record(json!({ "id": id, "do": request["do"], "what": request["command"] }))?;
    let network = Network::now();
    let kept = kept();
    let before = kept.before(id, Path::new("/etc"))?;
    fs::write(network_of(id), serde_json::to_vec(&network)?)?;
    let snapshot = snapshot(id);
    let end = work();
    let changed = kept.after(before)?;
    let touched = changed.iter().any(|p| network::is_about(p)) || network != Network::now();
    if touched {
        arm(id)?;
    }
    let end = end?;
    record(json!({ "id": id, "end": end, "changed": changed, "returns": touched }))?;
    Ok(json!({
        "end": end,
        "changed": changed,
        "undo": !changed.is_empty() || touched,
        "returnsIn": touched.then_some(RETURN_AFTER),
        "snapshot": snapshot,
    }))
}

fn network_of(id: &str) -> PathBuf {
    Path::new(DATA).join("kept").join(id).join("network.json")
}

fn write(id: &str, request: &Value) -> Result<Value> {
    let text = |name: &str| request[name].as_str();
    let path = Path::new(text("path").context("no path")?);
    let system = ["/proc", "/sys", "/dev", "/run", DATA, account::PLACE];
    // The folder can be a link; what counts is where it leads.
    let real = path.ancestors().find_map(|p| p.canonicalize().ok());
    let real = real.context("no such place")?;
    if !path.is_absolute()
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
        || system.iter().any(|s| real.starts_with(s))
    {
        bail!("this place cannot be written to");
    }
    let content = text("content").context("no content")?;
    let _alone = alone()?;
    record(json!({ "id": id, "do": "write", "what": path }))?;
    let network = Network::now();
    let path = kept().write_file(id, path, content)?;
    fs::write(network_of(id), serde_json::to_vec(&network)?)?;
    // Where the system labels files, a new one needs its label.
    let _ = Command::new("restorecon").arg(&path).status();
    let touched = network::is_about(&path);
    if touched {
        arm(id)?;
    }
    record(json!({ "id": id, "end": 0, "changed": [path], "returns": touched }))?;
    Ok(json!({
        "end": 0,
        "changed": [path],
        "undo": true,
        "returnsIn": touched.then_some(RETURN_AFTER),
    }))
}

fn undo(id: &str) -> Result<Value> {
    let _alone = alone()?;
    let network = fs::read(network_of(id)).ok();
    let done = kept().undo(id, false)?;
    let answer = match done {
        Ok(paths) => {
            restore_network(network, &paths);
            let _ = fs::remove_file(waiting(id));
            end_timer(id);
            json!({ "end": 0, "changed": paths })
        }
        Err(No::Unknown) => json!({ "end": 1, "why": "unknown" }),
        Err(No::Already) => json!({ "end": 1, "why": "already" }),
        Err(No::Changed(paths)) => json!({ "end": 1, "why": "changed", "changed": paths }),
        Err(No::NotKept(paths)) => json!({ "end": 1, "why": "not_kept", "changed": paths }),
    };
    record(json!({ "id": id, "do": "undo", "answer": answer }))?;
    Ok(answer)
}

/// Undo by itself after a while. The mark also counts after a power cut: the
/// timer is gone then, and `return` runs when the system starts.
fn arm(id: &str) -> Result<()> {
    fs::create_dir_all(Path::new(DATA).join("waiting"))?;
    File::create(waiting(id))?.sync_all()?;
    let program = std::env::current_exe()?;
    let done = Command::new("systemd-run")
        .args(["--quiet", "--collect"])
        .arg(format!("--unit=cortex-return-{id}"))
        .arg(format!("--on-active={RETURN_AFTER}"))
        .arg("--timer-property=AccuracySec=1s")
        .arg(program)
        .args(["return", id])
        .stdout(Stdio::null())
        .status()?;
    if !done.success() {
        bail!("the return could not be prepared");
    }
    Ok(())
}

fn end_timer(id: &str) {
    systemctl(&["stop", &format!("cortex-return-{id}.timer")]);
}

fn go_back(id: &str) -> Result<()> {
    let _alone = alone()?;
    if !waiting(id).exists() {
        return Ok(());
    }
    let network = fs::read(network_of(id)).ok();
    let done = kept().undo(id, true)?;
    let paths = done.unwrap_or_default();
    restore_network(network, &paths);
    fs::remove_file(waiting(id))?;
    record(json!({ "id": id, "do": "return", "changed": paths }))
}

fn restore_network(kept: Option<Vec<u8>>, paths: &[PathBuf]) {
    let kept = kept.and_then(|n| serde_json::from_slice::<Network>(&n).ok());
    if let Some(kept) = kept {
        kept.restore(paths);
    }
}

fn systemctl(args: &[&str]) -> bool {
    let mut command = Command::new("systemctl");
    command
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command.status().is_ok_and(|s| s.success())
}

/// A snapshot of the whole system, where snapper is set up for it.
fn snapshot(id: &str) -> Option<String> {
    if !Path::new("/etc/snapper/configs/root").exists() {
        return None;
    }
    let mut command = Command::new("snapper");
    command.args(["-c", "root", "create", "--print-number", "-c", "number"]);
    command.args(["-d", &format!("Cortex {id}")]);
    let out = command.output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn hash(before: &str, line: &str) -> String {
    let all = Sha256::digest(format!("{before}{line}"));
    all.iter().map(|b| format!("{b:02x}")).collect()
}

/// Add a line to the record. Each line carries a hash of all before it, so a
/// line that somebody takes out or rewrites is noticed.
fn record(mut what: Value) -> Result<()> {
    let path = Path::new(DATA).join("record.jsonl");
    let mut file = File::options()
        .create(true)
        .read(true)
        .append(true)
        .open(&path)?;
    file.lock()?;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    let mut all = String::new();
    file.read_to_string(&mut all)?;
    let last = all.lines().last().and_then(|l| l.split_once(' '));
    let last = last.map(|(hash, _)| hash).unwrap_or_default();
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?;
    what["at"] = json!(now.as_millis() as u64);
    let line = what.to_string();
    writeln!(file, "{} {line}", hash(last, &line))?;
    file.sync_all()?;
    Ok(())
}

/// The newest lines, and whether the whole record is as it was written.
fn read_record() -> Result<(Vec<Value>, bool)> {
    let all = match fs::read_to_string(Path::new(DATA).join("record.jsonl")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        read => read?,
    };
    let (mut lines, mut last, mut whole) = (Vec::new(), String::new(), true);
    for line in all.lines() {
        let (own, text) = line.split_once(' ').unwrap_or_default();
        whole &= own == hash(&last, text);
        last = own.to_string();
        lines.extend(serde_json::from_str::<Value>(text).ok());
    }
    let first = lines.len().saturating_sub(500);
    Ok((lines.split_off(first), whole))
}
