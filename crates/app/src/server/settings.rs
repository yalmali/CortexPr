//! Everything about the server itself.

use rust_glass::prelude::*;
use serde_json::{Value, json};

use super::{agent, model};
use crate::look;
use crate::shell::Shell;
use crate::value::Read;
use crate::when::when;
use crate::words::{duration, t, tf};

#[derive(Default)]
pub struct State {
    /// Link that lets a browser in.
    link: Option<String>,
    /// Code that lets a computer in.
    code: Option<String>,
    address: String,
    stopped: bool,
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    let Some(state) = shell.state.clone() else {
        return;
    };
    if shell.there.settings.stopped {
        look::section(ui, t("server"), |ui| {
            ui.label(t("stopped"));
            if look::small_button(ui, t("common.retry")) {
                let name = shell.server_name.clone();
                shell.use_server(&name);
            }
        });
        return;
    }
    running(ui, shell, &state);
    crate::update::show(ui, shell, true);
    model::show(ui, shell, &state, model::Role::Chat);
    model::show_work(ui, shell, &state);
    agent::settings(ui, shell);
    model::spending(ui, shell, &state);
    model::show(ui, shell, &state, model::Role::Search);
    computers(ui, shell, &state);
    devices(ui, shell, &state);
    backups(ui, shell, &state);
}

/// Something that is on or off, with a sentence that says what this means.
fn choice(ui: &mut Ui, shell: &mut Shell, title: &str, text: &str, on: bool, path: &'static str) {
    look::line(
        ui,
        |ui| {
            look::strong(ui, title);
            look::note(ui, text);
        },
        |ui| {
            if look::turn_button(ui, on) {
                shell.call("POST", path, json!({ "on": !on }), |shell, _| {
                    super::load(shell)
                });
            }
        },
    );
}

fn running(ui: &mut Ui, shell: &mut Shell, state: &Value) {
    let stop = |ui: &mut Ui| {
        if look::danger_button(ui, t("stop")) {
            shell.confirm(t("sureStop"), t("stop"), |shell| {
                shell.call("POST", "/api/stop", json!({}), |shell, _| {
                    shell.there.settings.stopped = true;
                });
            });
        }
    };
    look::card(ui, t("running"), stop, |ui| {
        let since = tf("since", &[&duration(state.count("upSeconds"))]);
        look::note(ui, &format!("{since} · Cortex {}", state.text("version")));
    });
    look::panel(ui, |ui| {
        let boot = state.is("startsAtBoot");
        if !state.is("canStartAtBoot") {
            look::strong(ui, t("boot"));
            look::note(ui, t("bootNo"));
            return;
        }
        let text = t(if boot { "bootOn" } else { "bootOff" });
        choice(ui, shell, t("boot"), text, boot, "/api/boot");
        if boot {
            ui.separator();
            let opens = state.is("opensPageAtStart");
            let text = t(if opens {
                "pageAtStartOn"
            } else {
                "pageAtStartOff"
            });
            choice(
                ui,
                shell,
                t("pageAtStart"),
                text,
                opens,
                "/api/page-at-start",
            );
        }
    });
}

fn computers(ui: &mut Ui, shell: &mut Shell, state: &Value) {
    let network = &state["network"];
    let on = network.is("on");
    look::panel(ui, |ui| {
        if on {
            let text = match network.text("problem") {
                "" => tf("networkOn", &[&network.whole("port")]),
                problem => tf("networkProblem", &[&problem]),
            };
            choice(ui, shell, t("network"), &text, on, "/api/network");
        } else {
            look::strong(ui, t("network"));
            look::note(ui, t("networkOff"));
        }
        ui.collapsing(t("otherAddress"), |ui| {
            look::field(
                ui,
                t("otherAddressText"),
                &mut shell.there.settings.address,
                "",
            );
        });
        if look::main_button(ui, t("pair")) {
            let address = shell.there.settings.address.trim();
            let input = if address.is_empty() {
                json!({})
            } else {
                json!({ "address": address })
            };
            shell.call("POST", "/api/pair", input, |shell, made| {
                let code = made.text("code").to_string();
                shell.there.settings.code = Some(code);
                super::load(shell);
            });
        }
        if let Some(code) = &shell.there.settings.code {
            ui.label(t("pairText"));
            look::copy_box(ui, &format!("cortex server connect {code}"));
        }
    });
}

fn devices(ui: &mut Ui, shell: &mut Shell, state: &Value) {
    let port = state.whole("port");
    let mut add = false;
    let button = |ui: &mut Ui| add = look::small_button(ui, t("add"));
    look::card(ui, t("devices"), button, |ui| {
        if let Some(link) = &shell.there.settings.link {
            ui.label(t("linkText"));
            look::copy_box(ui, link);
            ui.label(t("tunnel"));
            let name = t("app.serverWord");
            look::copy_box(ui, &format!("ssh -L {port}:127.0.0.1:{port} {name}"));
            ui.separator();
        }
        for device in state.list("devices") {
            let own = device["id"] == state["thisDevice"];
            let name = match device.text("name") {
                "" => "?",
                name => name,
            };
            look::line(
                ui,
                |ui| {
                    if own {
                        ui.label(&format!("{name} ({})", t("app.thisWindow")));
                    } else {
                        ui.label(name);
                    }
                    look::small(ui, &tf("lastSeen", &[&when(device.whole("lastSeen"))]));
                },
                |ui| {
                    // This computer signs out where its servers are listed.
                    if own || !look::danger_button(ui, t("remove")) {
                        return;
                    }
                    let id = device["id"].clone();
                    shell.confirm(t("sureRemove"), t("remove"), move |shell| {
                        let id = id.as_str().map_or_else(|| id.to_string(), str::to_string);
                        let path = format!("/api/devices/{id}");
                        shell.call("DELETE", path, Value::Null, |shell, _| super::load(shell));
                    });
                },
            );
        }
    });
    if add {
        shell.call("POST", "/api/link", json!({}), move |shell, made| {
            let link = format!("http://127.0.0.1:{port}/#link={}", made.text("link"));
            shell.there.settings.link = Some(link);
        });
    }
}

fn backups(ui: &mut Ui, shell: &mut Shell, state: &Value) {
    const SHOWN: usize = 5;
    let now = |ui: &mut Ui| {
        if look::main_button(ui, t("backupNow")) {
            shell.call("POST", "/api/backup", json!({}), |shell, _| {
                shell.say(t("backupDone"));
                super::load(shell);
            });
        }
    };
    let list = state.list("backups");
    look::card(ui, t("backup"), now, |ui| {
        if list.is_empty() {
            look::note(ui, t("backupNone"));
        }
        for backup in list.iter().take(SHOWN) {
            ui.label(&when(backup.whole("createdAt")));
            look::small(ui, backup.text("name"));
        }
        if list.len() > SHOWN {
            look::note(ui, &tf("more", &[&(list.len() - SHOWN)]));
        }
    });
}
