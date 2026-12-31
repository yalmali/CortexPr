//! Remote desktop for a Cortex server. Off until its owner turns it on.

mod selkies;

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser, Subcommand};
use cortex_desk::{Desk, Status, UNIT};
use cortex_link::desk::address;
use cortex_link::shared_words::{person_is_there, person_says_yes};

/// Beside the page of a server with its usual port.
const PORT: u16 = 48_615;

/// A desktop on this computer that you see and use in a browser.
///
/// It is a desktop of its own: what somebody has on the screen of this computer
/// stays unseen. It runs with your rights and shows your files.
#[derive(Parser)]
#[command(name = "cortex-desk", version)]
struct Cli {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Fetch Selkies, the program that shows the desktop (once, 48 MB)
    Get {
        /// Take this file, which you fetched yourself
        #[arg(long)]
        from: Option<PathBuf>,
        /// Without a question
        #[arg(long)]
        yes: bool,
    },
    /// Start the desktop
    On(Choices),
    /// End it, with every program that is open in it
    Off,
    /// Whether it is here and on, and who may see it
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Show it in the browser of this computer
    Open {
        /// Only look, without mouse and keyboard
        #[arg(long)]
        look: bool,
    },
    /// Take the fetched program away
    Remove,
    #[command(hide = true)]
    Serve(Choices),
}

#[derive(Args, Clone)]
struct Choices {
    /// Text that you copy goes from one computer to the other
    #[arg(long)]
    clipboard: bool,
    /// With sound
    #[arg(long)]
    sound: bool,
    #[arg(long, default_value_t = PORT)]
    port: u16,
}

fn main() {
    if let Err(e) = run(Cli::parse().action) {
        eprintln!("cortex-desk: {e:#}");
        std::process::exit(1);
    }
}

fn run(action: Action) -> Result<()> {
    let folder = selkies::folder()?;
    let desk = Desk::of_user();
    match action {
        Action::Get { from, yes } => {
            if selkies::programs(&folder).is_some() {
                println!("Selkies {} is here already", selkies::VERSION);
                return Ok(());
            }
            println!(
                "Selkies {} (MPL-2.0; its video encoders x264 and x265 are GPL), {} MB from\n  {}",
                selkies::VERSION,
                selkies::SIZE / 1_000_000,
                selkies::address()
            );
            if !yes && !person_says_yes("Fetch it?")? {
                return Ok(());
            }
            selkies::get(&folder, from.as_deref())?;
            println!("it is here; `cortex-desk on` starts the desktop");
        }
        Action::On(choices) => {
            ensure!(
                selkies::programs(&folder).is_some(),
                "Selkies is not here yet: `cortex-desk get` fetches it"
            );
            if !desk.is_on() {
                start(&desk, &choices)?;
            }
            println!("the desktop is on; `cortex-desk open` shows it");
        }
        Action::Off => {
            stop()?;
            println!("the desktop is off");
        }
        Action::Status { json } => {
            let status = Status {
                ready: selkies::programs(&folder).map(|_| selkies::VERSION.to_string()),
                on: desk.is_on(),
            };
            if json {
                println!("{}", serde_json::to_string(&status)?);
                return Ok(());
            }
            match (&status.ready, status.on) {
                (None, _) => println!("Selkies is not here; `cortex-desk get` fetches it"),
                (Some(version), on) => {
                    println!("Selkies {version}, {}", if on { "on" } else { "off" });
                }
            }
            for guest in desk.guests().values().filter(|_| status.on) {
                let may = if guest.control { "uses" } else { "sees" };
                println!("  {} {may} it", cortex_link::client::plain(&guest.name));
            }
        }
        Action::Open { look } => {
            ensure!(
                desk.is_on(),
                "the desktop is off; `cortex-desk on` starts it"
            );
            person_is_there()?;
            let token = desk.let_in("terminal", "this computer", !look)?;
            desk.wait_for(&token)?;
            let page = address(desk.port()?, &token);
            if !Command::new("xdg-open")
                .arg(&page)
                .status()
                .is_ok_and(|s| s.success())
            {
                println!("open this in a browser of this computer: {page}");
            }
        }
        Action::Remove => {
            stop()?;
            if folder.exists() {
                std::fs::remove_dir_all(&folder)?;
            }
            println!("Selkies is gone; your files stay");
        }
        Action::Serve(choices) => serve(&desk, &choices)?,
    }
    Ok(())
}

fn systemctl(what: &str) -> Result<bool> {
    let mut command = Command::new("systemctl");
    command.args(["--user", "--quiet", what, UNIT]);
    let status = command.status().context("this system has no systemd")?;
    Ok(status.success())
}

fn stop() -> Result<()> {
    if systemctl("is-active")? {
        ensure!(systemctl("stop")?, "the desktop could not be ended");
    }
    Ok(())
}

/// As a unit of its own, so that it ends with everything it started.
fn start(desk: &Desk, choices: &Choices) -> Result<()> {
    let mut command = Command::new("systemd-run");
    command.args(["--user", "--quiet", "--collect"]);
    command.arg(format!("--unit={UNIT}"));
    command.args(["-p", "TimeoutStopSec=10", "-p", "OOMPolicy=continue"]);
    command.arg("--description=Cortex remote desktop");
    command.arg("--").arg(std::env::current_exe()?);
    command.arg("serve").arg(format!("--port={}", choices.port));
    for (on, word) in [
        (choices.clipboard, "--clipboard"),
        (choices.sound, "--sound"),
    ] {
        if on {
            command.arg(word);
        }
    }
    let status = command.status().context("this system has no systemd-run")?;
    ensure!(status.success(), "the desktop could not be started");
    let since = Instant::now();
    while since.elapsed() < Duration::from_secs(20) {
        if desk.is_on() {
            return Ok(());
        }
        if !systemctl("is-active")? {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let _ = stop();
    bail!("the desktop did not start; `journalctl --user -u {UNIT}` says why")
}

/// Becomes Selkies. Everything that it could do beyond showing the desktop to
/// who has a token is closed.
fn serve(desk: &Desk, choices: &Choices) -> Result<()> {
    let bin = selkies::programs(&selkies::folder()?).context("Selkies is not here")?;
    desk.prepare(choices.port)?;
    // Its own buses and displays, apart from those of a desktop that runs here.
    let runtime = desk.dir().join("session");
    let _ = std::fs::remove_dir_all(&runtime);
    std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
        .create(&runtime)?;
    // Only for the table of tokens, which comes from a file here; so nobody
    // needs to know it.
    let mut random = [0u8; 32];
    getrandom::fill(&mut random).map_err(|e| anyhow::anyhow!("no random numbers: {e}"))?;
    let master: String = random.iter().map(|b| format!("{b:02x}")).collect();

    let mut command = Command::new(bin.join("selkies"));
    command.env_clear();
    for name in ["HOME", "USER", "LOGNAME", "SHELL", "LANG", "TZ"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let path = std::env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin".into());
    command
        .env("PATH", format!("{}:{path}", bin.display()))
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("SELKIES_MASTER_TOKEN", master)
        // Themes and defaults of this desktop stay out of the user's own.
        .env("SELKIES_QUARANTINE_XDG", "targeted")
        .current_dir(std::env::var_os("HOME").unwrap_or_else(|| "/".into()));
    command
        .arg("--addr=127.0.0.1")
        .arg(format!("--port={}", choices.port))
        .arg(format!("--unix-socket={}", desk.socket().display()))
        .arg(format!("--tokens-file={}", desk.table().display()))
        // WebRTC would ask servers in the internet for a way.
        .args(["--mode=websockets", "--enable-dual-mode=false"])
        .args(["--wayland=true", "--desktop=true"])
        .arg("--enable-basic-auth=false")
        .arg(format!("--enable-clipboard={}", choices.clipboard))
        .arg(format!("--audio-enabled={}", choices.sound))
        .args(["--microphone-enabled=false", "--webcam-enabled=false"])
        .args(["--file-transfers=none", "--file-dialogs=false"])
        .args(["--printing-enabled=false", "--command-enabled=false"])
        .args(["--enable-sharing=false", "--ui-show-logo=false"])
        .arg("--ui-title=Cortex");
    Err(command.exec()).context("Selkies did not start")
}
