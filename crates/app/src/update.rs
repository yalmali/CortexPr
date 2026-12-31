//! A newer version of Cortex, on this computer or on the server: one quiet
//! section among the settings, and a mark beside their name.

use cortex_link::update::{Installed, Updates};
use rust_glass::prelude::*;
use serde_json::Value;

use crate::look;
use crate::shell::Shell;
use crate::value::Read;
use crate::when::when;
use crate::words::{self, t, tf};

/// What `view` says, and what came of the last press.
#[derive(Default)]
pub struct State {
    pub view: Value,
    busy: bool,
    /// The user has to run this as an administrator.
    command: Option<String>,
    /// Another version is in place; it runs after the next start.
    waits: bool,
}

impl State {
    pub fn is_newer(&self) -> bool {
        !self.view["newer"].is_null()
    }
}

fn updates(shell: &Shell) -> Option<Updates> {
    let updates = Updates::new("cortex", &shell.paths.root).ok()?;
    // The window in the package of the server comes with that.
    let folder = updates.program().parent()?;
    let of_server = folder.join("cortex-server").exists() || folder.ends_with("lib/cortex-server");
    (!of_server).then_some(updates)
}

/// Read what is known; when a week has gone by, ask for it too.
pub fn load(shell: &mut Shell) {
    let Some(updates) = updates(shell) else {
        return;
    };
    shell.work.run(
        move || {
            if updates.is_due() {
                let _ = updates.ask();
            }
            updates.view()
        },
        |shell, view| shell.here.update.view = view,
    );
}

/// What a button does; the same words as on the server.
fn here(shell: &mut Shell, what: &'static str) {
    let Some(updates) = updates(shell) else {
        return;
    };
    shell.here.update.busy = true;
    shell.work.run(
        move || {
            let done = match what {
                "look" => updates.look().map(|_| None),
                "on" | "off" => updates.set_off(what == "off").map(|()| None),
                "back" => updates.back().map(|_| Some(Installed::Done)),
                _ => updates.install().map(Some),
            };
            (done.map_err(|e| e.to_string()), updates.view())
        },
        |shell, (done, view)| {
            let state = &mut shell.here.update;
            (state.busy, state.view) = (false, view);
            match done {
                Ok(None) => {}
                Ok(Some(Installed::Done)) => state.waits = true,
                Ok(Some(Installed::Command(command))) => state.command = Some(command),
                Err(why) => shell.say(tf("upgrade.failed", &[&why])),
            }
        },
    );
}

pub fn load_there(shell: &mut Shell) {
    shell.call("GET", "/api/update", Value::Null, |shell, view| {
        shell.there.update.view = view;
    });
}

fn there(shell: &mut Shell, what: &'static str) {
    shell.there.update.busy = true;
    let asked = serde_json::json!({ "do": what });
    shell.call_or("POST", "/api/update", asked, |shell, answer| {
        let state = &mut shell.there.update;
        state.busy = false;
        match answer {
            Ok(view) => {
                state.waits = view["restarts"].is_boolean();
                state.command = view["command"].as_str().map(str::to_string);
                state.view = view;
            }
            Err(why) => shell.say(tf("upgrade.failed", &[&why.words()])),
        }
    });
}

/// `of_server`: the section is about the server and not about this window.
pub fn show(ui: &mut Ui, shell: &mut Shell, of_server: bool) {
    let press = if of_server { there } else { here };
    let state = if of_server {
        &shell.there.update
    } else {
        &shell.here.update
    };
    let view = state.view.clone();
    if view.is_null() {
        return;
    }
    let (busy, waits, command) = (state.busy, state.waits, state.command.clone());
    let set = view.is("set");
    let look_now = |ui: &mut Ui| {
        if set && !busy && look::small_button(ui, t("upgrade.look")) {
            press(shell, "look");
        }
    };
    look::card(ui, t("upgrade.title"), look_now, |ui| {
        let version = view.text("version");
        look::note(ui, &tf("upgrade.version", &[&version]));
        if !set {
            look::note(ui, t("upgrade.notSet"));
        }
        if busy {
            look::note(ui, t("upgrade.busy"));
        }
        if waits {
            let text = if of_server {
                "upgrade.waitsServer"
            } else {
                "upgrade.waits"
            };
            look::strong(ui, t(text));
        }
        if let Some(command) = &command {
            look::note(ui, t("upgrade.command"));
            look::copy_box(ui, command);
        }
    });
    if set {
        look::panel(ui, |ui| newer(ui, shell, &view, busy || waits, press));
    }
}

fn newer(
    ui: &mut Ui,
    shell: &mut Shell,
    view: &Value,
    busy: bool,
    press: fn(&mut Shell, &'static str),
) {
    let newer = &view["newer"];
    if newer.is_null() {
        match (view.text("problem"), view["answeredAt"].as_i64()) {
            ("", None | Some(0)) => {}
            ("", Some(at)) => {
                look::note(ui, &tf("upgrade.none", &[&when(at)]));
            }
            (why, _) => {
                look::note(ui, &tf("upgrade.failed", &[&why]));
            }
        }
    } else {
        look::strong(ui, &tf("upgrade.newer", &[&newer.text("version")]));
        let language = if words::is_turkish() { "tr" } else { "en" };
        look::note(ui, newer["notes"].text(language));
        match view.text("place") {
            _ if busy => {}
            "system" => {
                look::note(ui, t("upgrade.bySystem"));
            }
            "built" => {
                look::note(ui, t("upgrade.built"));
            }
            _ => {
                if look::main_button(ui, t("upgrade.install")) {
                    shell.confirm(t("upgrade.sure"), t("upgrade.install"), move |shell| {
                        press(shell, "install");
                    });
                }
            }
        }
    }
    let before = view.text("before");
    if !before.is_empty() && !busy && look::small_button(ui, &tf("upgrade.back", &[&before])) {
        shell.confirm(t("upgrade.sureBack"), t("upgrade.goBack"), move |shell| {
            press(shell, "back");
        });
    }
    let off = view.is("off");
    look::line(
        ui,
        |ui| {
            look::strong(ui, t("upgrade.weekly"));
            look::note(ui, t("upgrade.weeklyText"));
        },
        |ui| {
            if look::turn_button(ui, !off) {
                press(shell, if off { "on" } else { "off" });
            }
        },
    );
}
