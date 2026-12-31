//! Checks that Cortex may run itself: allowed here by a person, run from here
//! or by an agent through their name.

use cortex_core::run_check::{AllowedCheck, CheckRun};
use rust_glass::prelude::*;

use super::Found;
use crate::look;
use crate::shell::Shell;
use crate::words::{self, t, tf};

#[derive(Default)]
pub struct State {
    found: Found<Vec<AllowedCheck>>,
    name: String,
    command: String,
    running: Option<String>,
    last: Option<CheckRun>,
}

pub fn load(shell: &mut Shell) {
    shell.read(
        "allowed_checks",
        |p| &mut p.allowed.found,
        |store, project| store.allowed_checks(project),
    );
}

fn allow(shell: &mut Shell) {
    let mine = &shell.here.pages.allowed;
    let (name, command) = (mine.name.clone(), mine.command.clone());
    shell.with_project(
        "allow_check",
        move |store, project| store.allow_check(project, &name, &command),
        |shell, ()| {
            let mine = &mut shell.here.pages.allowed;
            mine.name.clear();
            mine.command.clear();
            load(shell);
        },
    );
}

fn forbid(shell: &mut Shell, name: String) {
    shell.with_project(
        "forbid_check",
        move |store, project| store.forbid_check(project, &name),
        |shell, _| load(shell),
    );
}

/// On a connection of its own: a test run may take minutes.
fn run(shell: &mut Shell, name: String) {
    let Some(project) = shell.here.project.as_ref().map(|p| p.id.clone()) else {
        return;
    };
    let mine = &mut shell.here.pages.allowed;
    mine.running = Some(name.clone());
    mine.last = None;
    let ran_for = project.clone();
    shell.with_own_store(
        "run_check",
        move |store| store.run_check(&project, &name, None, None),
        move |shell, result| {
            if shell.here.project.as_ref().map(|p| &p.id) != Some(&ran_for) {
                return;
            }
            shell.here.pages.allowed.running = None;
            match result {
                Ok(run) => shell.here.pages.allowed.last = Some(run),
                Err(why) => shell.say(super::problem(&why)),
            }
            super::checkpoints::load(shell);
        },
    );
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    look::section(ui, t("allowed.title"), |ui| {
        look::note(ui, t("allowed.text"));
        let mut again = false;
        let found = shell.here.pages.allowed.found.draw(ui, &mut again);
        if again {
            load(shell);
        }
        for one in found.iter().flat_map(|f| f.iter()) {
            let busy = shell.here.pages.allowed.running.is_some();
            let (mut start, mut remove) = (false, false);
            look::line(
                ui,
                |ui| {
                    look::strong(ui, &one.name);
                    look::small(ui, &one.command);
                },
                |ui| {
                    ui.add_enabled(!busy, |ui| {
                        remove = look::small_button(ui, t("allowed.remove"));
                        start = look::small_button(ui, t("allowed.run"));
                    });
                },
            );
            if start {
                run(shell, one.name.clone());
            }
            if remove {
                forbid(shell, one.name.clone());
            }
        }
        let mine = &mut shell.here.pages.allowed;
        if let Some(name) = &mine.running {
            look::small(ui, &tf("allowed.running", &[name]));
            look::waits(ui);
        }
        if let Some(run) = &mine.last {
            let check = &run.outcome.verification;
            let color = match check.result.as_str() {
                "pass" => look::GREEN,
                "no_evidence" => look::AMBER,
                _ => look::RED,
            };
            let result = words::named("verifications.result", &check.result);
            let detail = check.notes.as_deref().unwrap_or_default();
            look::fact(ui, color, &check.name, &result, detail);
            if !run.output.is_empty() {
                look::pre(ui, "check output", &run.output);
            }
        }
        look::field(ui, t("allowed.name"), &mut mine.name, "test");
        look::field(ui, t("allowed.command"), &mut mine.command, "npm test");
        let ready = !mine.name.trim().is_empty() && !mine.command.trim().is_empty();
        ui.add_enabled(ready, |ui| {
            if look::main_button(ui, t("allowed.allow")) {
                allow(shell);
            }
        });
    });
}
