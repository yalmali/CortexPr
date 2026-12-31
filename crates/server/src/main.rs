use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use cortex_core::CorePaths;
use cortex_link::client::Client;
use cortex_privd::account;
use cortex_server::DEFAULT_PORT;
use cortex_server::acts::Acts;
use cortex_server::chat::Chats;
use cortex_server::clock;
use cortex_server::files::Files;
use cortex_server::host::Host;
#[cfg(feature = "page")]
use cortex_server::host::{has_desktop, menu_entry, open_browser};
use cortex_server::landing::Landing;
use cortex_server::network::Network;
use cortex_server::remote::Remote;
use cortex_server::store::{ServerStore, lock, restore, terminal_key};
use cortex_server::transfer::Tickets;
use cortex_server::trash::Trash;
use cortex_server::upgrade;
use cortex_server::web::{App, listen, serve};
use serde_json::{Value, json};

/// Cortex server for Linux. Without a command it starts the server if needed
/// and opens its page; installed without the page, it shows its state.
#[derive(Parser)]
#[command(name = "cortex-server", version)]
struct Cli {
    /// Folder of the server's data
    #[arg(long, global = true, env = "CORTEX_SERVER_DATA")]
    data_dir: Option<PathBuf>,
    #[arg(long, global = true, env = "CORTEX_SERVER_PORT", default_value_t = DEFAULT_PORT)]
    port: u16,
    /// Encrypted port for your other computers [default: the one after --port]
    #[arg(long, global = true, env = "CORTEX_SERVER_NETWORK_PORT")]
    network_port: Option<u16>,
    #[command(subcommand)]
    command: Option<Action>,
}

impl Cli {
    fn network_port(&self) -> u16 {
        self.network_port.unwrap_or(self.port.saturating_add(1))
    }
}

#[derive(Subcommand)]
enum Action {
    /// Start the server if needed and open its window (what the icon does)
    #[cfg(feature = "page")]
    Open {
        /// Open the page in the browser, as where the window cannot be drawn
        #[arg(long)]
        browser: bool,
    },
    /// Start the server in the background if needed; opens nothing
    Start,
    /// Show whether the server runs and what is set
    Status,
    /// Start with the computer: on (from the first start) or off
    Autostart { set: Option<Switch> },
    /// Also open the page when you log in on this computer: on or off (default)
    #[cfg(feature = "page")]
    AutostartPage { set: Option<Switch> },
    /// Ask your model; without a question, one line after the other
    Chat {
        /// Go on with this chat (see `chats`)
        #[arg(long)]
        chat: Option<i64>,
        /// Use the memories of this Cortex project, for a new chat
        #[arg(long, conflicts_with = "chat")]
        project: Option<String>,
        /// Only talk in a new chat. Otherwise the model works on the server: it looks, runs commands and writes files
        #[arg(long, conflicts_with = "chat")]
        only_talk: bool,
        /// Says what is usual now
        #[arg(long, hide = true, conflicts_with_all = ["chat", "only_talk"])]
        agent: bool,
        question: Vec<String>,
    },
    /// The agent: `status`, `list` what it did, `show`, `allow`, `deny`, `undo` or `keep` one of these by its number, `ask usual|always|never`, `stop` everything, `resume`
    Agent {
        #[arg(value_parser = cortex_link::agent::WORDS, default_value = "status")]
        what: String,
        value: Option<String>,
        /// With `allow`: also everything else in the same chat
        #[arg(long)]
        all: bool,
    },
    /// List the chats, or delete one
    Chats {
        #[arg(long)]
        delete: Option<i64>,
    },
    /// The models: one answers in the chat, one compares texts for search, and jobs, news and mail can have their own
    #[command(subcommand)]
    Model(ModelAction),
    /// What the model of a provider cost this month; set its prices and a limit
    Spending {
        /// Dollars for a million tokens that the model reads
        #[arg(long, requires = "written")]
        read: Option<f64>,
        /// Dollars for a million tokens that the model writes
        #[arg(long, requires = "read")]
        written: Option<f64>,
        /// Dollars in a month, for all models together; then no question is sent any more
        #[arg(long, requires = "read")]
        limit: Option<f64>,
        /// These are the prices of the model for this work
        #[arg(long = "for", value_parser = WORK, requires = "read", conflicts_with = "limit")]
        work: Option<String>,
    },
    /// Let one of your computers in: prints a code for `cortex server connect`, valid for ten minutes
    Pair {
        /// Under which this server is reached, if it cannot know that itself: the address of a tunnel, for example
        #[arg(long)]
        address: Option<String>,
    },
    /// Whether other computers can connect; those that are signed in stay so
    Network { set: Option<Switch> },
    /// Show how this machine is doing, or one of its lists
    Machine {
        #[arg(value_parser = ["services", "log", "ports", "updates"])]
        what: Option<String>,
        /// Only the log of this service
        #[arg(long)]
        service: Option<String>,
        /// Only errors of the log
        #[arg(long)]
        errors: bool,
    },
    /// Projects that several people and their agents work on, over this server
    Project(cortex_link::shared_words::Project),
    /// The people whom you let into shared projects
    People(cortex_link::shared_words::People),
    /// The news of the feeds that this server reads, and whether these work
    News(cortex_link::daily::News),
    /// Your mailboxes: read them, let the model read them, write and send
    Mail(cortex_link::mail_words::Mail),
    /// Programs and addresses that offer the agent more tools (MCP)
    Tools(cortex_link::know_words::Tools),
    /// Skills: how you want the agent to do certain works
    Skills(cortex_link::know_words::Skills),
    /// Packs of others that add feeds, jobs, programs, skills and screens; `new` begins your own
    Pack(cortex_link::know_words::Packs),
    /// A desktop of this server in the browser; needs the package `cortex-desk`
    Desk(cortex_link::desk::words::Desktop),
    /// Your health data, from FHIR, Apple Health and reports
    Health(cortex_link::know_words::Health),
    /// Your calendar on this server
    Calendar(cortex_link::daily::Calendar),
    /// What the agent does by itself at certain times
    Jobs(cortex_link::daily::Jobs),
    /// What happened since you last looked
    Notices(cortex_link::daily::Notices),
    /// Run the server in this terminal
    Serve,
    /// Stop, no longer start with the computer, and say whether it did (for `cortex-privd on`)
    #[command(hide = true)]
    Leave,
    /// Print the key of the terminal (for `open`)
    #[command(hide = true)]
    Key,
    /// Stop the server
    Stop,
    /// Print a link that signs in one browser, valid for ten minutes
    #[cfg(feature = "page")]
    Link,
    /// Add the program to the application menu
    #[cfg(feature = "page")]
    Install,
    /// Stop the server and remove what it set up; the data stays
    Uninstall,
    /// Print the menu entry (for packages)
    #[cfg(feature = "page")]
    #[command(hide = true)]
    MenuEntry { program: String },
    /// A newer version of this server: show what is new, and install it if you say yes
    Upgrade(cortex_link::update::Upgrade),
    /// Write a checked backup next to the data
    Backup,
    /// Put a backup in place of the data (the server must be stopped)
    Restore { file: PathBuf },
}

#[derive(Clone, Copy, PartialEq, clap::ValueEnum)]
enum Switch {
    On,
    Off,
}

#[derive(Subcommand)]
enum ModelAction {
    /// List what the model program offers
    List {
        #[arg(long, default_value = OLLAMA)]
        address: String,
    },
    /// Let this model answer, or with --search compare texts
    Use {
        name: String,
        /// Of a program on this computer, or of a provider (https://PROVIDER/v1)
        #[arg(long, default_value = OLLAMA)]
        address: String,
        #[arg(long)]
        search: bool,
        /// Only for this work; the model of the chat does what has none of its own
        #[arg(long = "for", value_parser = WORK, conflicts_with = "search")]
        work: Option<String>,
    },
    /// Keep your key for a provider. It is asked for, not shown and never printed again
    Key {
        address: String,
        /// Forget the key
        #[arg(long)]
        remove: bool,
    },
    /// Disconnect the model
    Off {
        #[arg(long)]
        search: bool,
        /// The model of the chat does this work again
        #[arg(long = "for", value_parser = WORK, conflicts_with = "search")]
        work: Option<String>,
    },
}

/// Work that can have a model of its own.
const WORK: [&str; 3] = ["jobs", "news", "mail"];

/// The keys of providers.
const KEYS: &str = "model-keys.json";
const OLLAMA: &str = "http://localhost:11434";

#[cfg(feature = "page")]
const WITHOUT_COMMAND: Action = Action::Open { browser: false };
#[cfg(not(feature = "page"))]
const WITHOUT_COMMAND: Action = Action::Start;

fn main() {
    let cli = Cli::parse();
    if let Err(e) = run(cli) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    account::settle()?;
    let network_port = cli.network_port();
    if cli.data_dir.is_none()
        && let Some(owner) = account::owner()
        && !account::is_apart()
    {
        return apart(cli, owner);
    }
    let host = Host::from_env()?;
    let dir = cli.data_dir.unwrap_or_else(|| host.default_data_dir());
    match cli.command.unwrap_or(WITHOUT_COMMAND) {
        Action::Serve => run_server(&dir, host, cli.port, network_port),
        Action::Start => {
            ensure_running(&dir, &host, cli.port)?;
            status(&dir, &host, cli.port)
        }
        Action::Status => status(&dir, &host, cli.port),
        Action::Leave => {
            let at_start = !host.has_service() || host.starts_at_boot();
            host.remove_service()?;
            stop(&dir)?;
            println!("{}", on_off(at_start));
            Ok(())
        }
        Action::Key => {
            ensure_running(&dir, &host, cli.port)?;
            println!("{}", terminal_key(&dir)?);
            Ok(())
        }
        Action::Autostart { set } => {
            if let Some(set) = set {
                host.set_start_at_boot(set == Switch::On)?;
            }
            println!(
                "starts with the computer: {}",
                on_off(host.starts_at_boot())
            );
            Ok(())
        }
        #[cfg(feature = "page")]
        Action::AutostartPage { set } => {
            if let Some(set) = set {
                host.set_page_at_start(set == Switch::On)?;
            }
            let on = host.opens_page_at_start();
            println!("opens the page when you log in: {}", on_off(on));
            Ok(())
        }
        Action::Chat {
            chat,
            project,
            only_talk,
            agent: _,
            question,
        } => {
            ensure_running(&dir, &host, cli.port)?;
            let question = question.join(" ");
            Ok(terminal(&dir, cli.port)?.chat(chat, project.as_deref(), !only_talk, &question)?)
        }
        Action::Machine {
            what,
            service,
            errors,
        } => {
            ensure_running(&dir, &host, cli.port)?;
            let client = terminal(&dir, cli.port)?;
            Ok(client.show_machine(what.as_deref(), service.as_deref(), errors)?)
        }
        Action::Project(ask) => {
            ensure_running(&dir, &host, cli.port)?;
            let here = Here(&dir, cli.port);
            Ok(cortex_link::shared_words::project(&ask, "", &here)?)
        }
        Action::People(ask) => {
            ensure_running(&dir, &host, cli.port)?;
            let client = terminal(&dir, cli.port)?;
            Ok(cortex_link::shared_words::people(&ask, &client)?)
        }
        Action::News(ask) => {
            ensure_running(&dir, &host, cli.port)?;
            Ok(terminal(&dir, cli.port)?.news(&ask)?)
        }
        Action::Mail(ask) => {
            ensure_running(&dir, &host, cli.port)?;
            let client = terminal(&dir, cli.port)?;
            Ok(cortex_link::mail_words::mail(&ask, &client)?)
        }
        Action::Tools(ask) => {
            ensure_running(&dir, &host, cli.port)?;
            let client = terminal(&dir, cli.port)?;
            Ok(cortex_link::know_words::tools(&ask, &client)?)
        }
        Action::Skills(mut ask) => {
            ask.from_here();
            ensure_running(&dir, &host, cli.port)?;
            let client = terminal(&dir, cli.port)?;
            Ok(cortex_link::know_words::skills(&ask, &client)?)
        }
        Action::Pack(mut ask) => {
            ask.from_here();
            cortex_link::know_words::packs(&ask, || {
                ensure_running(&dir, &host, cli.port)?;
                terminal(&dir, cli.port)
            })
        }
        Action::Desk(ask) => {
            ensure_running(&dir, &host, cli.port)?;
            let client = terminal(&dir, cli.port)?;
            #[cfg(feature = "page")]
            let show = |page: &str| has_desktop() && open_browser(page).is_ok();
            // This edition is for machines without a desktop.
            #[cfg(not(feature = "page"))]
            let show = |_: &str| false;
            Ok(cortex_link::desk::words::run(&ask, &client, show)?)
        }
        Action::Health(ask) => {
            ensure_running(&dir, &host, cli.port)?;
            let client = terminal(&dir, cli.port)?;
            Ok(cortex_link::know_words::health(&ask, &client)?)
        }
        Action::Calendar(ask) => {
            ensure_running(&dir, &host, cli.port)?;
            Ok(terminal(&dir, cli.port)?.calendar(&ask)?)
        }
        Action::Jobs(ask) => {
            ensure_running(&dir, &host, cli.port)?;
            Ok(terminal(&dir, cli.port)?.jobs(&ask)?)
        }
        Action::Notices(ask) => {
            ensure_running(&dir, &host, cli.port)?;
            Ok(terminal(&dir, cli.port)?.notices(&ask)?)
        }
        Action::Agent { what, value, all } => {
            ensure_running(&dir, &host, cli.port)?;
            Ok(terminal(&dir, cli.port)?.agent(&what, value.as_deref(), all)?)
        }
        Action::Chats { delete } => {
            ensure_running(&dir, &host, cli.port)?;
            let terminal = terminal(&dir, cli.port)?;
            match delete {
                None => Ok(terminal.list_chats()?),
                Some(id) => {
                    terminal.ask("DELETE", &format!("/api/chats/{id}"), &Value::Null)?;
                    println!("deleted");
                    Ok(())
                }
            }
        }
        Action::Pair { address } => {
            ensure_running(&dir, &host, cli.port)?;
            let input = json!({ "address": address });
            let made = terminal(&dir, cli.port)?.ask("POST", "/api/pair", &input)?;
            println!("{}", made["code"].as_str().context("no code")?);
            eprintln!(
                "On your computer: cortex server connect CODE. It signs in one computer, within \
                 ten minutes; show it to nobody else."
            );
            Ok(())
        }
        Action::Network { set } => {
            ensure_running(&dir, &host, cli.port)?;
            let terminal = terminal(&dir, cli.port)?;
            if let Some(set) = set {
                let input = json!({ "on": set == Switch::On });
                terminal.ask("POST", "/api/network", &input)?;
            }
            let network = &terminal.state()?["network"];
            let on = network["on"].as_bool() == Some(true);
            println!(
                "other computers can connect: {} (port {})",
                on_off(on),
                network["port"]
            );
            match network["problem"].as_str() {
                Some(why) if on && !why.is_empty() => bail!("the port could not be opened: {why}"),
                _ => Ok(()),
            }
        }
        Action::Spending {
            read,
            written,
            limit,
            work,
        } => {
            ensure_running(&dir, &host, cli.port)?;
            let terminal = terminal(&dir, cli.port)?;
            if let Some(price) = read.zip(written) {
                set_prices(&terminal, price, limit, work.as_deref())?;
            }
            spending(&terminal)
        }
        Action::Model(action) => {
            ensure_running(&dir, &host, cli.port)?;
            model(&terminal(&dir, cli.port)?, action)
        }
        #[cfg(feature = "page")]
        Action::Open { browser } => {
            ensure_running(&dir, &host, cli.port)?;
            if !browser && has_desktop() && host.open_window(&dir, cli.port, None) {
                return Ok(());
            }
            let link = page_link(&dir, cli.port)?;
            if has_desktop() && open_browser(&link).is_ok() {
                return Ok(());
            }
            print_link(&link, cli.port);
            Ok(())
        }
        Action::Stop => {
            println!(
                "{}",
                if stop(&dir)? {
                    "stopped"
                } else {
                    "it was not running"
                }
            );
            Ok(())
        }
        #[cfg(feature = "page")]
        Action::Link => {
            print_link(&page_link(&dir, cli.port)?, cli.port);
            Ok(())
        }
        #[cfg(feature = "page")]
        Action::Install => {
            println!("menu entry: {}", host.add_menu_entry()?.display());
            Ok(())
        }
        Action::Uninstall => {
            host.remove()?;
            stop(&dir)?;
            println!("removed; the data stays in {}", dir.display());
            Ok(())
        }
        #[cfg(feature = "page")]
        Action::MenuEntry { program } => {
            print!("{}", menu_entry(&program));
            Ok(())
        }
        Action::Upgrade(ask) => {
            let updates = upgrade::updates(&dir)?;
            let before = || {
                let kept = ServerStore::open(&dir).and_then(|s| s.backup());
                kept.map(|kept| Some(dir.join("backups").join(kept.name)))
                    .map_err(|e| cortex_core::CortexError::Unavailable(format!("{e:#}")))
            };
            if ask.run(&updates, before)? && !account::is_apart() {
                // The program in place now ends the old one and starts itself.
                Command::new(updates.program())
                    .arg("--data-dir")
                    .arg(&dir)
                    .args(["--port", &cli.port.to_string(), "start"])
                    .status()?;
            }
            Ok(())
        }
        Action::Backup => {
            let backup = ServerStore::open(&dir)?.backup()?;
            println!("{}", dir.join("backups").join(backup.name).display());
            Ok(())
        }
        Action::Restore { file } => {
            if let Some(kept) = restore(&dir, &file)? {
                println!("the replaced data is kept in {}", kept.display());
            }
            println!("restored; every device has to sign in again");
            Ok(())
        }
    }
}

/// The server has a system user of its own. Its owner gets to it as an
/// administrator, and then this program goes on with the identity of the server.
fn apart(cli: Cli, owner: u32) -> Result<()> {
    let service = |word: &str| -> Result<()> {
        let done = Command::new("systemctl")
            .args([word, account::SERVICE])
            .status()?;
        if !done.success() {
            bail!("see `journalctl -u {}`", account::SERVICE);
        }
        Ok(())
    };
    let program = account::safe_program("cortex-server")?;
    let command = cli.command.unwrap_or(WITHOUT_COMMAND);
    if !rustix::process::geteuid().is_root() {
        return match command {
            #[cfg(feature = "page")]
            Action::Open { browser } => open_apart(&program, cli.port, browser),
            Action::Status => {
                println!("Cortex server {}", env!("CARGO_PKG_VERSION"));
                println!("runs under a system user of its own, with administrator rights");
                let _ = Command::new("systemctl")
                    .args(["is-active", account::SERVICE])
                    .status()?;
                println!("more: sudo {} status", program.display());
                Ok(())
            }
            _ => bail!(
                "this server has administrator rights, so only an administrator reaches it from \
                 the terminal: write `sudo {}` before the command",
                program.display()
            ),
        };
    }
    match command {
        Action::Stop => {
            service("stop")?;
            println!("stopped");
            return Ok(());
        }
        Action::Autostart { set: Some(set) } => {
            let on = set == Switch::On;
            service(if on { "enable" } else { "disable" })?;
            println!("starts with the computer: {}", on_off(on));
            return Ok(());
        }
        Action::Uninstall => bail!("take the administrator rights back first: cortex-privd off"),
        Action::Serve | Action::Status | Action::Restore { .. } | Action::Upgrade(_) => {}
        _ => service("start")?,
    }
    use std::os::unix::process::CommandExt;
    let mut same = account::command(owner, true, &program)?;
    same.args(std::env::args_os().skip(1));
    Err(same.exec().into())
}

/// The desktop asks the owner for the password, then the window opens. The
/// browser needs that only for its first visit.
#[cfg(feature = "page")]
fn open_apart(program: &Path, port: u16, browser: bool) -> Result<()> {
    let page = format!("http://127.0.0.1:{port}/");
    if has_desktop() && !browser {
        let asked = Command::new("pkexec").arg(program).arg("key").output();
        if let Ok(asked) = asked
            && asked.status.success()
        {
            let key = String::from_utf8(asked.stdout)?;
            let host = Host::from_env()?;
            if host.open_window(Path::new(account::DATA), port, Some(key.trim())) {
                return Ok(());
            }
        }
    }
    if !has_desktop() || open_browser(&page).is_err() {
        println!("{page}");
    }
    println!(
        "A browser that is not signed in needs a link: sudo {} link",
        program.display()
    );
    Ok(())
}

fn terminal(dir: &Path, port: u16) -> Result<Client> {
    let key = terminal_key(dir).context("the running server cannot be asked")?;
    Ok(Client::here(port, key))
}

/// Copies of shared projects on this machine reach the server that runs here.
struct Here<'a>(&'a Path, u16);

impl cortex_link::shared::Reach for Here<'_> {
    fn client(&self, _: &str) -> cortex_core::Result<Client> {
        terminal(self.0, self.1)
            .map_err(|e| cortex_core::CortexError::Unavailable(format!("{e:#}")))
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

fn status(dir: &Path, host: &Host, port: u16) -> Result<()> {
    println!("Cortex server {}", env!("CARGO_PKG_VERSION"));
    println!(
        "starts with the computer: {}",
        on_off(host.starts_at_boot())
    );
    if cfg!(feature = "page") {
        let on = host.opens_page_at_start();
        println!("opens the page when you log in: {}", on_off(on));
    }
    if !is_running(dir)? {
        println!("not running; `cortex-server start` starts it");
        return Ok(());
    }
    let state = terminal(dir, port)?.state()?;
    println!("running at port {port}");
    if let Some(newer) = state["newer"].as_str() {
        println!("version {newer} is there; `cortex-server upgrade` shows what is new");
    }
    match state["model"]["name"].as_str() {
        Some(name) => println!("model: {name}; ask it with `cortex-server chat`"),
        None => println!("no model; see `cortex-server model --help`"),
    }
    for work in ["search", "jobs", "news", "mail"] {
        if let Some(name) = state[format!("{work}Model")]["name"].as_str() {
            println!("model for {work}: {name}");
        }
    }
    Ok(())
}

fn model(terminal: &Client, action: ModelAction) -> Result<()> {
    let connect = |address: &str, name: &str, search: bool, work: Option<&str>| {
        let input = json!({ "address": address, "name": name, "for": work.unwrap_or("chat") });
        let path = if search {
            "/api/search-model"
        } else {
            "/api/model"
        };
        terminal.ask("POST", path, &input)
    };
    match action {
        ModelAction::List { address } => {
            let input = json!({ "address": address });
            let found = terminal.ask("POST", "/api/model/names", &input)?;
            for name in found["names"].as_array().into_iter().flatten() {
                println!("{}", name.as_str().unwrap_or_default().escape_debug());
            }
        }
        ModelAction::Use {
            name,
            address,
            search,
            work,
        } => {
            connect(&address, &name, search, work.as_deref())?;
            let task = match work.as_deref() {
                Some("jobs") => "does the jobs",
                Some("news") => "reads the news",
                Some(_) => "reads the mail",
                None if search => "compares texts",
                None => "answers",
            };
            println!("{name} {task} from now on");
            if cortex_link::leaves_this_computer(&address)? {
                let what = match work.as_deref() {
                    Some("jobs") => "What your jobs ask, and what they find for it,",
                    Some("news") => "New entries of your sources, and what you care about,",
                    Some(_) => "The letters that it reads for you, and what you care about,",
                    None if search => "The texts of your memories and code, without secret ones,",
                    None => "What you ask, and the memories that you let it use,",
                };
                println!("{what} go to this provider.");
            }
        }
        ModelAction::Key { address, remove } => {
            let key = if remove {
                String::new()
            } else {
                cortex_link::keys::ask()?
            };
            let input = json!({ "address": address, "key": key });
            terminal.ask("POST", "/api/model/key", &input)?;
            let kept = !key.trim().is_empty();
            println!(
                "{}",
                if kept {
                    "the key is kept"
                } else {
                    "no key is kept"
                }
            );
        }
        ModelAction::Off { search, work } => {
            connect("", "", search, work.as_deref())?;
            println!("disconnected");
        }
    }
    Ok(())
}

fn set_prices(
    terminal: &Client,
    (read, written): (f64, f64),
    limit: Option<f64>,
    work: Option<&str>,
) -> Result<()> {
    let price = json!({ "read": read, "written": written });
    let input = match work {
        None => json!({ "read": read, "written": written, "limit": limit }),
        // The other amounts stay as they are.
        Some(work) => {
            let known = terminal.ask("GET", "/api/state", &Value::Null)?;
            let known = &known["spending"];
            json!({
                "read": known["price"]["read"], "written": known["price"]["written"],
                "limit": known["limit"], "others": { work: price },
            })
        }
    };
    terminal.ask("POST", "/api/spending", &input)?;
    Ok(())
}

fn spending(terminal: &Client) -> Result<()> {
    let state = terminal.ask("GET", "/api/state", &Value::Null)?;
    let spent = &state["spending"];
    println!(
        "this month: {:.4} dollars, {} tokens read, {} written",
        spent["dollars"].as_f64().unwrap_or_default(),
        spent["read"],
        spent["written"]
    );
    if spent["unpriced"].as_i64() != Some(0) {
        println!(
            "not counted in dollars: {} answers without a price",
            spent["unpriced"]
        );
    }
    match spent["price"].as_object() {
        Some(p) => println!(
            "price for a million tokens: {} read, {} written",
            p["read"], p["written"]
        ),
        None => println!("no price is set"),
    }
    for (work, p) in spent["others"].as_object().into_iter().flatten() {
        if p.is_object() {
            println!("for {work}: {} read, {} written", p["read"], p["written"]);
        }
    }
    match spent["limit"].as_f64() {
        Some(limit) => println!("limit for a month: {limit} dollars"),
        None => println!("no limit"),
    }
    Ok(())
}

#[cfg(feature = "page")]
fn page_link(dir: &Path, port: u16) -> Result<String> {
    // The number, not `localhost`: that name can also lead to `::1`, where
    // another user of this computer could wait for the link.
    // After `#`: a browser does not send it, so it is in no log.
    let secret = ServerStore::open(dir)?.new_link()?;
    Ok(format!("http://127.0.0.1:{port}/#link={secret}"))
}

#[cfg(feature = "page")]
fn print_link(link: &str, port: u16) {
    println!("{link}");
    println!("The link signs in one browser, once, within ten minutes.");
    println!("From another computer, first run there: ssh -L {port}:127.0.0.1:{port} THIS-SERVER");
}

fn is_running(dir: &Path) -> Result<bool> {
    Ok(lock(dir)?.is_none())
}

fn process(dir: &Path) -> Result<u32> {
    std::fs::read_to_string(dir.join("lock"))?
        .parse()
        .context("the process of the server is not known")
}

/// Whether the running server is still the program from before an update, or
/// from before the page was added. Linux marks a replaced file as deleted.
fn is_other_program(dir: &Path) -> Result<bool> {
    let running = std::fs::read_link(format!("/proc/{}/exe", process(dir)?));
    Ok(running.is_ok_and(|p| std::env::current_exe().is_ok_and(|own| own != p)))
}

/// Ask the running server to end. False when none runs.
fn stop(dir: &Path) -> Result<bool> {
    if !is_running(dir)? {
        return Ok(false);
    }
    let id = process(dir)?;
    let asked = Command::new("kill").arg(id.to_string()).status()?;
    if !asked.success() {
        bail!("the server (process {id}) cannot be stopped by this user");
    }
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(20) {
        if !is_running(dir)? {
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    bail!("the server (process {id}) is still busy")
}

/// Whether this server answers, not just some program at its port: only this
/// one accepts the key in the folder.
fn wait_until_ready(dir: &Path, port: u16) -> Result<bool> {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(10) {
        let answers = |t: Client| t.ask("GET", "/api/chats", &Value::Null).is_ok();
        if terminal(dir, port).is_ok_and(answers) {
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(50));
        // Give up at once when it ended, but not before it could begin.
        if started.elapsed() > Duration::from_secs(1) && !is_running(dir)? {
            break;
        }
    }
    Ok(false)
}

fn ensure_running(dir: &Path, host: &Host, port: u16) -> Result<()> {
    if is_running(dir)? {
        if !is_other_program(dir)? {
            // Another command may have started it a moment ago.
            if wait_until_ready(dir, port)? {
                return Ok(());
            }
            bail!("the server runs, but does not answer at port {port}");
        }
        stop(dir)?;
    }
    if account::is_apart() {
        bail!(
            "the server did not start; see `journalctl -u {}`",
            account::SERVICE
        );
    }
    let usual = *dir == host.default_data_dir() && port == DEFAULT_PORT;
    let service = usual && host.has_user_services();
    let updates = upgrade::updates(dir)?;
    // A new version that does not work goes back after some starts.
    let patience = if updates.is_on_trial() { 90 } else { 0 };
    let started = Instant::now();
    begin(dir, host, port, service)?;
    while !wait_until_ready(dir, port)? {
        if started.elapsed() >= Duration::from_secs(patience) {
            let log = std::fs::read_to_string(dir.join("server.log")).unwrap_or_default();
            bail!("the server did not start. {}", log.trim());
        }
        // systemd starts a service again itself.
        if !service && !is_running(dir)? {
            begin(dir, host, port, service)?;
        }
    }
    let runs = &terminal(dir, port)?.state()?["version"];
    if patience > 0 && runs != env!("CARGO_PKG_VERSION") {
        eprintln!("the new version did not work; version {runs} is back in place");
    }
    Ok(())
}

fn begin(dir: &Path, host: &Host, port: u16, service: bool) -> Result<()> {
    if service {
        if host.has_service() {
            host.refresh_service()?;
        } else {
            // The owner's choice: on, until somebody turns it off.
            if let Err(e) = host.set_start_at_boot(true) {
                eprintln!("{e:#}");
            }
            eprintln!("It starts with the computer from now on; `autostart off` ends that.");
        }
        host.start_service()?;
    } else {
        use std::os::unix::process::CommandExt;
        Command::new(std::env::current_exe()?)
            .arg("--data-dir")
            .arg(dir)
            .args(["--port", &port.to_string(), "serve"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(dir.join("server.log"))?)
            // Closing the terminal or the menu must not end the server.
            .process_group(0)
            .spawn()?;
    }
    Ok(())
}

#[tokio::main]
async fn run_server(dir: &Path, host: Host, port: u16, network_port: u16) -> Result<()> {
    use tokio::signal::unix::{SignalKind, signal};
    let _lock = lock(dir)?.context("the server is already running")?;
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let updates = upgrade::updates(dir)?;
    upgrade::before_start(dir, port, &updates)?;
    let store = Arc::new(ServerStore::open(dir)?);
    if let Some(version) = updates.take_failed()? {
        store.notice("update_failed", &version, None)?;
    }
    store.end_interrupted()?;
    store.end_interrupted_runs()?;
    store.end_interrupted_mail()?;
    store.end_interrupted_tools()?;
    store.allow_terminal()?;
    let memory = CorePaths::from_env();
    cortex_core::meaning::set_connector(cortex_link::connect);
    if account::is_apart() {
        // Not where every program of the owner can read them.
        let (old, new) = (memory.root.join(KEYS), dir.join(KEYS));
        if old.is_file() && !new.exists() {
            std::fs::copy(old, new)?;
        }
        cortex_link::keys::keep_in(dir);
    } else {
        cortex_link::keys::keep_in(&memory.root);
    }
    cortex_link::keep_ready(memory.clone(), None);
    let network = Network::new(dir, store.clone(), network_port)?;
    // Only now: who starts the server takes an open port as ready.
    let listener = listen(port).await?;
    let files = Arc::new(Files::new(dir, &memory.root));
    let acts = Arc::new(Acts::new(
        store.clone(),
        files.clone(),
        dir,
        host.home().context("no home folder is known")?,
        cortex_privd::SOCKET.into(),
    ));
    let landing = Landing::new(store.clone(), acts.clone(), dir);
    landing.recover()?;
    landing.tidy_exchange()?;
    let app = Arc::new(App {
        landing,
        files,
        copies: Default::default(),
        trash: Trash::new(host.data()),
        chats: Chats::new(store.clone(), memory, acts),
        store,
        host,
        port,
        network,
        tickets: Tickets::default(),
        remote: Remote::of_user(),
        started: Instant::now(),
        stop: stop.clone(),
    });
    let mut terminate = signal(SignalKind::terminate())?;
    tokio::spawn(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
        stop.send_replace(true);
    });
    app.chats.take_up()?;
    clock::start(&app);
    eprintln!("cortex-server: http://127.0.0.1:{port}");
    serve(listener, app.clone(), stopped).await;
    tokio::task::spawn_blocking(move || {
        app.landing.end();
        app.chats.end();
        if let Err(e) = app.chats.acts.close_connections() {
            eprintln!("cortex-server: {e:#}");
        }
    })
    .await?;
    // It came as far as its orderly end.
    if updates.is_on_trial() {
        updates.proven()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    /// A name given twice in a command is only found by building all of them.
    #[test]
    fn every_command_can_be_built() {
        super::Cli::command().debug_assert();
    }
}
