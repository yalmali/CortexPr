//! Connected programs, skills and health data from a terminal. The words are
//! the same in `cortex-server` and in `cortex server`.

use std::io::Read;
use std::path::Path;

use clap::Args;
use cortex_core::{CortexError, Result};
use jiff::tz::TimeZone;
use serde_json::{Value, json};

use crate::agent::exact;
use crate::client::Client;
use crate::daily::{clock, line, needed, number, rows};
use crate::shared_words::person_says_yes;

/// `println!`, but the end of a program that reads it, as `head`, is no error.
macro_rules! out {
    ($($text:tt)*) => {
        match std::io::Write::write_fmt(&mut std::io::stdout(), format_args!("{}\n", format_args!($($text)*))) {
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => return Ok(()),
            done => done?,
        }
    };
}

#[derive(Args, Debug)]
#[group(skip)] // The command around it has a group of the same name.
pub struct Tools {
    /// `list` the programs; `add` one: a COMMAND in quotes, or an address with https://.
    /// `import` a list (mcpServers) from the input.
    /// By their number: `show` the tools, `check`, `on`, `off`, `remove`,
    /// `secret` (asks for its value), `allow` a --tool to be used
    #[arg(value_parser = ["list", "add", "import", "show", "check", "on", "off", "remove", "secret", "allow"],
        default_value = "list", verbatim_doc_comment)]
    what: String,
    value: Option<String>,
    /// With `add`: how it is called here
    #[arg(long, default_value = "")]
    name: String,
    /// With `add` and `secret`: the variable or header that has a key
    #[arg(long, default_value = "")]
    secret: String,
    /// With `add`: a folder that the program may read and change
    #[arg(long)]
    folder: Vec<String>,
    /// With `add`: it may not use the network
    #[arg(long)]
    offline: bool,
    /// With `allow`: the tool
    #[arg(long, default_value = "")]
    tool: String,
    /// With `allow`: after asking you, without asking, or not at all
    #[arg(long = "use", value_parser = ["ask", "free", "off"], default_value = "ask")]
    how: String,
}

fn state(one: &Value) -> String {
    match (one["on"] == true, line(&one["state"])) {
        (false, _) => "off".into(),
        (true, state) if state.is_empty() => "new".into(),
        (true, state) => state,
    }
}

pub fn tools(ask: &Tools, client: &Client) -> Result<()> {
    let value = ask.value.as_deref();
    let post = |path: &str, input: Value| client.ask("POST", path, &input);
    let mine = || Ok::<_, CortexError>(format!("/api/connections/{}", number(value)?));
    let told = |one: &Value| {
        let (state, name) = (state(one), line(&one["name"]));
        println!("{}\t{state}\t{name}", one["id"]);
        if one["problem"] != "" {
            println!("    problem: {}", line(&one["problem"]));
        }
    };
    match ask.what.as_str() {
        "list" => {
            let found = client.ask("GET", "/api/connections", &Value::Null)?;
            for one in rows(&found, "connections") {
                let count = one["tools"].as_array().map_or(0, Vec::len);
                let (state, name) = (state(one), line(&one["name"]));
                out!("{}\t{state}\t{name}\t{count} tools", one["id"]);
                if one["problem"] != "" {
                    out!("    problem: {}", line(&one["problem"]));
                }
            }
        }
        "add" => {
            let place = needed(value, "a command in quotes or an address")?;
            let is_address = place.starts_with("https://") || place.starts_with("http://");
            let mut secrets = json!({});
            if !ask.secret.is_empty() {
                secrets[&ask.secret] = crate::keys::ask_for(&ask.secret)?.into();
            }
            let name = if ask.name.is_empty() {
                "tools"
            } else {
                &ask.name
            };
            let input = json!({
                "name": name, if is_address { "url" } else { "command" }: place,
                "secrets": secrets, "folders": ask.folder, "network": !ask.offline,
            });
            told(&post("/api/connections", input)?);
        }
        "import" => {
            let mut text = String::new();
            std::io::stdin().take(1_000_000).read_to_string(&mut text)?;
            let found = post("/api/connections/list", json!({ "text": text }))?;
            let count = |name: &str| found[name].as_array().map_or(0, Vec::len);
            println!("{} connected, {} not", count("added"), count("refused"));
        }
        "show" => {
            let one = client.ask("GET", &mine()?, &Value::Null)?;
            for (name, title) in [("command", "command"), ("url", "address")] {
                if one[name] != "" {
                    out!("{title}: {}", exact(one[name].as_str().unwrap_or_default()));
                }
            }
            for tool in rows(&one, "tools") {
                let (name, how) = (line(&tool["name"]), line(&tool["use"]));
                out!("{how}\t{name}\t{}", line(&tool["description"]));
            }
        }
        "check" => told(&post(&format!("{}/check", mine()?), json!({}))?),
        "on" | "off" => {
            post(&mine()?, json!({ "on": ask.what == "on" }))?;
            println!("done");
        }
        "remove" => {
            client.ask("DELETE", &mine()?, &Value::Null)?;
            println!("removed");
        }
        "secret" => {
            let name = needed(Some(&ask.secret), "its name with --secret")?;
            let secret = crate::keys::ask_for(name)?;
            let input = json!({ "name": name, "secret": secret });
            post(&format!("{}/secret", mine()?), input)?;
            println!("saved");
        }
        _ => {
            let tool = needed(Some(&ask.tool), "the name of the tool with --tool")?;
            let path = format!("{}/tools", mine()?);
            // Another program must not open tools to the agent.
            let question = format!("Let the agent use {} ({})?", exact(tool), ask.how);
            if ask.how != "off" && !person_says_yes(&question)? {
                return Ok(());
            }
            post(&path, json!({ "tool": tool, "use": ask.how }))?;
            println!("done");
        }
    }
    Ok(())
}

#[derive(Args, Debug)]
#[group(skip)]
pub struct Skills {
    /// `list` them; `add` those of a folder or ZIP file on the server, or of a git address.
    /// By their number: `show`, `on`, `off`, `remove`, `accept` its files as they are now
    #[arg(value_parser = ["list", "add", "show", "on", "off", "remove", "accept"],
        default_value = "list", verbatim_doc_comment)]
    what: String,
    value: Option<String>,
    /// With `add`, if there are several: which one
    #[arg(long)]
    name: Vec<String>,
}

/// A place that was typed as it is seen from the folder of the terminal.
fn as_seen_here(place: &mut Option<String>) {
    let real = place.as_ref().filter(|p| !p.starts_with('/'));
    if let Some(real) = real.and_then(|p| std::fs::canonicalize(p).ok()) {
        *place = Some(real.display().to_string());
    }
}

impl Skills {
    /// For a server on this computer.
    pub fn from_here(&mut self) {
        if self.what == "add" {
            as_seen_here(&mut self.value);
        }
    }
}

impl Packs {
    /// For a server on this computer.
    pub fn from_here(&mut self) {
        if matches!(self.what.as_str(), "add" | "check") {
            as_seen_here(&mut self.value);
        }
    }
}

pub fn skills(ask: &Skills, client: &Client) -> Result<()> {
    let value = ask.value.as_deref();
    let mine = || Ok::<_, CortexError>(format!("/api/skills/{}", number(value)?));
    match ask.what.as_str() {
        "list" => {
            let found = client.ask("GET", "/api/skills", &Value::Null)?;
            for one in rows(&found, "skills") {
                let state = match (one["on"] == true, one["changed"] == true) {
                    (_, true) => "changed: not used until `accept`",
                    (true, _) => "on",
                    (false, _) => "off",
                };
                let (name, about) = (line(&one["name"]), line(&one["about"]));
                out!("{}\t{state}\t{name}\t{about}", one["id"]);
                if one["careful"] == true {
                    out!("    something in it reads like an order to go around you");
                }
            }
        }
        "add" => {
            let place = needed(value, "a folder, a ZIP file or an address")?;
            let mut input = json!({ "place": place });
            if !ask.name.is_empty() {
                input["names"] = json!(ask.name);
            }
            let found = client.ask("POST", "/api/skills", &input)?;
            if found["added"] != 0 {
                println!("added: {}", found["added"]);
                return Ok(());
            }
            println!("There are several. Choose with --name:");
            for one in rows(&found, "found") {
                out!("{}\t{}", line(&one["name"]), line(&one["about"]));
            }
        }
        "show" => {
            let one = client.ask("GET", &mine()?, &Value::Null)?;
            out!("{}", exact(one["text"].as_str().unwrap_or_default()));
        }
        "remove" => {
            client.ask("DELETE", &mine()?, &Value::Null)?;
            println!("removed");
        }
        "accept" => {
            // What changed the files must not also say that this is right.
            if person_says_yes("Did you read what is in it now, and is it right?")? {
                client.ask("POST", &mine()?, &json!({ "accept": true }))?;
                println!("done");
            }
        }
        on => {
            client.ask("POST", &mine()?, &json!({ "on": on == "on" }))?;
            println!("done");
        }
    }
    Ok(())
}

#[derive(Args, Debug)]
#[group(skip)]
pub struct Health {
    /// `list` the newest value of each measure; `find` WORDS in all of it.
    /// `sources` lists where it comes from, `file` reads a FILE of the server,
    /// `connect` an ADDRESS that speaks FHIR (asks for the token).
    /// By their number: read a source `again`, `remove` it.
    /// `open` it to the agent or `close` it
    #[arg(value_parser = ["list", "find", "sources", "file", "connect", "again", "remove", "open", "close"],
        default_value = "list", verbatim_doc_comment)]
    what: String,
    value: Option<String>,
    /// With `connect`: how it is called here
    #[arg(long, default_value = "")]
    name: String,
    /// With `connect`: the number of the patient, if it is wanted
    #[arg(long, default_value = "")]
    patient: String,
}

/// The value with its unit, and whether the source calls it usual.
fn amount(one: &Value) -> String {
    let Some(value) = one["value"].as_f64() else {
        return String::new();
    };
    let out = one["low"].as_f64().is_some_and(|low| value < low)
        || one["high"].as_f64().is_some_and(|high| value > high);
    let note = if out { " (outside of the usual)" } else { "" };
    format!("{value} {}{note}", line(&one["unit"]))
}

pub fn health(ask: &Health, client: &Client) -> Result<()> {
    let value = ask.value.as_deref();
    let zone = TimeZone::system();
    let mine = || Ok::<_, CortexError>(format!("/api/medical/sources/{}", number(value)?));
    let reading = "it is being read; `health sources` says how it went";
    match ask.what.as_str() {
        "list" => {
            let found = client.ask("GET", "/api/medical/measures", &Value::Null)?;
            for one in rows(&found, "measures") {
                let (at, title) = (clock(&one["at"], &zone), line(&one["title"]));
                out!("{at}\t{title}\t{}", amount(one));
            }
        }
        "find" => {
            let input = json!({ "search": needed(value, "what to look for")? });
            let found = client.ask("POST", "/api/medical/records", &input)?;
            for one in rows(&found, "records") {
                let (at, title) = (clock(&one["at"], &zone), line(&one["title"]));
                let (kind, text) = (line(&one["kind"]), line(&one["text"]));
                let text: String = text.chars().take(300).collect();
                out!("{at}\t{kind}\t{title}\t{}{text}", amount(one));
            }
        }
        "sources" => {
            let found = client.ask("GET", "/api/medical", &Value::Null)?;
            for one in rows(&found, "sources") {
                let (state, name) = (line(&one["state"]), line(&one["name"]));
                out!("{}\t{state}\t{name}\t{} entries", one["id"], one["count"]);
                if one["problem"] != "" {
                    out!("    problem: {}", line(&one["problem"]));
                }
            }
            let open = match found["open"] == true {
                true => "open to the agent",
                false => "closed to the agent",
            };
            out!("{open}");
        }
        "file" => {
            let path = Path::new(needed(value, "a file of the server")?);
            let input = json!({ "path": path });
            client.ask("POST", "/api/medical/file", &input)?;
            println!("{reading}");
        }
        "connect" => {
            let address = needed(value, "the address")?;
            let token = crate::keys::ask_for("Token")?;
            let input = json!({
                "name": ask.name, "address": address, "token": token, "patient": ask.patient,
            });
            client.ask("POST", "/api/medical/server", &input)?;
            println!("{reading}");
        }
        "again" => {
            client.ask("POST", &mine()?, &json!({}))?;
            println!("{reading}");
        }
        "remove" => {
            client.ask("DELETE", &mine()?, &Value::Null)?;
            println!("removed");
        }
        open => {
            let open = open == "open";
            let question = "What the agent reads goes to the provider of the model. Open it?";
            if open && !person_says_yes(question)? {
                return Ok(());
            }
            client.ask("POST", "/api/medical/open", &json!({ "open": open }))?;
            println!("done");
        }
    }
    Ok(())
}

/// The files that `pack new` writes.
const EXAMPLE: [(&str, &str); 4] = [
    (
        "cortex-pack.toml",
        include_str!("../pack-example/cortex-pack.toml"),
    ),
    ("countdown.py", include_str!("../pack-example/countdown.py")),
    ("dates.json", include_str!("../pack-example/dates.json")),
    (
        "skills/countdown/SKILL.md",
        include_str!("../pack-example/skills/countdown/SKILL.md"),
    ),
];

#[derive(Args, Debug)]
#[group(skip)]
pub struct Packs {
    /// `list` them; `check` what is in a folder or ZIP file on the server or at a git address;
    /// `add` it, after showing the same. `new` writes an example into a new FOLDER here.
    /// By their number: `open` a screen, `remove` it with all that it brought
    #[arg(value_parser = ["list", "check", "add", "new", "open", "remove"],
        default_value = "list", verbatim_doc_comment)]
    what: String,
    value: Option<String>,
    /// With `open`: which screen, and values as NAME=VALUE for its fields
    values: Vec<String>,
}

fn write_example(folder: &Path) -> Result<()> {
    std::fs::create_dir(folder)?;
    for (name, text) in EXAMPLE {
        let path = folder.join(name);
        std::fs::create_dir_all(path.parent().unwrap_or(folder))?;
        std::fs::write(path, text)?;
    }
    println!(
        "wrote an example; begin with {}",
        folder.join(EXAMPLE[0].0).display()
    );
    Ok(())
}

/// In plain words what a pack would do.
fn say_pack(shown: &Value) -> Result<()> {
    let content = &shown["content"];
    out!(
        "{} {}: {}",
        line(&content["name"]),
        line(&content["version"]),
        line(&content["about"])
    );
    for tool in rows(content, "tool") {
        let place = if tool["url"] == "" { "command" } else { "url" };
        let network = match (tool["network"] == true, place) {
            (_, "url") => "it lies on another computer",
            (true, _) => "it may use the internet",
            (false, _) => "it cannot use the internet",
        };
        out!("  runs a program, {network}: {}", line(&tool[place]));
        let secrets = tool["secrets"].as_array().into_iter().flatten().map(line);
        let secrets: Vec<String> = secrets.collect();
        if !secrets.is_empty() {
            out!("    wants a key: {}", secrets.join(", "));
        }
    }
    for job in rows(content, "job") {
        out!(
            "  gives the agent a job, {}: {}",
            job["when"],
            line(&job["title"])
        );
        out!("    {}", exact(job["text"].as_str().unwrap_or_default()));
    }
    for feed in rows(content, "feed") {
        let reads = if feed["reads"] == true {
            ", which the model reads"
        } else {
            ""
        };
        out!("  follows{reads}: {}", line(&feed["address"]));
    }
    for skill in rows(shown, "skills") {
        out!(
            "  teaches the agent: {}, {}",
            line(&skill["name"]),
            line(&skill["about"])
        );
    }
    for screen in rows(content, "screen") {
        out!("  adds a screen: {}", line(&screen["title"]));
    }
    out!(
        "  files: {}",
        rows(shown, "files")
            .map(line)
            .collect::<Vec<_>>()
            .join(", ")
    );
    if shown["careful"] == true {
        out!("  CAREFUL: something in it reads like an order to go around you");
    }
    Ok(())
}

/// `client` is only asked for where the server is needed.
pub fn packs<E: From<CortexError>>(
    ask: &Packs,
    client: impl FnOnce() -> std::result::Result<Client, E>,
) -> std::result::Result<(), E> {
    if ask.what == "new" {
        let folder = needed(ask.value.as_deref(), "a new folder")?;
        return Ok(write_example(Path::new(folder))?);
    }
    Ok(packs_there(ask, &client()?)?)
}

fn packs_there(ask: &Packs, client: &Client) -> Result<()> {
    let value = ask.value.as_deref();
    let post = |path: &str, input: Value| client.ask("POST", path, &input);
    match ask.what.as_str() {
        "list" => {
            let found = client.ask("GET", "/api/packs", &Value::Null)?;
            for one in rows(&found, "packs") {
                let content = &one["content"];
                let (name, about) = (line(&content["name"]), line(&content["about"]));
                out!(
                    "{}\t{name}\t{}\t{about}",
                    one["id"],
                    line(&content["version"])
                );
                if one["changed"] == true {
                    out!("    its files changed; its programs do not run until you add it again");
                }
                for (at, screen) in rows(content, "screen").enumerate() {
                    out!("    screen {}: {}", at + 1, line(&screen["title"]));
                }
            }
        }
        "open" => {
            let id = number(value)?;
            let (screen, given) = match ask.values.split_first() {
                Some((first, rest)) if !first.contains('=') => (number(Some(first))?, rest),
                _ => (1, &ask.values[..]),
            };
            let mut input = json!({});
            for one in given {
                let (name, value) = one
                    .split_once('=')
                    .ok_or_else(|| CortexError::invalid("write the values as NAME=VALUE"))?;
                input[name] = json!(value);
            }
            let path = format!("/api/packs/{id}/screens/{}", screen - 1);
            let shown = post(&path, json!({ "input": input }))?;
            if shown["table"].is_null() {
                out!("{}", exact(shown["text"].as_str().unwrap_or_default()));
                return Ok(());
            }
            let titles = std::iter::once(&shown["table"]["columns"]);
            for row in titles.chain(rows(&shown["table"], "rows")) {
                let cells = row.as_array().into_iter().flatten().map(line);
                out!("{}", cells.collect::<Vec<_>>().join("\t"));
            }
        }
        "remove" => {
            if person_says_yes("Remove it with its programs, their keys, its jobs and feeds?")? {
                client.ask(
                    "DELETE",
                    &format!("/api/packs/{}", number(value)?),
                    &Value::Null,
                )?;
                println!("removed");
            }
        }
        what => {
            let place = needed(value, "a folder, a ZIP file or an address")?;
            let shown = post("/api/packs", json!({ "place": place }))?;
            say_pack(&shown)?;
            if what == "check" {
                println!("nothing is wrong with it");
                return Ok(());
            }
            let question = if shown["replaces"] == true {
                "Put it in the place of the one with this name?"
            } else {
                "Add it?"
            };
            if person_says_yes(question)? {
                let input = json!({ "place": place, "mark": shown["mark"] });
                post("/api/packs", input)?;
                println!("added");
            }
        }
    }
    Ok(())
}
