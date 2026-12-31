//! Other tools that an agent can use next to Cortex.

use cortex_core::extensions::{ExtensionActionReport, ExtensionInfo};
use cortex_core::integrations::IntegrationPaths;
use rust_glass::prelude::*;
use serde_json::Value;

use super::Found;
use crate::look;
use crate::shell::Shell;
use crate::value::exact;
use crate::words::{self, t, tf};

#[derive(Default)]
pub struct State {
    found: Found<Vec<ExtensionInfo>>,
    draft: Option<Draft>,
    /// The one that shall be installed, and what would be done for it.
    plan: Option<(String, String)>,
    last: Option<ExtensionActionReport>,
    busy: bool,
}

#[derive(Default)]
struct Draft {
    id: String,
    name: String,
    source: String,
    about: String,
    entry: String,
    wrong: String,
}

pub fn load(shell: &mut Shell) {
    shell.read_any(
        "extensions_list",
        |s| &mut s.extensions.found,
        |store| store.list_extensions(),
    );
}

/// Downloads and changes to the settings of a tool: they can take long.
fn act(shell: &mut Shell, name: &'static str, id: &str) {
    let mine = &mut shell.here.extensions;
    mine.busy = true;
    mine.plan = None;
    let id = id.to_string();
    shell.with_own_store(
        name,
        move |store| match name {
            "extension_install" => store.extension_install(&id),
            "extension_integrate" => store.extension_integrate(&IntegrationPaths::from_env(), &id),
            _ => store.extension_remove_integration(&IntegrationPaths::from_env(), &id),
        },
        |shell, result| {
            shell.here.extensions.busy = false;
            match result {
                Ok(done) => {
                    shell.say(done.message.clone());
                    shell.here.extensions.last = Some(done);
                }
                Err(why) => shell.say(super::problem(&why)),
            }
            load(shell);
        },
    );
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    let mut add = false;
    look::card(
        ui,
        t("p3.ext.title"),
        |ui| add = look::small_button(ui, t("p3.ext.addBtn")),
        |ui| {
            look::note(ui, t("p3.ext.subtitle"));
            look::small(ui, t("p3.ext.securityNote"));
            look::small(ui, t("p3.ext.enabledHint"));
        },
    );
    if add {
        shell.here.extensions.draft.get_or_insert_default();
    }
    form(ui, shell);
    let mut again = false;
    let found = shell.here.extensions.found.draw(ui, &mut again);
    if again {
        load(shell);
    }
    for extension in found.iter().flat_map(|list| list.iter()) {
        ui.scope_id(Id::new(&extension.id), |ui| one(ui, shell, extension));
    }
    if let Some(last) = &shell.here.extensions.last {
        look::section(ui, t("p3.ext.lastAction"), |ui| {
            ui.label(&last.message);
            if let Some(path) = &last.backup_path {
                look::small(ui, &format!("{}: {path}", t("p3.ext.backup")));
            }
            if let Some(output) = &last.output {
                look::small(ui, t("p3.ext.output"));
                look::pre(ui, "output", output);
            }
        });
    }
}

fn form(ui: &mut Ui, shell: &mut Shell) {
    let Some(mut draft) = shell.here.extensions.draft.take() else {
        return;
    };
    let mut save = false;
    let mut close = false;
    look::section(ui, t("p3.ext.addTitle"), |ui| {
        look::field(ui, t("p3.ext.fieldId"), &mut draft.id, "my-tool");
        look::field(ui, t("p3.ext.fieldName"), &mut draft.name, "");
        look::field(ui, t("p3.ext.fieldSource"), &mut draft.source, "https://");
        look::field(ui, t("p3.ext.fieldDesc"), &mut draft.about, "");
        look::area(ui, t("p3.ext.fieldEntry"), &mut draft.entry, 4);
        look::small(ui, t("p3.ext.fieldEntryHint"));
        if !draft.wrong.is_empty() {
            look::wrong(ui, &draft.wrong);
        }
        ui.horizontal(|ui| {
            save = look::main_button(ui, t("p3.ext.addSubmit"));
            close = look::small_button(ui, t("common.cancel"));
        });
    });
    let entry = serde_json::from_str::<Value>(&draft.entry);
    if save && entry.is_err() {
        draft.wrong = t("p3.ext.invalidJson").into();
    } else if let (true, Ok(entry)) = (save, entry) {
        let trimmed = |text: &str| text.trim().to_string();
        let (id, name) = (trimmed(&draft.id), trimmed(&draft.name));
        let (about, source) = (trimmed(&draft.about), trimmed(&draft.source));
        shell.with_store_or(
            "extension_add",
            move |store| store.add_custom_extension(&id, &name, &about, &source, &entry),
            |shell, result| match result {
                Ok(_) => {
                    shell.here.extensions.draft = None;
                    shell.say(t("p3.ext.added"));
                    load(shell);
                }
                Err(why) => {
                    if let Some(draft) = &mut shell.here.extensions.draft {
                        draft.wrong = super::problem(&why);
                    }
                }
            },
        );
    }
    if !close {
        shell.here.extensions.draft = Some(draft);
    }
}

fn one(ui: &mut Ui, shell: &mut Shell, ext: &ExtensionInfo) {
    let mut on = ext.enabled;
    let mut turned = false;
    look::card(
        ui,
        &ext.name,
        |ui| {
            look::small(ui, t("p3.ext.aiVisible"));
            let toggle = ui.add(Toggle::new(&mut on));
            let name = format!("{}: {}", t("p3.ext.aiVisible"), ext.name);
            ui.ctx.access_label(toggle.id, &name);
            turned = toggle.changed();
        },
        |ui| {
            let origin = t(if ext.builtin {
                "p3.ext.builtin"
            } else {
                "p3.ext.custom"
            });
            let state = words::named("p3.ext.status", &ext.status);
            look::small(ui, &format!("{origin} · {state}"));
            look::note(ui, &ext.description);
            if !ext.detail.is_empty() {
                look::small(ui, &ext.detail);
            }
            if ext.source_url.starts_with("https://") && ui.link(&ext.source_url).clicked() {
                shell.opens.push(ext.source_url.clone());
            }
            if let Some(entry) = &ext.mcp_entry {
                ui.collapsing(t("p3.ext.entry"), |ui| {
                    let text = serde_json::to_string_pretty(entry).unwrap_or_default();
                    look::pre(ui, "entry", &text);
                });
            }
            let plan = shell.here.extensions.plan.clone();
            match plan.filter(|(id, _)| *id == ext.id) {
                Some((_, plan)) => install(ui, shell, ext, &plan),
                None => buttons(ui, shell, ext),
            }
        },
    );
    if turned {
        let id = ext.id.clone();
        shell.with_store(
            "extension_set_enabled",
            move |store| store.set_extension_enabled(&id, on),
            |shell, _| load(shell),
        );
    }
}

/// The command itself is shown before it may run.
fn install(ui: &mut Ui, shell: &mut Shell, ext: &ExtensionInfo, plan: &str) {
    look::strong(ui, &tf("p3.ext.confirmInstallTitle", &[&ext.name]));
    look::pre(ui, "plan", &exact(plan));
    look::note(ui, t("p3.ext.confirmInstallHint"));
    ui.horizontal(|ui| {
        if look::danger_button(ui, t("p3.ext.confirmInstall")) {
            act(shell, "extension_install", &ext.id);
        }
        if look::small_button(ui, t("common.cancel")) {
            shell.here.extensions.plan = None;
        }
    });
}

fn buttons(ui: &mut Ui, shell: &mut Shell, ext: &ExtensionInfo) {
    let busy = shell.here.extensions.busy;
    ui.horizontal(|ui| {
        ui.add_enabled(!busy, |ui| {
            if ext.can_install && look::main_button(ui, t("p3.ext.install")) {
                let id = ext.id.clone();
                shell.with_store(
                    "extension_install_plan",
                    move |store| Ok((id.clone(), store.extension_install_plan(&id)?)),
                    |shell, plan| shell.here.extensions.plan = Some(plan),
                );
            }
            if ext.can_integrate && look::main_button(ui, t("p3.ext.integrate")) {
                act(shell, "extension_integrate", &ext.id);
            }
            if ext.integrated && look::small_button(ui, t("p3.ext.unintegrate")) {
                act(shell, "extension_unintegrate", &ext.id);
            }
            if ext.can_remove && look::danger_button(ui, t("p3.ext.remove")) {
                remove(shell, ext);
            }
        });
        if busy {
            ui.spinner();
        }
    });
    if !ext.installed && !ext.can_integrate {
        look::small(ui, t("p3.ext.notInstalled"));
    }
}

fn remove(shell: &mut Shell, ext: &ExtensionInfo) {
    let title = tf("p3.ext.deleteTitle", &[&ext.name]);
    let text = format!("{title}\n\n{}", t("p3.ext.deleteBody"));
    let id = ext.id.clone();
    shell.confirm(text, t("p3.ext.remove"), move |shell| {
        shell.with_store(
            "extension_remove",
            move |store| store.remove_custom_extension(&id),
            |shell, _| {
                shell.say(t("p3.ext.removed"));
                load(shell);
            },
        );
    });
}
