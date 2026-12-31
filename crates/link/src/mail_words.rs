//! The mail of the server from a terminal. The words are the same in
//! `cortex-server` and in `cortex server`.

use std::io::Read;

use clap::Args;
use cortex_core::{CortexError, Result};
use jiff::tz::TimeZone;
use serde_json::{Value, json};

use crate::agent::exact;
use crate::client::Client;
use crate::daily::{clock, line, needed, number, rows};
use crate::shared_words::person_says_yes;

const WORDS: [&str; 15] = [
    "list", "show", "read", "boxes", "add", "password", "open", "close", "check", "remove",
    "drafts", "draft", "write", "send", "delete",
];

#[derive(Args, Debug)]
#[group(skip)] // The command around it has a group of the same name.
pub struct Mail {
    /// `list` the messages; `show` one, or let the model `read` it, by its number.
    /// Mailboxes: `boxes` lists them, `add` an ADDRESS (asks for the app password).
    /// By their number: `check`, a new `password`, `open` or `close` to the model, `remove`.
    /// Drafts: `drafts` lists them, `write` one to ADDRESSES (the text comes from the input);
    /// by their number: show a `draft`, `send` it, `delete` it
    #[arg(value_parser = WORDS, default_value = "list", verbatim_doc_comment)]
    what: String,
    value: Option<String>,
    /// Only messages with these words
    #[arg(long, default_value = "")]
    search: String,
    /// With `write`: the title
    #[arg(long, default_value = "")]
    subject: String,
    /// With `write`: more addresses
    #[arg(long, default_value = "")]
    cc: String,
    /// With `write`: the number of the message that this answers
    #[arg(long)]
    answers: Option<i64>,
    /// With `write`: the number of the mailbox [default: the first]
    #[arg(long)]
    from: Option<i64>,
    /// With `add`, if it is not found: imap.example.com:993
    #[arg(long, default_value = "")]
    imap: String,
    /// The same for sending: smtp.example.com:465
    #[arg(long, default_value = "")]
    smtp: String,
    /// With `add`: the name to sign in with, if it is not the address
    #[arg(long, default_value = "")]
    user: String,
}

/// `println!`, but the end of a program that reads it, as `head`, is no error.
macro_rules! out {
    ($($text:tt)*) => {
        match std::io::Write::write_fmt(&mut std::io::stdout(), format_args!("{}\n", format_args!($($text)*))) {
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => return Ok(()),
            done => done?,
        }
    };
}

fn told(draft: &Value) -> String {
    let word = |name: &str| line(&draft[name]);
    let mut text = format!(
        "From: {}\nTo: {}\nTitle: {}\n",
        word("from"),
        word("to"),
        word("subject")
    );
    if !word("cc").is_empty() {
        text.push_str(&format!("Copy to: {}\n", word("cc")));
    }
    let body = exact(draft["text"].as_str().unwrap_or_default());
    format!("{text}\n{body}")
}

pub fn mail(ask: &Mail, client: &Client) -> Result<()> {
    let value = ask.value.as_deref();
    let post = |path: &str, input: Value| client.ask("POST", path, &input);
    let source = || Ok::<_, CortexError>(format!("/api/sources/{}", number(value)?));
    match ask.what.as_str() {
        "list" => {
            let input = json!({ "kind": "mail", "search": ask.search });
            return list(&post("/api/items", input)?);
        }
        "show" => client.show_item(number(value)?)?,
        "read" => {
            let path = format!("/api/items/{}/read", number(value)?);
            post(&path, json!({}))?;
            println!("the model will read it");
        }
        "boxes" => {
            let found = client.ask("GET", "/api/mail", &Value::Null)?;
            for one in rows(&found, "mailboxes") {
                let reads = match one["reads"] == true {
                    true => "open to the model",
                    false => "closed to the model",
                };
                let worked = clock(&one["okAt"], &TimeZone::system());
                let (title, state) = (line(&one["title"]), line(&one["state"]));
                out!(
                    "{}\t{state}\tlast read {worked}\t{title}\t{reads}",
                    one["id"]
                );
                if one["problem"] != "" {
                    out!("    problem: {}", line(&one["problem"]));
                }
            }
        }
        "add" => {
            let address = needed(value, "the mail address")?;
            let input = json!({
                "address": address, "password": crate::keys::ask_for("App password")?, "imap": ask.imap,
                "smtp": ask.smtp, "user": ask.user, "reads": false,
            });
            let made = post("/api/mail", input)?;
            println!(
                "connected: {}; the model reads it only after `mail open {0}`",
                made["id"]
            );
        }
        "password" => {
            let path = format!("/api/mail/{}/password", number(value)?);
            post(
                &path,
                json!({ "password": crate::keys::ask_for("App password")? }),
            )?;
            println!("saved");
        }
        "open" | "close" => {
            let reads = ask.what == "open";
            let question = "New messages go to the provider of the model from then on. Open it?";
            if reads && !person_says_yes(question)? {
                return Ok(());
            }
            post(&source()?, json!({ "reads": reads }))?;
            println!("done");
        }
        "check" => {
            let found = post(&format!("{}/check", source()?), json!({}))?;
            println!("{} {}", line(&found["state"]), line(&found["problem"]));
        }
        "remove" => {
            client.ask("DELETE", &source()?, &Value::Null)?;
            println!("removed here; nothing changed at the provider");
        }
        "drafts" => {
            let found = client.ask("GET", "/api/mail", &Value::Null)?;
            for one in rows(&found, "drafts") {
                let word = |name: &str| line(&one[name]);
                let by = match one["byAgent"] == true {
                    true => "\tby the agent",
                    false => "",
                };
                out!(
                    "{}\t{}\t{}\t{}{by}",
                    one["id"],
                    word("state"),
                    word("to"),
                    word("subject")
                );
            }
        }
        "draft" => {
            let path = format!("/api/drafts/{}", number(value)?);
            out!("{}", told(&client.ask("GET", &path, &Value::Null)?));
        }
        "write" => {
            let to = needed(value, "the addresses")?;
            let found = client.ask("GET", "/api/mail", &Value::Null)?;
            let first = rows(&found, "mailboxes").next().map(|b| b["id"].clone());
            let from = ask.from.map(Value::from).or(first);
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text)?;
            let input = json!({
                "source": from, "to": to, "cc": ask.cc, "subject": ask.subject,
                "text": text.trim_end(), "answers": ask.answers,
            });
            let made = post("/api/drafts", input)?;
            println!("written, not sent: `mail send {}` sends it", made["id"]);
        }
        "send" => {
            let id = number(value)?;
            let draft = client.ask("GET", &format!("/api/drafts/{id}"), &Value::Null)?;
            eprintln!("{}\n", told(&draft));
            let again = draft["state"] == "unknown";
            if again {
                eprintln!("(it may have gone out already)");
            }
            // An agent at this terminal must not send in the name of the owner.
            if !person_says_yes("Send this?")? {
                return Ok(());
            }
            post(&format!("/api/drafts/{id}/send"), json!({ "again": again }))?;
            println!("sent");
        }
        _ => {
            let path = format!("/api/drafts/{}", number(value)?);
            client.ask("DELETE", &path, &Value::Null)?;
            println!("deleted");
        }
    }
    Ok(())
}

fn list(found: &Value) -> Result<()> {
    for item in rows(found, "items") {
        let new = if item["seen"] == true { ' ' } else { '*' };
        let at = match &item["publishedAt"] {
            Value::Null => &item["foundAt"],
            at => at,
        };
        let at = clock(at, &TimeZone::system());
        let (author, title) = (line(&item["author"]), line(&item["title"]));
        out!("{new} {}\t{at}\t{author}\t{title}", item["id"]);
        if item["noteState"] == "done" {
            out!("    {}", line(&item["note"]["summary"]));
        }
    }
    Ok(())
}
