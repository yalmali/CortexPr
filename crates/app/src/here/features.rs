//! Every switch of the core.

use std::collections::HashMap;

use cortex_core::settings::SettingItem;
use cortex_link::settings as kept;
use rust_glass::prelude::*;
use serde_json::{Value, json};

use super::Found;
use crate::look;
use crate::shell::Shell;
use crate::words::{self, t, tf};

const ORDER: [&str; 11] = [
    "context",
    "code",
    "skills",
    "savings",
    "capture",
    "policy",
    "tools",
    "extensions",
    "rolling",
    "hooks",
    "cache",
];

#[derive(Default)]
pub struct State {
    found: Found<Vec<SettingItem>>,
    /// Typed, but not saved yet.
    drafts: HashMap<String, String>,
    search: String,
    busy: Option<String>,
}

pub fn load(shell: &mut Shell) {
    shell.read_any("settings_list", |s| &mut s.features.found, kept::list);
}

/// A module must be on for these to matter.
fn needs(key: &str) -> Option<&'static str> {
    match key {
        "context.include_code"
        | "code.auto_index"
        | "code.auto_checkpoint"
        | "code.max_file_kb" => Some("code.enabled"),
        "context.include_skills"
        | "skills.suggest"
        | "skills.max_suggestions"
        | "skills.auto_scan"
        | "skills.include_project" => Some("skills.enabled"),
        "rolling.keep_tail_tokens"
        | "rolling.max_summary_tokens"
        | "rolling.rebase_after_blocks" => Some("rolling.enabled"),
        _ => None,
    }
}

/// Name and description in the language of the window.
fn texts(item: &SettingItem) -> (&str, &str) {
    let own = |part| words::find(&format!("p3.setting.{}.{part}", item.key));
    let label = own("label").unwrap_or(&item.label);
    (label, own("desc").unwrap_or(&item.description))
}

fn save(shell: &mut Shell, key: &str, value: Option<Value>) {
    shell.here.features.busy = Some(key.to_string());
    let asked = shell.here.features.found.ask();
    let (key, done) = (key.to_string(), key.to_string());
    let is_reset = value.is_none();
    // Asking a model can take long, so this has a connection of its own.
    shell.with_own_store(
        if is_reset {
            "settings_reset"
        } else {
            "settings_set"
        },
        move |store| match &value {
            Some(value) => kept::save(store, &key, value),
            None => kept::reset(store, &key),
        },
        move |shell, result| {
            let mine = &mut shell.here.features;
            mine.busy = None;
            match result {
                Ok(items) => {
                    mine.drafts.remove(&done);
                    mine.found.take(asked, Ok(items));
                    shell.say(t(if is_reset {
                        "p3.features.resetDone"
                    } else {
                        "p3.features.saved"
                    }));
                }
                Err(why) => shell.say(super::problem(&why)),
            }
        },
    );
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    look::section(ui, t("p3.features.title"), |ui| {
        look::note(ui, t("p3.features.subtitle"));
        let search = &mut shell.here.features.search;
        look::search(ui, t("p3.features.search"), search);
    });
    let mut again = false;
    let found = shell.here.features.found.draw(ui, &mut again);
    if again {
        load(shell);
    }
    let Some(items) = found else { return };
    let wanted = shell.here.features.search.trim().to_lowercase();
    let shown = items.iter().filter(|item| {
        let (label, about) = texts(item);
        format!("{} {label} {about}", item.key)
            .to_lowercase()
            .contains(&wanted)
    });
    let shown: Vec<&SettingItem> = shown.collect();
    if shown.is_empty() {
        look::note(ui, t("p3.features.noMatch"));
    }
    let place = |item: &SettingItem| ORDER.iter().position(|c| *c == item.category).unwrap_or(99);
    let mut groups: Vec<(usize, &str)> = Vec::new();
    for item in &shown {
        let group = (place(item), item.category.as_str());
        if !groups.contains(&group) {
            groups.push(group);
        }
    }
    groups.sort_unstable();
    for (_, group) in groups {
        look::section(ui, &words::named("p3.cat", group), |ui| {
            for item in shown.iter().filter(|i| i.category == group) {
                ui.separator();
                ui.scope_id(Id::new(&item.key), |ui| one(ui, shell, &items, item));
            }
        });
    }
}

fn one(ui: &mut Ui, shell: &mut Shell, all: &[SettingItem], item: &SettingItem) {
    ui.spacing = 6.0;
    let (label, about) = texts(item);
    let busy = shell.here.features.busy.is_some();
    let mut on = item.value == true;
    let mut value = None;
    let mut reset = false;
    look::line(
        ui,
        |ui| {
            look::strong(ui, label);
            look::small(ui, &item.key);
        },
        |ui| {
            ui.add_enabled(!busy, |ui| {
                if item.value != item.default {
                    reset = look::small_button(ui, t("p3.features.resetOne"));
                }
                if item.kind == "bool" {
                    let toggle = ui.add(Toggle::new(&mut on));
                    ui.ctx.access_label(toggle.id, label);
                    if toggle.changed() {
                        value = Some(json!(on));
                    }
                }
            });
        },
    );
    look::note(ui, about);
    if let Some(needed) = needs(&item.key) {
        let is_on = all.iter().any(|i| i.key == needed && i.value == true);
        if !is_on {
            look::small(ui, &tf("p3.features.depends", &[&needed]));
        }
    }
    if item.kind != "bool" {
        value = typed(ui, shell, item, label, busy);
    }
    if reset {
        save(shell, &item.key, None);
    } else if value.is_some() {
        save(shell, &item.key, value);
    }
}

/// A number, a text or a key: saved with a button of its own.
fn typed(
    ui: &mut Ui,
    shell: &mut Shell,
    item: &SettingItem,
    label: &str,
    busy: bool,
) -> Option<Value> {
    let is_secret = item.kind == "secret";
    let now = match &item.value {
        _ if is_secret => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    if is_secret {
        let has = item.value == true;
        look::small(
            ui,
            t(if has {
                "p3.features.keyKept"
            } else {
                "p3.features.keyMissing"
            }),
        );
    }
    let mine = &mut shell.here.features;
    let mut text = mine
        .drafts
        .get(&item.key)
        .cloned()
        .unwrap_or_else(|| now.clone());
    let width = ui.available_width();
    let edit = TextEdit::new(&mut text).width(width);
    let field = ui.add(if is_secret { edit.password() } else { edit });
    ui.ctx.access_label(field.id, label);
    if field.changed() {
        mine.drafts.insert(item.key.clone(), text.clone());
    }
    if text == now {
        return None;
    }
    let mut value = None;
    let is_whole = item.kind == "int";
    let number = text.trim().parse::<i64>().ok();
    let number = number.filter(|n| (item.min_int..=item.max_int).contains(n));
    if is_whole && number.is_none() {
        look::wrong(ui, &tf("app.range", &[&item.min_int, &item.max_int]));
    }
    ui.horizontal(|ui| {
        ui.add_enabled(!busy && (!is_whole || number.is_some()), |ui| {
            if look::main_button(ui, t("p3.apply")) {
                value = Some(
                    number
                        .filter(|_| is_whole)
                        .map_or(json!(text.trim()), Value::from),
                );
            }
        });
        if look::small_button(ui, t("common.cancel")) {
            mine.drafts.remove(&item.key);
        }
        if busy && mine.busy.as_ref() == Some(&item.key) {
            ui.spinner();
        }
    });
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_setting_has_a_group() {
        let folder = tempfile::tempdir().unwrap();
        let paths = cortex_core::CorePaths::new(folder.path());
        let store = cortex_core::Store::open(&paths).unwrap();
        let items = store.list_settings().unwrap();
        assert!(items.len() > 20);
        for item in &items {
            assert!(ORDER.contains(&item.category.as_str()), "{}", item.category);
            assert!(words::find(&format!("p3.cat.{}", item.category)).is_some());
            let needed = needs(&item.key);
            assert!(needed.is_none_or(|n| items.iter().any(|i| i.key == n)));
        }
    }
}
