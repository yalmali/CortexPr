//! Snapshots of the project folder, going back to one, and recorded checks.

use cortex_core::checkpoint::{
    CheckpointInfo, RollbackOutcome, RollbackPreview, RollbackStatus, Verification,
};
use rust_glass::prelude::*;

use super::{Found, ago, number};
use crate::look;
use crate::shell::Shell;
use crate::value::Read;
use crate::when::when;
use crate::words::{self, t, tf};

const LIMIT: usize = 100;
const LONGEST: usize = 120;

#[derive(Default)]
pub struct State {
    found: Found<Vec<CheckpointInfo>>,
    checks: Found<Vec<Verification>>,
    label: String,
    creating: bool,
    /// The one to go back to, while that is asked.
    chosen: Option<CheckpointInfo>,
    pub asking: bool,
    keep_new: bool,
    going_back: bool,
    done: Option<RollbackOutcome>,
    /// What going back would change, and the lines of the file looked at.
    preview: Found<RollbackPreview>,
    file: String,
    lines: Found<Option<String>>,
}

pub fn load(shell: &mut Shell) {
    super::allowed::load(shell);
    shell.read(
        "checkpoints",
        |p| &mut p.checkpoints.found,
        |store, project| store.list_checkpoints(project, LIMIT),
    );
    shell.read(
        "verifications",
        |p| &mut p.checkpoints.checks,
        |store, project| store.list_verifications(project, LIMIT),
    );
}

fn create(shell: &mut Shell) {
    let mine = &mut shell.here.pages.checkpoints;
    mine.creating = true;
    let label: String = mine.label.trim().chars().take(LONGEST).collect();
    shell.with_project_or(
        "create_checkpoint",
        move |store, project| {
            let label = Some(label.as_str()).filter(|l| !l.is_empty());
            store.create_checkpoint(project, label, "manual")
        },
        |shell, result| {
            let mine = &mut shell.here.pages.checkpoints;
            mine.creating = false;
            match result {
                Ok(made) => {
                    mine.label.clear();
                    shell.say(tf("checkpoints.created", &[&made.label]));
                    load(shell);
                }
                Err(why) => shell.say(super::problem(&why)),
            }
        },
    );
}

fn ask(shell: &mut Shell, one: &CheckpointInfo) {
    let mine = &mut shell.here.pages.checkpoints;
    mine.chosen = Some(one.clone());
    mine.keep_new = false;
    mine.asking = true;
    mine.file.clear();
    mine.preview.read = None;
    preview(shell);
}

fn preview(shell: &mut Shell) {
    let Some(chosen) = &shell.here.pages.checkpoints.chosen else {
        return;
    };
    let id = chosen.id.clone();
    shell.read(
        "preview_rollback",
        |p| &mut p.checkpoints.preview,
        move |store, project| store.preview_rollback(project, &id),
    );
}

fn look_at(shell: &mut Shell, path: String) {
    let mine = &mut shell.here.pages.checkpoints;
    let Some(chosen) = &mine.chosen else { return };
    let id = chosen.id.clone();
    mine.file = path.clone();
    mine.lines.read = None;
    shell.read(
        "preview_rollback_file",
        |p| &mut p.checkpoints.lines,
        move |store, project| store.preview_rollback_file(project, &id, &path),
    );
}

/// Every file that going back would touch; one pressed shows its lines.
fn files(ui: &mut Ui, shell: &mut Shell) {
    let mut again = false;
    let mine = &shell.here.pages.checkpoints;
    let mut chosen = None;
    if let Some(found) = mine.preview.draw(ui, &mut again) {
        let removed: &[String] = match mine.keep_new {
            true => &[],
            false => &found.would_remove,
        };
        if found.would_restore.is_empty() && removed.is_empty() {
            look::note(ui, t("checkpoints.previewNothing"));
        }
        for (key, list) in [
            ("checkpoints.previewRestore", &found.would_restore[..]),
            ("checkpoints.previewRemove", removed),
        ] {
            if list.is_empty() {
                continue;
            }
            look::strong(ui, &tf(key, &[&list.len()]));
            for path in list {
                let is_shown = *path == mine.file;
                let icon = if is_shown {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                };
                if look::row(ui, icon, path, is_shown) {
                    chosen = Some(if is_shown {
                        String::new()
                    } else {
                        path.clone()
                    });
                }
                if is_shown {
                    lines(ui, &mine.lines, &mut chosen, path);
                }
            }
        }
        if !found.retained.is_empty() {
            ui.collapsing(
                &tf("checkpoints.previewStays", &[&found.retained.len()]),
                |ui| look::pre(ui, "stays", &found.retained.join("\n")),
            );
        }
    }
    match chosen {
        Some(path) if path.is_empty() => shell.here.pages.checkpoints.file.clear(),
        Some(path) => look_at(shell, path),
        None if again => preview(shell),
        None => {}
    }
}

fn lines(ui: &mut Ui, found: &Found<Option<String>>, chosen: &mut Option<String>, path: &str) {
    let mut again = false;
    if let Some(found) = found.draw(ui, &mut again) {
        match found.as_deref() {
            None => _ = look::note(ui, t("checkpoints.previewNoText")),
            Some("") => _ = look::note(ui, t("checkpoints.previewRights")),
            Some(text) => look::difference(ui, "rollback lines", text),
        }
    }
    if again {
        *chosen = Some(path.to_string());
    }
}

fn go_back(shell: &mut Shell) {
    let mine = &mut shell.here.pages.checkpoints;
    let Some(chosen) = mine.chosen.clone().filter(|_| !mine.going_back) else {
        return;
    };
    mine.going_back = true;
    let remove_new = !mine.keep_new;
    shell.with_project_or(
        "rollback_checkpoint",
        move |store, project| store.rollback_checkpoint(project, &chosen.id, remove_new),
        |shell, result| {
            let mine = &mut shell.here.pages.checkpoints;
            mine.going_back = false;
            mine.asking = false;
            match result {
                Ok(done) => {
                    mine.done = Some(done);
                    load(shell);
                }
                Err(why) => shell.say(super::problem(&why)),
            }
        },
    );
}

pub fn window(ctx: &mut Context, shell: &mut Shell) {
    let mut open = shell.here.pages.checkpoints.asking;
    let mut yes = false;
    let mut close = false;
    let height = (ctx.screen.height() - 430.0).clamp(120.0, 420.0);
    modal(ctx, Id::new("go back"), &mut open, 640.0, |ui| {
        let mine = &mut shell.here.pages.checkpoints;
        let Some(chosen) = &mine.chosen else { return };
        look::title_text(ui, t("checkpoints.modalTitle"));
        ui.label(&tf("checkpoints.modalBody", &[&chosen.label]));
        look::note(ui, t("checkpoints.modalRecovery"));
        let mut remove = !mine.keep_new;
        ui.add(Toggle::new(&mut remove).label(t("checkpoints.modalRemoveCreated")));
        mine.keep_new = !remove;
        look::small(ui, t("checkpoints.modalRemoveHint"));
        let busy = mine.going_back;
        let area = ScrollArea::new().id("back files").height(height);
        area.show(ui, |ui| {
            ui.spacing = 4.0;
            files(ui, shell);
        });
        ui.horizontal_right(|ui| {
            ui.add_enabled(!busy, |ui| {
                close = look::small_button(ui, t("checkpoints.modalKeep"));
                yes = look::danger_button(ui, t("checkpoints.modalConfirm"));
            });
            if busy {
                ui.spinner();
            }
        });
    });
    let mine = &mut shell.here.pages.checkpoints;
    mine.asking &= open && !close;
    if yes {
        go_back(shell);
    }
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    super::heading(ui, t("checkpoints.title"), t("checkpoints.subtitle"));
    if let Some(done) = &shell.here.pages.checkpoints.done
        && outcome(ui, done)
    {
        shell.here.pages.checkpoints.done = None;
    }
    if super::root(shell).is_none() {
        look::section(ui, t("checkpoints.noRootTitle"), |ui| {
            look::note(ui, t("checkpoints.noRootDesc"));
            if look::main_button(ui, t("onboarding.openBtn")) {
                shell.here.start.open = true;
            }
        });
    } else {
        look::section(ui, t("checkpoints.createTitle"), |ui| {
            look::note(ui, t("checkpoints.explainer"));
            let mine = &mut shell.here.pages.checkpoints;
            let hint = t("checkpoints.labelPlaceholder");
            look::field(ui, t("checkpoints.label"), &mut mine.label, hint);
            let busy = mine.creating;
            ui.add_enabled(!busy, |ui| {
                let text = if busy {
                    "checkpoints.creating"
                } else {
                    "checkpoints.create"
                };
                if look::main_button(ui, t(text)) {
                    create(shell);
                }
            });
        });
    }
    look::section(ui, t("checkpoints.listTitle"), |ui| {
        look::small(ui, t("checkpoints.listSubtitle"));
        let mut again = false;
        if let Some(found) = shell.here.pages.checkpoints.found.draw(ui, &mut again) {
            timeline(ui, shell, &found);
        }
        if again {
            load(shell);
        }
    });
    if super::root(shell).is_some() {
        super::allowed::show(ui, shell);
    }
    look::section(ui, t("checkpoints.verificationsTitle"), |ui| {
        look::small(ui, t("checkpoints.verificationsSubtitle"));
        let mut again = false;
        if let Some(found) = shell.here.pages.checkpoints.checks.draw(ui, &mut again) {
            checks(ui, &found);
        }
        if again {
            load(shell);
        }
    });
}

/// What going back did; tells when it was read.
fn outcome(ui: &mut Ui, done: &RollbackOutcome) -> bool {
    let title = match done.status {
        RollbackStatus::Complete => "checkpoints.resultTitle",
        RollbackStatus::Incomplete => "checkpoints.resultIncomplete",
        RollbackStatus::Failed => "checkpoints.resultFailed",
    };
    let mut close = false;
    look::card(
        ui,
        t(title),
        |ui| close = look::small_button(ui, t("common.dismiss")),
        |ui| {
            let counts = [
                ("checkpoints.resultRestored", done.restored_count),
                ("checkpoints.resultUnchanged", done.unchanged_count),
                ("checkpoints.resultRemoved", done.removed_created_count),
                ("checkpoints.resultSkipped", done.skipped_count),
            ];
            let counts = counts.map(|(key, n)| tf(key, &[&n]));
            ui.label(&counts.join(" · "));
            if !done.recovery_checkpoint_id.is_empty() {
                let id = &done.recovery_checkpoint_id;
                look::small(ui, &tf("checkpoints.resultRecovery", &[id]));
            }
            for (id, key, list) in [
                ("back errors", "checkpoints.resultErrors", &done.errors),
                (
                    "back warnings",
                    "checkpoints.resultWarnings",
                    &done.warnings,
                ),
                (
                    "back removed",
                    "checkpoints.resultRemovedPaths",
                    &done.removed_created_paths,
                ),
            ] {
                if !list.is_empty() {
                    look::strong(ui, t(key));
                    look::pre(ui, id, &list.join("\n"));
                }
            }
        },
    );
    close
}

fn timeline(ui: &mut Ui, shell: &mut Shell, found: &[CheckpointInfo]) {
    if found.is_empty() {
        look::strong(ui, t("checkpoints.empty"));
        look::note(ui, t("checkpoints.emptyDesc"));
    }
    let has_root = super::root(shell).is_some();
    for (at, one) in found.iter().enumerate() {
        if at > 0 {
            ui.separator();
        }
        let kind = match one.kind.as_str() {
            "manual" => "checkpoints.kind.manual",
            "recovery" => "checkpoints.kind.recovery",
            _ => "checkpoints.kind.other",
        };
        let mut about = vec![
            t(kind).to_string(),
            format!("{} ({})", when(one.created_at), ago(one.created_at)),
            tf("checkpoints.files", &[&number(one.file_count)]),
            words::size(one.byte_count.max(0) as u64),
        ];
        if one.meta["newFiles"].is_number() {
            let size = words::size(one.meta.count("newBytes"));
            about.push(tf(
                "checkpoints.newCopies",
                &[&one.meta.count("newFiles"), &size],
            ));
        }
        let skipped = one.meta.count("skippedLarge");
        look::line(
            ui,
            |ui| {
                look::strong(ui, &one.label);
                look::small(ui, &about.join(" · "));
                if skipped > 0 {
                    look::small(ui, &tf("checkpoints.skippedLarge", &[&skipped]));
                }
            },
            |ui| {
                ui.add_enabled(has_root, |ui| {
                    if look::small_button(ui, t("checkpoints.rollback")) {
                        ask(shell, one);
                    }
                });
            },
        );
    }
}

fn checks(ui: &mut Ui, found: &[Verification]) {
    if found.is_empty() {
        look::strong(ui, t("checkpoints.verificationsEmpty"));
        look::note(ui, t("checkpoints.verificationsEmptyDesc"));
    }
    for check in found {
        let color = match check.result.as_str() {
            "pass" => look::GREEN,
            "no_evidence" => look::AMBER,
            _ => look::RED,
        };
        let mut about = vec![
            words::named("verifications.result", &check.result),
            ago(check.created_at),
        ];
        if check.auto_reverted {
            about.push(t("verifications.autoReverted").into());
        }
        if let Some(id) = &check.checkpoint_id {
            about.push(tf("verifications.checkpoint", &[id]));
        }
        let details = [&check.command, &check.notes, &check.rollback_summary];
        let details = details.into_iter().flatten().filter(|d| !d.is_empty());
        let details: Vec<&str> = details.map(String::as_str).collect();
        look::fact(
            ui,
            color,
            &check.name,
            &about.join(" · "),
            &details.join("\n"),
        );
    }
}
