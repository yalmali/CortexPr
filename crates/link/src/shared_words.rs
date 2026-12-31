//! Shared projects and their people from a terminal. The words are the same in
//! `cortex-server` and in `cortex server`.

use std::io::{BufRead, ErrorKind, IsTerminal, Write};
use std::path::{Path, PathBuf};

use clap::Args;
use cortex_core::{CortexError, Result};
use serde_json::{Value, json};

use crate::agent::exact;
use crate::client::{Client, plain};
use crate::shared::{
    Copy, Reach, Send, get, project_id, share, step, tell_change, tell_state, who,
};

const WORDS: [&str; 22] = [
    "list", "share", "get", "state", "update", "send", "show", "accept", "refuse", "undo",
    "withdraw", "add", "take", "done", "open", "drop", "propose", "decide", "say", "rules", "role",
    "remove",
];

/// `println!`, but the end of a program that reads it, as `head`, is no error.
macro_rules! out {
    ($($text:tt)*) => {
        match writeln!(std::io::stdout(), $($text)*) {
            Err(e) if e.kind() == ErrorKind::BrokenPipe => return Ok(()),
            done => done?,
        }
    };
}

#[derive(Args, Debug)]
#[group(skip)] // The command around it has a group of the same name.
pub struct Project {
    /// `list` them; `share` this git repository under a NAME; `get` a copy of NAME.
    /// In a copy: `state`, `update` it, `send` your commits with a TITLE.
    /// Changes by their number: `show`, `accept`, `refuse` (with a reason), `undo`, `withdraw`.
    /// Work: `add` a TITLE; `take`, `done`, `open` or `drop` a number.
    /// Also `propose` a decision, `decide` a number yes, no or over, and `say` something.
    /// For the owner: `rules`, the `role` of a PERSON (member, viewer or none), `remove` NAME
    #[arg(value_parser = WORDS, default_value = "list", verbatim_doc_comment)]
    what: String,
    value: Vec<String>,
    /// The project, when this folder is no copy of it
    #[arg(long)]
    project: Option<String>,
    /// With `get`: the new folder [default: the name of the project]
    #[arg(long)]
    into: Option<PathBuf>,
    /// With `send` and `share`: also what is not committed yet
    #[arg(long)]
    all: bool,
    /// With `send`: although something looks like a password or a key
    #[arg(long)]
    anyway: bool,
    /// With `send`: the number of the work that this finishes
    #[arg(long)]
    work: Option<i64>,
    /// With `add` and `take`: files or folders that this is about; can be repeated
    #[arg(long = "path")]
    paths: Vec<String>,
    /// With `add`: how one sees that it is done
    #[arg(long, default_value = "")]
    done_when: String,
    /// With `take`: although somebody else is at it
    #[arg(long)]
    over: bool,
    /// With `rules`: who accepts a change: the owner, somebody other than its sender, or nobody if the check passes
    #[arg(long, value_parser = ["owner", "other", "check"])]
    rule: Option<String>,
    /// With `rules`: the command that tries each change; "" for none
    #[arg(long)]
    check: Option<String>,
    /// With `rules`: minutes until the check is stopped
    #[arg(long)]
    minutes: Option<u64>,
    /// With `rules`: whether the check may use the network
    #[arg(long)]
    network: Option<bool>,
    /// With `rules`: a folder of the server that the check may read, like a compiler; can be repeated
    #[arg(long = "read")]
    reads: Option<Vec<String>>,
}

#[derive(Args, Debug)]
#[group(skip)] // The command around it has a group of the same name.
pub struct People {
    /// `list` them, `invite` a NAME, make a new `code` for another computer of a person, or `remove` a person
    #[arg(value_parser = ["list", "invite", "code", "remove"], default_value = "list")]
    what: String,
    name: Option<String>,
    /// With `invite`: the shared project
    #[arg(long)]
    project: Option<String>,
    /// With `invite`: only looks and says something
    #[arg(long)]
    viewer: bool,
    /// Name or number of the server for the code, if the other computer reaches it another way
    #[arg(long)]
    address: Option<String>,
}

/// Another program at the other end of a pipe is not a person.
pub fn person_is_there() -> Result<()> {
    if std::io::stdin().is_terminal() && std::io::stderr().is_terminal() {
        return Ok(());
    }
    Err(CortexError::Security(
        "a person has to decide this, in a terminal or on the page".into(),
    ))
}

pub fn person_says_yes(question: &str) -> Result<bool> {
    person_is_there()?;
    eprint!("{question} y = yes, n = no: ");
    std::io::stderr().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(matches!(
        line.trim().to_lowercase().as_str(),
        "y" | "yes" | "e" | "evet"
    ))
}

fn find_copy(ask: &Project, server: &str, reach: &dyn Reach) -> Result<Copy> {
    let here = Path::new(".");
    let Some(name) = &ask.project else {
        return Copy::find(here, reach);
    };
    let client = reach.client(server)?;
    let id = project_id(&client, name)?;
    Ok(Copy {
        folder: here.to_path_buf(),
        client,
        id,
    })
}

/// `server` is the name of the server; empty for the only one.
pub fn project(ask: &Project, server: &str, reach: &dyn Reach) -> Result<()> {
    let words = ask.value.join(" ");
    let number = || -> Result<i64> {
        let number = ask.value.first().and_then(|n| n.parse().ok());
        number.ok_or_else(|| CortexError::invalid("give its number, as `project state` shows it"))
    };
    let send = Send {
        title: words.clone(),
        work: ask.work,
        all: ask.all,
        anyway: ask.anyway,
        patience: None,
    };
    match ask.what.as_str() {
        "list" => {
            let list = reach
                .client(server)?
                .ask("GET", "/api/projects", &Value::Null)?;
            if let Some(problem) = list["problem"].as_str() {
                eprintln!("{}", crate::client::reason(&json!({ "error": problem })));
            }
            for p in list["projects"].as_array().into_iter().flatten() {
                let text = |name: &str| plain(p[name].as_str().unwrap_or_default());
                let waits = match p["waiting"].as_u64() {
                    Some(n @ 1..) => format!("\t{n} waiting for you"),
                    _ => String::new(),
                };
                out!("{}\t{}\t{}{waits}", p["id"], text("role"), text("name"));
            }
            return Ok(());
        }
        "share" => {
            let first = Send {
                title: String::new(),
                ..send
            };
            let told = share(
                reach.client(server)?,
                server,
                Path::new("."),
                &words,
                &first,
            )?;
            out!(
                "{told}\nInvite others on the page, or with: people invite NAME --project PROJECT"
            );
            return Ok(());
        }
        "get" => {
            let into = ask
                .into
                .clone()
                .unwrap_or_else(|| PathBuf::from(words.trim()));
            let folder = get(reach.client(server)?, server, words.trim(), &into)?;
            out!("{}", folder.display());
            return Ok(());
        }
        _ => {}
    }
    let copy = find_copy(ask, server, reach)?;
    match ask.what.as_str() {
        "state" => out!("{}", tell_state(&copy.state()?)),
        "update" => out!("{}", copy.update()?),
        "send" => out!("{}", copy.send(&send)?),
        "show" => show(&copy, number()?)?,
        "accept" | "refuse" => {
            let id = number()?;
            let accept = ask.what == "accept";
            if accept {
                show(&copy, id)?;
            }
            let question = if accept {
                "Accept this change?"
            } else {
                "Refuse this change?"
            };
            if person_says_yes(question)? {
                let why = ask.value.get(1..).unwrap_or_default().join(" ");
                let input = json!({ "accept": accept, "why": why });
                copy.ask("POST", &format!("/changes/{id}/answer"), &input)?;
                out!("{}", tell_change(&copy.follow(id, None)?));
            }
        }
        "undo" => {
            let id = number()?;
            if person_says_yes(&format!("Take change {id} out of the project again?"))? {
                let made = copy.ask("POST", &format!("/changes/{id}/undo"), &json!({}))?;
                let made = made["id"].as_i64().unwrap_or_default();
                out!("{}", tell_change(&copy.follow(made, None)?));
            }
        }
        "withdraw" => {
            copy.ask("DELETE", &format!("/changes/{}", number()?), &json!({}))?;
        }
        "decide" => decide(&copy, number()?, ask.value.get(1).map_or("", |v| v))?,
        "rules" => rules(&copy, ask)?,
        "role" => role(&copy, ask)?,
        "remove" => {
            let name = copy.state()?["project"]["name"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            if words != name {
                return Err(CortexError::invalid("give the whole name of the project"));
            }
            let question = format!(
                "Delete {} from the server, with its history, lists and decisions? This cannot be \
                 undone. Copies on computers stay.",
                plain(&name)
            );
            if person_says_yes(&question)? {
                copy.ask("DELETE", "", &json!({ "name": name }))?;
            }
        }
        what => {
            let more = json!({
                "paths": (!ask.paths.is_empty()).then_some(&ask.paths),
                "over": ask.over, "doneWhen": ask.done_when,
            });
            let (id, text) = if matches!(what, "take" | "done" | "open" | "drop") {
                let rest = ask.value.get(1..).unwrap_or_default().join(" ");
                (Some(number()?), rest)
            } else {
                (ask.work, words)
            };
            out!("{}", step(&copy, what, id, &text, &more)?);
        }
    }
    Ok(())
}

fn show(copy: &Copy, id: i64) -> Result<()> {
    let change = copy.ask("GET", &format!("/changes/{id}"), &Value::Null)?;
    let title = exact(change["title"].as_str().unwrap_or_default());
    out!("{title}, by {}", who(&change["who"]));
    out!("{}", tell_change(&change));
    out!("{}", exact(change["diff"].as_str().unwrap_or_default()));
    if change["whole"] == false {
        out!("(only the beginning is shown)");
    }
    Ok(())
}

fn decide(copy: &Copy, id: i64, answer: &str) -> Result<()> {
    let state = match answer {
        "yes" => "accepted",
        "no" => "refused",
        "over" => "over",
        _ => {
            return Err(CortexError::invalid(
                "give the number and then yes, no or over",
            ));
        }
    };
    let all = copy.state()?;
    let mut all = all["decisions"].as_array().into_iter().flatten();
    let found = all.find(|d| d["id"] == id);
    let found = found.ok_or_else(|| CortexError::NotFound("no such decision".into()))?;
    let text = |name: &str| exact(found[name].as_str().unwrap_or_default());
    out!(
        "{} (by {})\n{}",
        text("title"),
        who(&found["who"]),
        text("text")
    );
    if person_says_yes(&format!("Decide: {answer}?"))? {
        copy.ask(
            "POST",
            &format!("/decisions/{id}"),
            &json!({ "state": state }),
        )?;
    }
    Ok(())
}

fn rules(copy: &Copy, ask: &Project) -> Result<()> {
    let changes = ask.rule.is_some()
        || ask.check.is_some()
        || ask.minutes.is_some()
        || ask.network.is_some()
        || ask.reads.is_some();
    if changes {
        if !person_says_yes("Change how changes come into this project?")? {
            return Ok(());
        }
        let input = json!({ "rule": ask.rule, "check": {
            "script": ask.check, "minutes": ask.minutes, "network": ask.network, "reads": ask.reads,
        } });
        let done = copy.ask("POST", "/rules", &input)?;
        if let Some(problem) = done["problem"].as_str() {
            eprintln!(
                "The system of the server cannot shut the check in, so each change will fail: {}",
                plain(problem)
            );
        }
    }
    let project = copy.state()?["project"].clone();
    let check = &project["check"];
    out!(
        "rule: {}",
        plain(project["rule"].as_str().unwrap_or_default())
    );
    out!(
        "check: {}",
        plain(check["script"].as_str().unwrap_or_default())
    );
    out!(
        "minutes: {}, network: {}, reads: {}",
        check["minutes"],
        check["network"],
        check["reads"]
    );
    Ok(())
}

fn person_id(client: &Client, name: &str) -> Result<i64> {
    let list = client.ask("GET", "/api/people", &Value::Null)?;
    let mut people = list["people"].as_array().into_iter().flatten();
    let number: Option<i64> = name.parse().ok();
    let found =
        people.find(|p| p["name"] == name || number.is_some() && p["id"].as_i64() == number);
    let id = found.and_then(|p| p["id"].as_i64());
    id.ok_or_else(|| CortexError::NotFound(format!("nobody here is called {name}")))
}

fn role(copy: &Copy, ask: &Project) -> Result<()> {
    let (Some(name), Some(role)) = (ask.value.first(), ask.value.get(1)) else {
        return Err(CortexError::invalid(
            "give the person and then member, viewer or none",
        ));
    };
    if !matches!(role.as_str(), "member" | "viewer" | "none") {
        return Err(CortexError::invalid("a role is member, viewer or none"));
    }
    let input = json!({ "person": person_id(&copy.client, name)?, "role": role });
    copy.ask("POST", "/seats", &input)?;
    Ok(())
}

pub fn people(ask: &People, client: &Client) -> Result<()> {
    let name = || {
        let name = ask.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
        name.ok_or_else(|| CortexError::invalid("give the name of the person"))
    };
    let tell_code = |made: &Value| -> Result<()> {
        out!("{}", made["code"].as_str().unwrap_or_default());
        eprintln!(
            "Give this code to {} and to nobody else. It connects one computer within 48 hours:\n  \
             cortex server connect CODE",
            plain(name()?)
        );
        Ok(())
    };
    match ask.what.as_str() {
        "invite" => {
            let project = ask
                .project
                .as_deref()
                .map(|p| project_id(client, p))
                .transpose()?;
            let made = client.ask(
                "POST",
                "/api/people",
                &json!({
                    "name": name()?, "project": project, "address": ask.address,
                    "role": if ask.viewer { "viewer" } else { "member" },
                }),
            )?;
            tell_code(&made)
        }
        "code" => {
            let path = format!("/api/people/{}/code", person_id(client, name()?)?);
            tell_code(&client.ask("POST", &path, &json!({ "address": ask.address }))?)
        }
        "remove" => {
            let id = person_id(client, name()?)?;
            let question = format!(
                "Remove {}? Every computer of this person is signed out at once.",
                plain(name()?)
            );
            if person_says_yes(&question)? {
                client.ask("DELETE", &format!("/api/people/{id}"), &json!({}))?;
            }
            Ok(())
        }
        _ => {
            let list = client.ask("GET", "/api/people", &Value::Null)?;
            for p in list["people"].as_array().into_iter().flatten() {
                let seats = p["seats"].as_array().into_iter().flatten();
                let seats: Vec<String> = seats
                    .map(|s| {
                        let text = |name: &str| plain(s[name].as_str().unwrap_or_default());
                        format!("{} ({})", text("name"), text("role"))
                    })
                    .collect();
                let name = plain(p["name"].as_str().unwrap_or_default());
                let joined = if p["devices"] == 0 {
                    "\thas not joined yet"
                } else {
                    ""
                };
                out!("{}\t{name}\t{}{joined}", p["id"], seats.join(", "));
            }
            Ok(())
        }
    }
}
