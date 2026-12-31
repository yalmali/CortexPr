//! What the agent of the server wants to do and did, and its settings.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rust_glass::prelude::*;
use serde_json::{Value, json};

use super::{chat, files};
use crate::look;
use crate::shell::Shell;
use crate::value::{Read, exact};
use crate::when;
use crate::words::{find, named, t, tf};

#[derive(Default)]
pub struct State {
    settings: Option<Arc<Value>>,
    /// Everything that it did, once somebody wants to see it.
    deeds: Option<Arc<Value>>,
    /// Whole outputs by the number of their action. The list has only the
    /// ends of long ones.
    outputs: HashMap<i64, String>,
    asked: HashSet<i64>,
}

pub fn load(shell: &mut Shell) {
    shell.call("GET", "/api/agent", Value::Null, |shell, settings| {
        shell.there.agent.settings = Some(Arc::new(settings));
    });
    if shell.there.agent.deeds.is_some() {
        load_deeds(shell);
    }
}

fn load_deeds(shell: &mut Shell) {
    shell.call("GET", "/api/actions", Value::Null, |shell, deeds| {
        shell.there.agent.deeds = Some(Arc::new(deeds));
    });
}

/// Tell the server something about an action, then show what came of it.
fn answer(shell: &mut Shell, id: i64, what: &str, body: Value, chat: Option<i64>) {
    let undone = what == "undo";
    let path = format!("/api/actions/{id}/{what}");
    shell.call("POST", path, body, move |shell, _| {
        if undone {
            shell.say(t("undone"));
        }
        match chat {
            Some(_) => chat::open(shell, chat),
            None => load(shell),
        }
    });
}

/// A block of text with a title, exactly as it is.
fn part(ui: &mut Ui, id: &'static str, title: &str, text: &str) {
    look::small(ui, title);
    look::pre(ui, id, &exact(text));
}

fn content(ui: &mut Ui, input: &Value) {
    if let Some(whole) = input["content"].as_str() {
        part(ui, "content", t("wholeFile"), whole);
    } else {
        part(ui, "old", t("replaces"), input.text("old"));
        part(ui, "new", t("by"), input.text("new"));
    }
}

/// What an action would do, exactly as it will be done.
fn deed(ui: &mut Ui, action: &Value) {
    let input = &action["input"];
    let tool = action.text("tool");
    // The tool decides, so that a value with the name of a command cannot
    // hide the rest.
    if !matches!(tool, "look" | "run" | "write_file" | "give_file") {
        for (name, value) in input.as_object().into_iter().flatten() {
            if name != "reason" {
                let value = value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_string);
                ui.label(&format!(
                    "{}: {}",
                    exact(&named("inputNames", name)),
                    exact(&value)
                ));
            }
        }
        return;
    }
    if let Some(command) = input["command"].as_str() {
        look::pre(ui, "command", &exact(command));
        return;
    }
    look::pre(ui, "path", &exact(input.text("path")));
    if tool != "write_file" {
        return;
    }
    // Before a decision nothing is folded away.
    if action.text("state") == "waiting" {
        content(ui, input);
    } else {
        ui.collapsing(t("content"), |ui| content(ui, input));
    }
}

fn state_color(state: &str) -> Color {
    match state {
        "waiting" => look::AMBER,
        "allowed" | "running" => look::SKY,
        "done" => look::GREEN,
        _ => look::RED,
    }
}

/// `output` is what a running command printed until now, `chat` the open chat.
pub fn card(ui: &mut Ui, shell: &mut Shell, action: &Value, output: &str, chat: Option<i64>) {
    let id = action.whole("id");
    let state = action.text("state");
    let tool = action.text("tool");
    ui.scope_id(Id::new("action").with(id), |ui| {
        look::panel(ui, |ui| {
            look::line(
                ui,
                |ui| look::strong(ui, &named("tools", tool)),
                |ui| {
                    look::dot(ui, state_color(state));
                    look::small(ui, &named("actionStates", state));
                },
            );
            if action.is("admin") {
                look::wrong(ui, t("asAdmin"));
            }
            let reason = action["input"].text("reason");
            if !reason.is_empty() {
                ui.label(&tf("why", &[&exact(reason)]));
            }
            deed(ui, action);
            if state == "waiting" {
                decisions(ui, shell, action, chat);
            }
            if state == "running" && !output.is_empty() {
                look::pre(ui, "running", &exact(output));
            }
            if tool == "give_file" && state == "done" {
                if look::main_button(ui, t("download")) {
                    let path = cortex_link::files::encode(action["input"].text("path"));
                    files::download(shell, &path, false);
                }
            } else if matches!(state, "done" | "failed" | "stopped") {
                printed(ui, shell, action);
            }
            way_back(ui, shell, action, chat);
        });
    });
}

fn decisions(ui: &mut Ui, shell: &mut Shell, action: &Value, chat: Option<i64>) {
    let id = action.whole("id");
    let outside = action.is("outside");
    ui.horizontal(|ui| {
        if look::main_button(ui, t("allow")) {
            answer(shell, id, "allow", json!({}), chat);
        }
        if look::danger_button(ui, t("deny")) {
            answer(shell, id, "deny", json!({}), chat);
        }
        if !outside && look::small_button(ui, t("allowAll")) {
            answer(shell, id, "allow", json!({ "all": true }), chat);
        }
    });
    if outside {
        look::note(ui, t("outsideText"));
    } else if action.is("fetched") {
        look::note(ui, t("fetchedText"));
    }
}

fn printed(ui: &mut Ui, shell: &mut Shell, action: &Value) {
    let id = action.whole("id");
    ui.collapsing(t("output"), |ui| {
        let mine = &mut shell.there.agent;
        if let Some(whole) = mine.outputs.get(&id) {
            let whole = if whole.is_empty() {
                t("noOutput")
            } else {
                whole
            };
            look::pre(ui, "output", &exact(whole));
            return;
        }
        if mine.asked.insert(id) {
            let path = format!("/api/actions/{id}");
            shell.call("GET", path, Value::Null, move |shell, whole| {
                let output = whole.text("output").to_string();
                shell.there.agent.outputs.insert(id, output);
            });
        }
        look::pre(ui, "output", &exact(action.text("output")));
    });
}

/// Undo, or confirm what would go back by itself.
fn way_back(ui: &mut Ui, shell: &mut Shell, action: &Value, chat: Option<i64>) {
    let id = action.whole("id");
    match action.text("undo") {
        "done" => {
            look::note(ui, t("undone"));
            return;
        }
        "yes" => {}
        _ => return,
    }
    let returns = action.whole("returnsAt");
    if returns > 0 {
        if returns < when::now_ms() {
            look::note(ui, t("wentBack"));
            return;
        }
        let time = when::clock(when::local(returns));
        look::wrong(ui, &tf("returns", &[&time]));
    }
    ui.horizontal(|ui| {
        if returns > 0 && look::main_button(ui, t("keep")) {
            answer(shell, id, "keep", json!({}), chat);
        }
        if look::small_button(ui, t("undo")) {
            answer(shell, id, "undo", json!({}), chat);
        }
    });
}

/// The part of the server's settings about the agent.
pub fn settings(ui: &mut Ui, shell: &mut Shell) {
    const WHEN: [&str; 3] = ["usual", "always", "never"];
    let Some(agent) = shell.there.agent.settings.clone() else {
        look::waits(ui);
        return;
    };
    let halted = agent.is("halted");
    let mut halt = false;
    let button = |ui: &mut Ui| {
        halt = if halted {
            look::main_button(ui, t("resume"))
        } else {
            look::danger_button(ui, t("halt"))
        };
    };
    look::card(ui, t("agent"), button, |ui| {
        ui.label(t(if halted { "haltedText" } else { "agentText" }));
        let admin = agent.is("admin");
        if !agent.is("canAct") && !admin {
            look::wrong(ui, &tf("cannotAct", &[&agent.text("problem")]));
        }
        let ask = agent.text("ask");
        let mut chosen = WHEN.iter().position(|w| *w == ask).unwrap_or(0);
        let names = WHEN.map(|w| find(&format!("askWhen.{w}")).unwrap_or(w));
        if look::choose(ui, t("askWhenLabel"), &mut chosen, &names) {
            let input = json!({ "ask": WHEN[chosen] });
            shell.call("POST", "/api/agent", input, |shell, _| {
                shell.say(t("saved"));
                load(shell);
            });
        }
        if ask == "never" {
            look::wrong(ui, t("neverText"));
        }
        ui.separator();
        look::title_text(ui, t("admin"));
        ui.label(t(if admin { "adminOn" } else { "adminOff" }));
        let command = agent.text("adminCommand");
        match command.strip_suffix("on").filter(|_| admin) {
            Some(start) => look::copy_box(ui, &format!("{start}off")),
            None => look::copy_box(ui, command),
        }
        ui.separator();
        let deeds = shell.there.agent.deeds.clone();
        let button = if deeds.is_some() {
            "hideDeeds"
        } else {
            "showDeeds"
        };
        if look::small_button(ui, t(button)) {
            if deeds.is_some() {
                shell.there.agent.deeds = None;
            } else {
                load_deeds(shell);
            }
        }
        let Some(deeds) = deeds else { return };
        let list = deeds.list("actions");
        if list.is_empty() {
            look::note(ui, t("noDeeds"));
        }
        for action in list {
            let mut about = when::when(action.whole("at"));
            if !action.text("who").is_empty() {
                about = format!("{about} · {}", tf("allowedBy", &[&action.text("who")]));
            }
            look::small(ui, &about);
            card(ui, shell, action, "", None);
        }
    });
    if halt {
        let path = if halted {
            "/api/agent/resume"
        } else {
            "/api/agent/halt"
        };
        shell.call("POST", path, json!({}), |shell, _| load(shell));
    }
}
