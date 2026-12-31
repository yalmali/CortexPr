//! Lets this computer use a server, with the code that the server shows.

use cortex_link::pair::{Servers, this_computer};
use rust_glass::prelude::*;

use crate::look;
use crate::shell::Shell;
use crate::words::t;

#[derive(Default)]
pub struct State {
    pub wanted: bool,
    code: String,
    name: String,
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    look::section(ui, t("app.connectTitle"), |ui| {
        ui.label(t("app.connectText"));
        look::copy_box(ui, "cortex-server pair");
        look::note(ui, t("app.connectNote"));
        // The code signs a computer in, so it is not shown.
        look::key_field(ui, t("app.code"), &mut shell.there.connect.code);
        look::field(
            ui,
            t("app.serverName"),
            &mut shell.there.connect.name,
            t("app.serverNameHint"),
        );
        ui.horizontal(|ui| {
            if look::main_button(ui, t("app.connectNow")) {
                connect(shell);
            }
            if shell.link.is_some() && look::small_button(ui, t("cancel")) {
                shell.there.connect.wanted = false;
            }
        });
    });
    let known: Vec<String> = shell
        .servers
        .iter()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect();
    if known.is_empty() {
        return;
    }
    look::section(ui, t("app.knownServers"), |ui| {
        for name in known {
            look::line(
                ui,
                |ui| look::strong(ui, &name),
                |ui| {
                    if look::danger_button(ui, t("app.forget")) {
                        let forgotten = name.clone();
                        shell.confirm(
                            crate::words::tf("app.forgetSure", &[&name]),
                            t("app.forget"),
                            move |shell| forget(shell, forgotten),
                        );
                    }
                },
            );
        }
    });
}

fn connect(shell: &mut Shell) {
    let typed = &shell.there.connect;
    let (code, name) = (typed.code.trim().to_string(), typed.name.trim());
    let name = if name.is_empty() { t("server") } else { name }.to_string();
    let folder = shell.paths.root.clone();
    shell.work.run(
        move || {
            let code = code.parse()?;
            Servers::in_folder(&folder).connect(&code, &name, &this_computer())
        },
        |shell, done| match done {
            Ok(server) => {
                shell.keep("server", server.name.clone().into());
                shell.find_servers();
                shell.say(crate::words::tf("connected", &[&server.name]));
            }
            Err(why) => shell.say(crate::words::tf("error.unknown", &[&why])),
        },
    );
}

fn forget(shell: &mut Shell, name: String) {
    let folder = shell.paths.root.clone();
    shell.work.run(
        move || Servers::in_folder(&folder).forget(Some(&name)),
        |shell, done| {
            if let Err(why) = done {
                shell.say(crate::words::tf("error.unknown", &[&why]));
            }
            shell.find_servers();
        },
    );
}
