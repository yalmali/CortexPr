//! The agent of the server from a terminal: what it does, and the decisions of
//! the owner about it.

use std::io::{BufRead, ErrorKind, IsTerminal, Write};

use cortex_core::{CortexError, Result};
use serde_json::{Value, json};

use crate::client::{Client, plain};

/// What `agent` can be asked for.
pub const WORDS: [&str; 10] = [
    "ask", "list", "show", "allow", "deny", "undo", "keep", "stop", "resume", "status",
];

/// Marks that turn or hide a part of a text would make a command look like
/// another one.
pub(crate) fn exact(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            let hides = matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}');
            if hides || (c.is_control() && c != '\n' && c != '\t') {
                c.escape_unicode().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect()
}

/// An action as the owner has to see it before a decision.
pub(crate) fn whole(action: &Value) -> String {
    let input = &action["input"];
    let text = |name: &str| input[name].as_str().map(exact);
    let mut lines = Vec::new();
    if let Some(reason) = text("reason") {
        lines.push(format!("its reason: {reason}"));
    }
    if action["admin"] == true {
        lines.push("WITH ADMINISTRATOR RIGHTS".into());
    }
    for (name, title) in [
        ("command", "command"),
        ("path", "file"),
        ("content", "new content"),
        ("old", "this text"),
        ("new", "becomes this one"),
    ] {
        if let Some(text) = text(name) {
            let gap = if text.contains('\n') { "\n" } else { " " };
            lines.push(format!("{title}:{gap}{text}"));
        }
    }
    // The values of the news, calendar and job tools, whatever they are called.
    let known = [
        "reason", "command", "path", "content", "old", "new", "network",
    ];
    for (name, value) in input.as_object().into_iter().flatten() {
        if !known.contains(&name.as_str()) {
            let text = value
                .as_str()
                .map_or_else(|| exact(&value.to_string()), exact);
            lines.push(format!("{}: {text}", exact(name)));
        }
    }
    lines.join("\n")
}

fn title(action: &Value) -> &'static str {
    match action["tool"].as_str().unwrap_or_default() {
        "look" => "looks",
        "run" => "runs a command",
        "write_file" => "writes a file",
        "give_file" => "gives a file",
        "machine" => "looks at services or ports",
        "news" => "reads the news",
        "calendar" => "looks at the calendar",
        "plan_event" => "changes the calendar",
        "plan_job" => "proposes a job",
        "add_feed" => "proposes a connection",
        "mail" => "reads the mail",
        "write_mail" => "writes a draft",
        "connection" => "uses a connected program",
        "skill" => "reads a skill",
        "health" => "looks at the health data",
        _ => "does something",
    }
}

/// A line for a list: what it did, on one line.
fn short(action: &Value) -> String {
    let input = &action["input"];
    let names = ["command", "path", "title", "address", "search"];
    let what = names.iter().find_map(|name| input[*name].as_str());
    let what = exact(what.unwrap_or_default()).replace('\n', "; ");
    let cut: String = what.chars().take(100).collect();
    let more = if cut.len() < what.len() { "…" } else { "" };
    format!("{}: {cut}{more}", title(action))
}

impl Client {
    fn action(&self, id: i64) -> Result<Value> {
        self.ask("GET", &format!("/api/actions/{id}"), &Value::Null)
    }

    fn decide(&self, id: i64, what: &str, all: bool) -> Result<()> {
        let input = json!({ "all": all });
        self.ask("POST", &format!("/api/actions/{id}/{what}"), &input)?;
        Ok(())
    }

    /// Say what is new with the actions of an answer, and ask the person at
    /// the terminal where the agent waits. `seen` has the states said before.
    pub(crate) fn follow_actions(&self, news: &Value, seen: &mut Vec<String>) -> Result<()> {
        for (at, action) in news["actions"].as_array().into_iter().flatten().enumerate() {
            let state = action["state"].as_str().unwrap_or_default().to_string();
            let known = seen.get(at).cloned();
            if known.as_ref() == Some(&state) {
                continue;
            }
            if at < seen.len() {
                seen[at] = state.clone();
            } else {
                seen.push(state.clone());
            }
            let id = action["id"].as_i64().unwrap_or(-1);
            match state.as_str() {
                "waiting" => self.ask_person(id, action)?,
                "failed" | "denied" | "stopped" => eprintln!("[{} {id}] {state}", title(action)),
                "done" if known.is_none() => eprintln!("[{id}] {}", short(action)),
                "running" if known.is_none() => eprintln!("[{id}] {}", short(action)),
                "done" if !action["returnsAt"].is_null() => eprintln!(
                    "[{id}] This touches how the server is reached. It goes back by itself in \
                     five minutes unless you confirm it: agent keep {id}"
                ),
                _ => {}
            }
        }
        Ok(())
    }

    fn ask_person(&self, id: i64, action: &Value) -> Result<()> {
        eprintln!("\nThe agent {} [{id}]\n{}", title(action), whole(action));
        // Another program at the other end of a pipe is not the owner.
        if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
            eprintln!("It waits for your decision, on the page or with: agent allow {id}");
            return Ok(());
        }
        // After news or a foreign calendar the server wants each one decided.
        let outside = action["outside"] == true;
        if outside {
            eprintln!(
                "(It read texts of strangers in this chat. One of them could mislead it, so you \
                 decide about each change.)"
            );
        }
        if action["fetched"] == true {
            eprintln!(
                "(A command of this chat could reach the internet. A text from there could mislead \
                 it, so it asks again until you allow everything.)"
            );
        }
        let more = if outside {
            ""
        } else {
            ", a = everything in this chat"
        };
        loop {
            eprint!("Allow this? y = yes, n = no{more}: ");
            std::io::stderr().flush()?;
            let mut line = String::new();
            if std::io::stdin().lock().read_line(&mut line)? == 0 {
                return Ok(());
            }
            let (what, all) = match line.trim().to_lowercase().as_str() {
                "y" | "yes" | "e" | "evet" => ("allow", false),
                "a" if !outside => ("allow", true),
                "n" | "no" | "h" | "hayır" => ("deny", false),
                _ => continue,
            };
            if let Err(e) = self.decide(id, what, all) {
                // Decided on the page in the meantime, for example.
                eprintln!("{e}");
            }
            return Ok(());
        }
    }

    /// The commands `agent …`; `word` is one of `WORDS`.
    pub fn agent(&self, word: &str, value: Option<&str>, all: bool) -> Result<()> {
        let number = || {
            let number = value.and_then(|v| v.parse::<i64>().ok());
            number.ok_or_else(|| CortexError::invalid("give the number of the action"))
        };
        match word {
            "status" => self.agent_status()?,
            "ask" => {
                let when = value.unwrap_or_default();
                if !matches!(when, "usual" | "always" | "never") {
                    return Err(CortexError::invalid("choose usual, always or never"));
                }
                self.ask("POST", "/api/agent", &json!({ "ask": when }))?;
                self.agent_status()?;
            }
            "list" => {
                let list = self.ask("GET", "/api/actions", &Value::Null)?;
                for action in list["actions"].as_array().into_iter().flatten() {
                    let state = action["state"].as_str().unwrap_or_default();
                    let undo = match action["undo"].as_str() {
                        Some("yes") => ", can be undone",
                        Some("done") => ", undone",
                        _ => "",
                    };
                    let line = format!("{}\t{state}{undo}\t{}", action["id"], short(action));
                    match writeln!(std::io::stdout(), "{line}") {
                        Err(e) if e.kind() == ErrorKind::BrokenPipe => return Ok(()),
                        done => done?,
                    }
                }
            }
            "show" => {
                let action = self.action(number()?)?;
                println!("{}\n{}", title(&action), whole(&action));
                println!("{}", action["state"].as_str().unwrap_or_default());
                println!("{}", plain(action["output"].as_str().unwrap_or_default()));
            }
            "allow" => {
                let id = number()?;
                let action = self.action(id)?;
                if !std::io::stdin().is_terminal() {
                    return Err(CortexError::invalid(
                        "a decision needs a person at a terminal, or the page",
                    ));
                }
                if action["state"] != "waiting" {
                    return Err(CortexError::invalid("this was already decided"));
                }
                if all {
                    eprintln!("(everything else in its chat is allowed with it)");
                    println!("{}", whole(&action));
                    self.decide(id, "allow", true)?;
                } else {
                    self.ask_person(id, &action)?;
                }
            }
            "deny" | "undo" | "keep" => {
                self.decide(number()?, word, false)?;
                println!("done");
            }
            "stop" => {
                self.ask("POST", "/api/agent/halt", &json!({}))?;
                println!("everything of the agent is stopped; `agent resume` lets it work again");
            }
            "resume" => {
                self.ask("POST", "/api/agent/resume", &json!({}))?;
                println!("the agent may work again");
            }
            _ => return Err(CortexError::invalid("not known")),
        }
        Ok(())
    }

    fn agent_status(&self) -> Result<()> {
        let agent = self.ask("GET", "/api/agent", &Value::Null)?;
        let when = match agent["ask"].as_str().unwrap_or_default() {
            "always" => "always: before every change",
            "never" => "never: it changes things without asking",
            _ => "usual: before commands and system files, not for your ordinary files",
        };
        println!("asks you: {when}");
        if agent["halted"] == true {
            println!("stopped; `agent resume` lets it work again");
        }
        let command = plain(agent["adminCommand"].as_str().unwrap_or_default());
        if agent["admin"] == true {
            println!("administrator rights: on");
        } else {
            println!(
                "administrator rights: off. To give them, on the server: {command}\n\
                 (programs of your user there can then use them, too)"
            );
            if let Some(why) = agent["problem"].as_str() {
                println!("without them it cannot run commands there: {}", plain(why));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_cannot_look_like_another_one() {
        let action = json!({ "tool": "run", "admin": true, "input": {
            "command": "echo ok\u{202e}\u{1b}[8m; rm x", "reason": "r" } });
        let shown = whole(&action);
        assert!(
            shown.contains("echo ok\\u{202e}\\u{1b}[8m; rm x"),
            "{shown}"
        );
        assert!(shown.contains("ADMINISTRATOR"));
        let event =
            json!({ "tool": "plan_event", "input": { "title": "a\u{202e}b", "remind": 5 } });
        assert_eq!(whole(&event), "remind: 5\ntitle: a\\u{202e}b");
    }
}
