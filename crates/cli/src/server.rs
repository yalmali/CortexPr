//! `cortex server`: use your Cortex server from this computer.

use std::io::{BufRead, IsTerminal};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use cortex_core::server_task::Order;
use cortex_link::client::plain;
use cortex_link::pair::{Paired, Servers, this_computer};
use serde_json::{Value, json};

#[derive(Subcommand, Debug)]
pub enum ServerAction {
    /// Connect with the code that `cortex-server pair` or the page of the server shows
    Connect {
        /// Asked for when it is left out
        code: Option<String>,
        /// How you want to call the server
        #[arg(long, default_value = "server")]
        name: String,
    },
    /// List the servers of this computer
    List,
    /// Show whether the server answers, and its models
    Status {
        #[arg(long)]
        server: Option<String>,
    },
    /// Open the page of the server in the browser, for as long as this command runs
    Open {
        #[arg(long)]
        server: Option<String>,
    },
    /// Ask the model of the server; without a question, one line after the other
    Chat {
        /// Go on with this chat
        #[arg(long)]
        chat: Option<i64>,
        /// Let a new chat use the memories of this project of the server
        #[arg(long, conflicts_with = "chat")]
        project: Option<String>,
        /// Only talk in a new chat. Otherwise the model works on the server: it looks, runs commands and writes files
        #[arg(long, conflicts_with = "chat")]
        only_talk: bool,
        /// Says what is usual now
        #[arg(long, hide = true, conflicts_with_all = ["chat", "only_talk"])]
        agent: bool,
        #[arg(long)]
        server: Option<String>,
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
        #[arg(long)]
        server: Option<String>,
    },
    /// Give the server's agent a task, wait for the end, and fetch its files. An agent on this computer can do the same. Ctrl+C only ends the waiting
    Task {
        /// Go on with this task, or without a text see how it is
        #[arg(long)]
        id: Option<i64>,
        /// Send this file with it; can be repeated
        #[arg(long = "file")]
        files: Vec<PathBuf>,
        /// Folder for files that come back
        #[arg(long, default_value = ".")]
        into: PathBuf,
        /// Do not wait for the end
        #[arg(long)]
        no_wait: bool,
        /// Stop the task with this id
        #[arg(long, requires = "id")]
        stop: bool,
        #[arg(long)]
        server: Option<String>,
        text: Vec<String>,
    },
    /// List the tasks that agents and `task` gave to the server
    Tasks {
        #[arg(long)]
        server: Option<String>,
    },
    /// List a folder of the server, or search names in it and below. A path without / at its beginning is in your home folder there
    Files {
        #[arg(default_value = "")]
        folder: String,
        /// Only what has this in its name, also in the folders below
        #[arg(long)]
        find: Option<String>,
        /// Only lines of text files with this in them, also in the folders below
        #[arg(long, conflicts_with = "find")]
        text: Option<String>,
        /// Also names that begin with a dot
        #[arg(long, conflicts_with_all = ["find", "text"])]
        all: bool,
        #[arg(long)]
        server: Option<String>,
    },
    /// Projects that several people and their agents work on, over the server
    Project {
        #[command(flatten)]
        ask: cortex_link::shared_words::Project,
        #[arg(long)]
        server: Option<String>,
    },
    /// The people whom you let into shared projects
    People {
        #[command(flatten)]
        ask: cortex_link::shared_words::People,
        #[arg(long)]
        server: Option<String>,
    },
    /// Fetch a file or a whole folder from the server. If the folder is here
    /// already, only what it lacks
    Get {
        path: String,
        /// A folder as one ZIP file
        #[arg(long)]
        zip: bool,
        /// Folder of this computer; without it the current one
        #[arg(long, default_value = ".")]
        into: PathBuf,
        #[arg(long)]
        server: Option<String>,
    },
    /// Send files or whole folders to the server. After a break, the same command
    /// again only sends what is missing
    Put {
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// Folder of the server; without it your home folder there
        #[arg(long, default_value = "")]
        into: String,
        /// Also in place of a file with the same name
        #[arg(long)]
        replace: bool,
        #[arg(long)]
        server: Option<String>,
    },
    /// Show how the machine of the server is doing, or one of its lists
    Machine {
        #[arg(value_parser = ["services", "log", "ports", "updates"])]
        what: Option<String>,
        /// Only the log of this service
        #[arg(long)]
        service: Option<String>,
        /// Only errors of the log
        #[arg(long)]
        errors: bool,
        #[arg(long)]
        server: Option<String>,
    },
    /// The news of the feeds that the server reads, and whether these work
    News {
        #[command(flatten)]
        ask: cortex_link::daily::News,
        #[arg(long)]
        server: Option<String>,
    },
    /// Your mailboxes on the server: read them, write and send
    Mail {
        #[command(flatten)]
        ask: cortex_link::mail_words::Mail,
        #[arg(long)]
        server: Option<String>,
    },
    /// Programs and addresses that offer the server's agent more tools (MCP)
    Tools {
        #[command(flatten)]
        ask: cortex_link::know_words::Tools,
        #[arg(long)]
        server: Option<String>,
    },
    /// Skills of the server's agent
    Skills {
        #[command(flatten)]
        ask: cortex_link::know_words::Skills,
        #[arg(long)]
        server: Option<String>,
    },
    /// Packs of others that add feeds, jobs, programs, skills and screens to the server
    Pack {
        #[command(flatten)]
        ask: cortex_link::know_words::Packs,
        #[arg(long)]
        server: Option<String>,
    },
    /// A desktop of the server in the browser of this computer
    Desk {
        #[command(flatten)]
        ask: cortex_link::desk::words::Desktop,
        #[arg(long)]
        server: Option<String>,
    },
    /// Your health data on the server
    Health {
        #[command(flatten)]
        ask: cortex_link::know_words::Health,
        #[arg(long)]
        server: Option<String>,
    },
    /// Your calendar on the server
    Calendar {
        #[command(flatten)]
        ask: cortex_link::daily::Calendar,
        #[arg(long)]
        server: Option<String>,
    },
    /// What the agent of the server does by itself at certain times
    Jobs {
        #[command(flatten)]
        ask: cortex_link::daily::Jobs,
        #[arg(long)]
        server: Option<String>,
    },
    /// What happened on the server since you last looked
    Notices {
        #[command(flatten)]
        ask: cortex_link::daily::Notices,
        #[arg(long)]
        server: Option<String>,
    },
    /// List the chats on the server
    Chats {
        #[arg(long)]
        server: Option<String>,
    },
    /// Change your key for a provider on the server. It is asked for, not shown, and tried there before it replaces the earlier one
    Key {
        /// Address of the provider; without it that of the model for the chat
        address: Option<String>,
        /// Forget the key
        #[arg(long)]
        remove: bool,
        #[arg(long)]
        server: Option<String>,
    },
    /// The server has another address now
    Move {
        host: String,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        server: Option<String>,
    },
    /// Sign this computer out of the server and forget it
    Forget {
        #[arg(long)]
        server: Option<String>,
    },
}

impl ServerAction {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Connect { .. } => "connect",
            Self::List => "list",
            Self::Status { .. } => "status",
            Self::Open { .. } => "open",
            Self::Chat { .. } => "chat",
            Self::Agent { .. } => "agent",
            Self::Task { .. } => "task",
            Self::Tasks { .. } => "tasks",
            Self::Chats { .. } => "chats",
            Self::Files { .. } => "files",
            Self::Get { .. } => "get",
            Self::Put { .. } => "put",
            Self::Machine { .. } => "machine",
            Self::Project { .. } => "project",
            Self::People { .. } => "people",
            Self::News { .. } => "news",
            Self::Mail { .. } => "mail",
            Self::Tools { .. } => "tools",
            Self::Skills { .. } => "skills",
            Self::Pack { .. } => "pack",
            Self::Desk { .. } => "desk",
            Self::Health { .. } => "health",
            Self::Calendar { .. } => "calendar",
            Self::Jobs { .. } => "jobs",
            Self::Notices { .. } => "notices",
            Self::Key { .. } => "key",
            Self::Move { .. } => "move",
            Self::Forget { .. } => "forget",
        }
    }
}

pub fn run(folder: &Path, action: ServerAction) -> Result<()> {
    let servers = Servers::in_folder(folder);
    match action {
        ServerAction::Connect { code, name } => {
            let code = match code {
                Some(code) => code,
                None => typed_code()?,
            };
            let server = servers.connect(&code.parse()?, &name, &this_computer())?;
            println!("connected: {}", server.name);
        }
        ServerAction::List => {
            for server in servers.all()? {
                let hosts = server.place.hosts.join(", ");
                println!("{}\t{hosts}\tport {}", server.name, server.place.port);
            }
        }
        ServerAction::Status { server } => status(&servers.find(server.as_deref())?)?,
        ServerAction::Open { server } => open(&servers.find(server.as_deref())?)?,
        ServerAction::Chat {
            chat,
            project,
            only_talk,
            agent: _,
            server,
            question,
        } => servers.find(server.as_deref())?.client().chat(
            chat,
            project.as_deref(),
            !only_talk,
            &question.join(" "),
        )?,
        ServerAction::Task {
            id,
            files,
            into,
            no_wait,
            stop,
            server,
            text,
        } => {
            let order = Order {
                text: text.join(" "),
                id,
                stop,
                files,
                into: Some(into),
                server,
                patience: no_wait.then_some(Duration::ZERO),
            };
            println!("{}", cortex_link::tasks::give(folder, &order)?);
        }
        ServerAction::Tasks { server } => {
            servers.find(server.as_deref())?.client().list_tasks()?;
        }
        ServerAction::Agent {
            what,
            value,
            all,
            server,
        } => {
            let client = servers.find(server.as_deref())?.client();
            client.agent(&what, value.as_deref(), all)?;
        }
        ServerAction::Chats { server } => {
            servers.find(server.as_deref())?.client().list_chats()?;
        }
        ServerAction::Files {
            folder,
            find,
            text,
            all,
            server,
        } => {
            let client = servers.find(server.as_deref())?.client();
            match (find, text) {
                (Some(name), _) => client.find_files(&folder, &name)?,
                (_, Some(words)) => client.search_files(&folder, &words)?,
                _ => client.list_files(&folder, all)?,
            }
        }
        ServerAction::Get {
            path,
            zip,
            into,
            server,
        } => {
            let client = servers.find(server.as_deref())?.client();
            if !zip && let Some((place, sum)) = client.get_folder(&path, &into)? {
                println!("{place}");
                return told(&sum);
            }
            println!("{}", client.fetch(&path, &into)?.display());
        }
        ServerAction::Put {
            files,
            into,
            replace,
            server,
        } => {
            let client = servers.find(server.as_deref())?.client();
            for file in files {
                let sent = client.put(&file, &into, replace);
                let sum = sent.with_context(|| format!("{} was not sent", file.display()))?;
                println!("sent: {}", file.display());
                if file.is_dir() {
                    told(&sum)?;
                }
            }
        }
        ServerAction::Machine {
            what,
            service,
            errors,
            server,
        } => {
            let client = servers.find(server.as_deref())?.client();
            client.show_machine(what.as_deref(), service.as_deref(), errors)?;
        }
        ServerAction::Project { ask, server } => {
            let server = server.unwrap_or_default();
            cortex_link::shared_words::project(&ask, &server, &servers)?;
        }
        ServerAction::People { ask, server } => {
            let client = servers.find(server.as_deref())?.client();
            cortex_link::shared_words::people(&ask, &client)?;
        }
        ServerAction::News { ask, server } => {
            servers.find(server.as_deref())?.client().news(&ask)?;
        }
        ServerAction::Mail { ask, server } => {
            let client = servers.find(server.as_deref())?.client();
            cortex_link::mail_words::mail(&ask, &client)?;
        }
        ServerAction::Tools { ask, server } => {
            let client = servers.find(server.as_deref())?.client();
            cortex_link::know_words::tools(&ask, &client)?;
        }
        ServerAction::Skills { ask, server } => {
            let client = servers.find(server.as_deref())?.client();
            cortex_link::know_words::skills(&ask, &client)?;
        }
        ServerAction::Pack { ask, server } => {
            cortex_link::know_words::packs(&ask, || {
                anyhow::Ok(servers.find(server.as_deref())?.client())
            })?;
        }
        ServerAction::Desk { ask, server } => {
            let client = servers.find(server.as_deref())?.client();
            cortex_link::desk::words::run(&ask, &client, open_browser)?;
        }
        ServerAction::Health { ask, server } => {
            let client = servers.find(server.as_deref())?.client();
            cortex_link::know_words::health(&ask, &client)?;
        }
        ServerAction::Calendar { ask, server } => {
            servers.find(server.as_deref())?.client().calendar(&ask)?;
        }
        ServerAction::Jobs { ask, server } => {
            servers.find(server.as_deref())?.client().jobs(&ask)?;
        }
        ServerAction::Notices { ask, server } => {
            servers.find(server.as_deref())?.client().notices(&ask)?;
        }
        ServerAction::Key {
            address,
            remove,
            server,
        } => change_key(&servers.find(server.as_deref())?, address, remove)?,
        ServerAction::Move { host, port, server } => {
            servers.move_to(server.as_deref(), &host, port)?;
            println!("the server answers at {host}");
        }
        ServerAction::Forget { server } => {
            if servers.forget(server.as_deref())? {
                println!("signed out and forgotten");
            } else {
                println!(
                    "forgotten here. The server did not answer: remove this computer there, too, \
                     on its page under Server"
                );
            }
        }
    }
    Ok(())
}

fn typed_code() -> Result<String> {
    let input = std::io::stdin();
    if input.is_terminal() {
        eprint!("Code of the server: ");
    }
    let mut line = String::new();
    input.lock().read_line(&mut line)?;
    Ok(line)
}

fn status(server: &Paired) -> Result<()> {
    let state = server.client().state()?;
    let version = state["version"].as_str().unwrap_or_default();
    println!("{} answers, Cortex server {}", server.name, plain(version));
    for (field, task) in [("model", "chat"), ("searchModel", "search")] {
        let model = state[field]["name"].as_str().map_or("none".into(), plain);
        println!("model for {task}: {model}");
    }
    Ok(())
}

fn change_key(server: &Paired, address: Option<String>, remove: bool) -> Result<()> {
    let client = server.client();
    let address = match address {
        Some(address) => address,
        None => {
            let state = client.state()?;
            let used = state["model"]["address"].as_str();
            used.context("name the address: cortex server key https://PROVIDER/v1")?
                .to_string()
        }
    };
    let key = if remove {
        String::new()
    } else {
        cortex_link::keys::ask()?
    };
    if !remove && key.trim().is_empty() {
        bail!("no key was entered; `--remove` forgets the one there");
    }
    let input = json!({ "address": address, "key": key });
    client.ask("POST", "/api/model/key", &input)?;
    let done = if remove {
        "no key is kept"
    } else {
        "the server accepted the key and keeps it"
    };
    println!("{done} for {}", plain(&address));
    Ok(())
}

fn open(server: &Paired) -> Result<()> {
    let port = server.page_port;
    let listener = TcpListener::bind(("127.0.0.1", port)).with_context(|| {
        format!("port {port} of this computer is in use; is the page open already?")
    })?;
    let made = server.client().ask("POST", "/api/link", &Value::Null)?;
    let link = made["link"].as_str().context("no link")?;
    let page = format!("http://127.0.0.1:{port}/");
    println!(
        "the page of {} is at {page} until you press Ctrl+C",
        server.name
    );
    // After `#`: a browser does not send it, so it is in no log.
    let link = format!("{page}#link={link}");
    if !open_browser(&link) {
        println!("open this link, it works once: {link}");
    }
    server.serve_page(&listener)?;
    Ok(())
}

fn open_browser(address: &str) -> bool {
    let (program, first) = if cfg!(target_os = "macos") {
        ("open", None)
    } else if cfg!(windows) {
        ("rundll32", Some("url.dll,FileProtocolHandler"))
    } else {
        ("xdg-open", None)
    };
    let mut command = Command::new(program);
    command.args(first).arg(address);
    command.stdout(Stdio::null()).stderr(Stdio::null());
    command.status().is_ok_and(|s| s.success())
}

/// What became of a folder. A file that did not arrive is a failure.
fn told(sum: &cortex_link::folders::Sum) -> anyhow::Result<()> {
    for line in sum.lines() {
        eprintln!("{line}");
    }
    anyhow::ensure!(sum.failed.is_empty(), "some files were not transferred");
    Ok(())
}
