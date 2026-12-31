//! Earlier sessions of the agents in this project, told step by step.

use cortex_core::checkpoint::project_root;
use cortex_core::sessions::{Records, Session, Step, StepKind, session_steps, sessions};
use rust_glass::prelude::*;

use super::{Found, ago};
use crate::look;
use crate::shell::Shell;
use crate::when::when;
use crate::words::{t, tf};

const SHOWN: usize = 20;
/// Steps drawn at once; the newest ones come first.
const PAGE: usize = 100;

#[derive(Default)]
pub struct State {
    list: Found<Vec<Session>>,
    chosen: Option<Session>,
    steps: Found<Vec<Step>>,
    more: usize,
}

fn records(shell: &Shell) -> Records {
    let from = &shell.here.pages.usage.sources;
    Records {
        claude: from.claude.clone(),
        open_code: from.open_code.clone(),
    }
}

pub fn load(shell: &mut Shell) {
    let Some(project) = shell.here.project.as_ref().map(|p| p.id.clone()) else {
        return;
    };
    let from = records(shell);
    let mine = &mut shell.here.pages.sessions;
    mine.chosen = None;
    let asked = mine.list.ask();
    shell.with_own_store(
        "sessions",
        move |store| {
            let root = project_root(&store.require_project(&project)?)?;
            sessions(&from, &root, SHOWN)
        },
        move |shell, result| shell.here.pages.sessions.list.take(asked, result),
    );
}

fn open(shell: &mut Shell, one: Session) {
    let Some(project) = shell.here.project.as_ref().map(|p| p.id.clone()) else {
        return;
    };
    let from = records(shell);
    let id = one.id.clone();
    let mine = &mut shell.here.pages.sessions;
    mine.chosen = Some(one);
    mine.more = 0;
    mine.steps.read = None;
    let asked = mine.steps.ask();
    shell.with_own_store(
        "session_steps",
        move |store| {
            let root = project_root(&store.require_project(&project)?)?;
            session_steps(&from, &root, &id)
        },
        move |shell, result| shell.here.pages.sessions.steps.take(asked, result),
    );
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    if shell.here.project.is_none() {
        return;
    }
    look::section(ui, t("sessions.title"), |ui| {
        look::note(ui, t("sessions.text"));
        if let Some(one) = shell.here.pages.sessions.chosen.clone() {
            told(ui, shell, one);
            return;
        }
        let mut again = false;
        let found = shell.here.pages.sessions.list.draw(ui, &mut again);
        if again {
            load(shell);
        }
        let Some(found) = found else { return };
        if found.is_empty() {
            look::note(ui, t("sessions.none"));
        }
        for one in found.iter() {
            let title = if one.title.is_empty() {
                &one.id
            } else {
                &one.title
            };
            if look::row(ui, Icon::ChevronRight, title, false) {
                open(shell, one.clone());
            }
            ui.padded(vec2(32.0, 0.0), |ui| {
                look::small(ui, &format!("{} · {}", one.program, ago(one.at)));
            });
        }
    });
}

fn told(ui: &mut Ui, shell: &mut Shell, one: Session) {
    look::line(
        ui,
        |ui| {
            look::strong(ui, &one.title);
            look::small(ui, &format!("{} · {}", one.program, when(one.at)));
        },
        |ui| {
            if look::small_button(ui, t("sessions.back")) {
                shell.here.pages.sessions.chosen = None;
            }
        },
    );
    let mut again = false;
    let steps = shell.here.pages.sessions.steps.draw(ui, &mut again);
    if again {
        open(shell, one);
    }
    let Some(steps) = steps else { return };
    let count = |wanted: fn(&Step) -> bool| steps.iter().filter(|s| wanted(s)).count();
    let sums = [
        count(|s| s.kind == StepKind::Asked),
        count(|s| s.kind == StepKind::Ran),
        count(|s| s.kind == StepKind::Changed),
        count(|s| s.failed),
    ];
    let [asked, ran, changed, failed] = &sums;
    look::small(ui, &tf("sessions.sums", &[asked, ran, changed, failed]));
    let shown = PAGE * (shell.here.pages.sessions.more + 1);
    for step in steps.iter().rev().take(shown) {
        let (key, color) = match step.kind {
            StepKind::Asked => ("sessions.asked", look::SKY),
            StepKind::Said => ("sessions.said", look::VIOLET),
            StepKind::Ran => ("sessions.ran", look::AMBER),
            StepKind::Changed => ("sessions.changed", look::GREEN),
            StepKind::Read => ("sessions.read", look::GRAY),
            StepKind::Used => ("sessions.used", look::GRAY),
            StepKind::Compacted => ("sessions.compacted", look::GRAY),
        };
        let state = if step.failed {
            t("sessions.failed")
        } else {
            ""
        };
        let color = if step.failed { look::RED } else { color };
        let text = format!("{} · {}", when(step.at), step.text);
        look::fact(ui, color, t(key), state, &text);
    }
    if steps.len() > shown && look::small_button(ui, t("sessions.more")) {
        shell.here.pages.sessions.more += 1;
    }
}
