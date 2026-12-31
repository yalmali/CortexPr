//! What agents wrote down waits here until the user approves it.

use std::collections::HashSet;
use std::path::PathBuf;

use cortex_core::import_notes::ImportReport;
use cortex_core::review::ReviewItem;
use rust_glass::input::Key;
use rust_glass::prelude::*;
use serde_json::{Map, Value};

use super::{Found, ago};
use crate::look;
use crate::shell::Shell;
use crate::when::now_ms;
use crate::words::{self, t, tf};

const LIMIT: usize = 50;
const COUNTED: usize = 100;
const SHOWN_NOTES: usize = 8;
const LATER_MS: i64 = 24 * 60 * 60 * 1000;
const KINDS: [&str; 4] = ["test", "commit", "file", "user"];

#[derive(Default)]
pub struct State {
    found: Found<Vec<ReviewItem>>,
    chosen: Option<String>,
    reason: String,
    /// 0 is none yet.
    kind: usize,
    reference: String,
    wrong: &'static str,
    busy: bool,
    /// The last decision, which can be taken back.
    decided: Option<(String, &'static str)>,
    /// Notes that were looked at and not taken in yet.
    notes: Option<(PathBuf, ImportReport)>,
}

fn aside(shell: &Shell) -> Map<String, Value> {
    let kept = super::kept_for(shell, "later");
    let mut kept = kept.as_object().cloned().unwrap_or_default();
    kept.retain(|_, until| until.as_i64().is_some_and(|until| until > now_ms()));
    kept
}

/// Captures that the user set aside until tomorrow. This changes what is
/// shown, not what an agent may recall.
pub fn later(shell: &Shell) -> HashSet<String> {
    aside(shell).into_iter().map(|(id, _)| id).collect()
}

fn set_aside(shell: &mut Shell, id: &str) {
    let mut all = aside(shell);
    all.insert(id.to_string(), (now_ms() + LATER_MS).into());
    super::keep_for(shell, "later", Value::Object(all));
    choose(shell, None);
    count(shell);
}

/// How many wait, for the menu and the title of the window.
pub fn count(shell: &mut Shell) {
    shell.with_project_or(
        "review_queue",
        |store, project| store.review_queue(project, Some("pending"), None, COUNTED),
        |shell, result| {
            let Ok(list) = result else { return };
            let later = later(shell);
            let waiting = list.iter().filter(|item| !later.contains(&item.node.id));
            shell.here.waiting = (waiting.count(), list.len() >= COUNTED);
        },
    );
}

pub fn load(shell: &mut Shell) {
    shell.read(
        "review_queue",
        |p| &mut p.review.found,
        |store, project| store.review_queue(project, Some("pending"), None, LIMIT),
    );
}

fn choose(shell: &mut Shell, id: Option<String>) {
    let mine = &mut shell.here.pages.review;
    mine.chosen = id;
    mine.reason.clear();
    mine.reference.clear();
    mine.kind = 0;
    mine.wrong = "";
}

fn decide(shell: &mut Shell, id: &str, approve: bool) {
    let mine = &mut shell.here.pages.review;
    mine.wrong = match (mine.reason.trim(), mine.kind, mine.reference.trim()) {
        ("", ..) => "truth.review.reasonRequired",
        (_, 0, _) if approve => "truth.review.kindRequired",
        (_, _, "") if approve => "truth.review.refRequired",
        _ => "",
    };
    if !mine.wrong.is_empty() || mine.busy {
        return;
    }
    mine.busy = true;
    let reason = mine.reason.trim().to_string();
    let kind = KINDS[mine.kind.saturating_sub(1)];
    let reference = mine.reference.trim().to_string();
    let id = id.to_string();
    let decided = id.clone();
    let name = if approve {
        "review_approve"
    } else {
        "review_reject"
    };
    shell.with_project_or(
        name,
        move |store, project| {
            if approve {
                store.review_approve(project, &id, &reason, kind, &reference)
            } else {
                store.review_reject(project, &id, &reason)
            }
        },
        move |shell, result| {
            shell.here.pages.review.busy = false;
            match result {
                Ok(_) => {
                    let said = if approve {
                        "truth.review.approved"
                    } else {
                        "truth.review.rejected"
                    };
                    choose(shell, None);
                    shell.here.pages.review.decided = Some((decided, said));
                    super::changed(shell);
                }
                Err(why) => shell.say(super::problem(&why)),
            }
        },
    );
}

fn undo(shell: &mut Shell, id: String) {
    shell.here.pages.review.decided = None;
    shell.with_project(
        "review_reject",
        move |store, project| store.review_reopen(project, &id),
        |shell, _| {
            shell.say(t("truth.review.reopened"));
            super::changed(shell);
        },
    );
}

/// Looks into a folder of notes first; `apply` takes them in, for review.
fn import(shell: &mut Shell, folder: PathBuf, apply: bool) {
    shell.here.pages.review.busy = true;
    let from = folder.clone();
    shell.with_project_or(
        "import_notes",
        move |store, project| store.import_notes(project, &from, false, apply),
        move |shell, result| {
            let mine = &mut shell.here.pages.review;
            mine.busy = false;
            mine.notes = None;
            match result {
                Ok(done) if apply => {
                    shell.say(tf("import.done", &[&done.new.len()]));
                    super::changed(shell);
                }
                Ok(seen) => mine.notes = Some((folder, seen)),
                Err(why) => shell.say(super::problem(&why)),
            }
        },
    );
}

fn notes(ui: &mut Ui, shell: &mut Shell) {
    let busy = shell.here.pages.review.busy;
    let Some((folder, seen)) = shell.here.pages.review.notes.take() else {
        ui.add_enabled(!busy, |ui| {
            if look::small_button(ui, t("import.choose")) {
                shell.pick_folder(t("import.choose"), |shell, folder| {
                    import(shell, folder, false);
                });
            }
        });
        return;
    };
    let mut keep = true;
    look::panel(ui, |ui| {
        look::strong(ui, &folder.display().to_string());
        look::note(ui, &tf("import.seen", &[&seen.new.len(), &seen.known]));
        for title in seen.new.iter().take(SHOWN_NOTES) {
            look::small(ui, title);
        }
        for (file, why) in seen.skipped.iter().take(SHOWN_NOTES) {
            look::small(ui, &tf("import.skipped", &[file, why]));
        }
        ui.add_enabled(!busy, |ui| {
            ui.horizontal(|ui| {
                if !seen.new.is_empty() && look::main_button(ui, t("import.take")) {
                    import(shell, folder.clone(), true);
                }
                if look::small_button(ui, t("cancel")) {
                    keep = false;
                }
            });
        });
    });
    if keep {
        shell.here.pages.review.notes = Some((folder, seen));
    }
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    if let Some((id, said)) = shell.here.pages.review.decided.clone() {
        look::panel(ui, |ui| {
            look::line(
                ui,
                |ui| look::strong(ui, t(said)),
                |ui| {
                    if look::small_button(ui, t("truth.review.undo")) {
                        undo(shell, id);
                    }
                },
            );
        });
    }
    look::section(ui, t("truth.review.title"), |ui| {
        look::note(ui, t("truth.review.subtitle"));
        let mut again = false;
        let found = shell.here.pages.review.found.draw(ui, &mut again);
        if again {
            load(shell);
        }
        if let Some(found) = found {
            list(ui, shell, &found);
        }
        notes(ui, shell);
    });
}

/// Keys work while nobody types and no window lies over the page.
pub fn keys(ctx: &Context, shell: &mut Shell) {
    if shell.is_covered() || ctx.ime_area.is_some() || ctx.input.modifiers.command {
        return;
    }
    let Some(found) = shell.here.pages.review.found.get() else {
        return;
    };
    let later = later(shell);
    let shown: Vec<&str> = found
        .iter()
        .map(|item| item.node.id.as_str())
        .filter(|id| !later.contains(*id))
        .collect();
    if shown.is_empty() {
        return;
    }
    let chosen = shell.here.pages.review.chosen.clone();
    let at = shown.iter().position(|id| Some(*id) == chosen.as_deref());
    let next = |step: isize| {
        let at = at
            .map_or(0, |at| at.saturating_add_signed(step))
            .min(shown.len() - 1);
        Some(shown[at].to_string())
    };
    let typed = |letter: char| ctx.input.key_once(Key::Char(letter));
    if typed('j') {
        choose(shell, next(1));
    } else if typed('k') {
        choose(shell, next(-1));
    } else if let Some(at) = at {
        if typed('a') {
            decide(shell, shown[at], true);
        } else if typed('r') {
            decide(shell, shown[at], false);
        } else if typed('l') {
            set_aside(shell, shown[at]);
        }
    }
}

fn list(ui: &mut Ui, shell: &mut Shell, found: &[ReviewItem]) {
    let later = later(shell);
    let shown: Vec<&ReviewItem> = found
        .iter()
        .filter(|i| !later.contains(&i.node.id))
        .collect();
    let hidden = found.len() - shown.len();
    if shown.is_empty() {
        look::note(ui, t("truth.review.empty"));
    }
    let chosen = shell.here.pages.review.chosen.clone();
    let at = shown
        .iter()
        .position(|i| Some(&i.node.id) == chosen.as_ref());
    for item in &shown {
        let is_open = chosen.as_ref() == Some(&item.node.id);
        let kind = words::named("kind", item.node.kind.as_str());
        let captured = tf("truth.review.captured", &[&ago(item.captured_at)]);
        let color = super::region_color(item.node.kind.region());
        if look::entry(
            ui,
            color,
            &item.node.title,
            &format!("{kind} · {captured}"),
            "",
        ) {
            choose(shell, (!is_open).then(|| item.node.id.clone()));
        }
        if is_open {
            decision(ui, shell, item);
        }
    }
    if !shown.is_empty() {
        look::small(
            ui,
            t(if at.is_some() {
                "truth.review.keys"
            } else {
                "truth.review.hint"
            }),
        );
    }
    if hidden > 0 {
        look::line(
            ui,
            |ui| {
                look::small(ui, &tf("truth.review.aside", &[&hidden]));
            },
            |ui| {
                if look::small_button(ui, t("truth.review.bringBack")) {
                    super::keep_for(shell, "later", Value::Null);
                    count(shell);
                }
            },
        );
    }
}

fn decision(ui: &mut Ui, shell: &mut Shell, item: &ReviewItem) {
    let id = &item.node.id;
    ui.scope_id(Id::new(id), |ui| {
        ui.spacing = 8.0;
        ui.label(&item.node.content);
        if let Some(file) = &item.node.file_path {
            look::small(ui, &format!("{}: {file}", t("detail.file")));
        }
        let mine = &mut shell.here.pages.review;
        look::field(ui, t("truth.review.reason"), &mut mine.reason, "");
        let kinds = KINDS.map(|k| t(&format!("truth.review.kind.{k}")));
        let mut names = vec![t("truth.review.kindChoose")];
        names.extend(kinds);
        look::choose(ui, t("truth.review.evidence"), &mut mine.kind, &names);
        look::field(ui, t("truth.review.ref"), &mut mine.reference, "");
        if !mine.wrong.is_empty() {
            look::wrong(ui, t(mine.wrong));
        }
        let busy = mine.busy;
        ui.add_enabled(!busy, |ui| {
            ui.horizontal(|ui| {
                if look::main_button(ui, t("truth.review.approve")) {
                    decide(shell, id, true);
                }
                if look::danger_button(ui, t("truth.review.reject")) {
                    decide(shell, id, false);
                }
                if look::small_button(ui, t("truth.review.later")) {
                    set_aside(shell, id);
                }
            });
        });
    });
}
