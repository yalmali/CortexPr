//! Tries out which memories an agent would get for a task.

use std::sync::Arc;

use cortex_core::context::{ContextPack, ContextPackOptions, SelectionReason};
use rust_glass::prelude::*;
use serde_json::Value;

use super::{Found, ago, number};
use crate::look;
use crate::shell::Shell;
use crate::value::Read;
use crate::when::when;
use crate::words::{self, t, tf};

const BUDGETS: [usize; 5] = [400, 800, 1200, 2000, 4000];
const LONGEST: usize = 1000;
const COLORS: [Color; 6] = [
    Color::hex(0x22d3ee),
    Color::hex(0x8b5cf6),
    Color::hex(0xf43f5e),
    Color::hex(0x3b82f6),
    Color::hex(0xf59e0b),
    Color::hex(0xf472b6),
];

pub struct State {
    task: String,
    budget: f32,
    files: String,
    wrong: bool,
    busy: bool,
    pack: Option<Arc<ContextPack>>,
    history: Found<Vec<Value>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            task: String::new(),
            budget: 1200.0,
            files: String::new(),
            wrong: false,
            busy: false,
            pack: None,
            history: Found::default(),
        }
    }
}

pub fn load(shell: &mut Shell) {
    shell.read(
        "context_history",
        |p| &mut p.lab.history,
        |store, project| store.list_context_packs(project, 8),
    );
}

/// Names of files, one after the other with commas or on lines of their own.
fn files(typed: &str) -> Vec<String> {
    let list = typed
        .split([',', '\n'])
        .map(str::trim)
        .filter(|f| !f.is_empty());
    list.map(str::to_string).collect()
}

fn build(shell: &mut Shell) {
    let mine = &mut shell.here.pages.lab;
    let task: String = mine.task.trim().chars().take(LONGEST).collect();
    mine.wrong = task.is_empty();
    if mine.wrong || mine.busy {
        return;
    }
    mine.busy = true;
    let (budget, files) = (mine.budget as usize, files(&mine.files));
    shell.with_project_or(
        "context_preview",
        move |store, project| {
            // A trial leaves nothing behind.
            let options = ContextPackOptions {
                record: false,
                include_code: true,
                include_skills: true,
                explain: true,
            };
            store.build_context_pack_with(project, &task, budget, &files, &options)
        },
        |shell, result| {
            let mine = &mut shell.here.pages.lab;
            mine.busy = false;
            match result {
                Ok(pack) => mine.pack = Some(Arc::new(pack)),
                Err(why) => shell.say(super::problem(&why)),
            }
        },
    );
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    super::heading(ui, t("context.title"), t("context.subtitle"));
    let mut go = false;
    look::panel(ui, |ui| {
        let mine = &mut shell.here.pages.lab;
        look::area(ui, t("context.task"), &mut mine.task, 3);
        if mine.wrong && mine.task.trim().is_empty() {
            look::wrong(ui, t("context.taskRequired"));
        }
        if mine.task.is_empty() {
            look::small(ui, t("context.exampleLabel"));
            ui.spacing = 2.0;
            for example in ["context.example1", "context.example2", "context.example3"] {
                if look::row(ui, Icon::ChevronRight, t(example), false) {
                    mine.task = t(example).into();
                }
            }
            ui.spacing = 10.0;
        }
        let budget = number(mine.budget as i64);
        let about = tf("context.budgetEstimate", &[&budget]);
        look::small(ui, &format!("{}: {about}", t("context.budget")));
        let width = ui.available_width();
        let slider = Slider::new(&mut mine.budget, 200.0..=4000.0).step(100.0);
        let slider = ui.add(slider.width(width));
        ui.ctx.access_label(slider.id, t("context.budget"));
        let names = BUDGETS.map(|b| number(b as i64));
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let now = BUDGETS.iter().position(|b| *b as f32 == mine.budget);
        ui.horizontal(|ui| {
            for (at, name) in names.iter().enumerate() {
                let button = Button::new(name).small().selected(now == Some(at));
                if ui.add(button).clicked() {
                    mine.budget = BUDGETS[at] as f32;
                }
            }
        });
        look::field(
            ui,
            t("context.focus"),
            &mut mine.files,
            t("context.focusPlaceholder"),
        );
        look::small(ui, t("context.focusHint"));
        let busy = mine.busy;
        ui.add_enabled(!busy, |ui| {
            go = look::main_button(
                ui,
                t(if busy {
                    "context.building"
                } else {
                    "context.build"
                }),
            );
        });
    });
    if go {
        build(shell);
    }
    match shell.here.pages.lab.pack.clone() {
        Some(pack) => result(ui, &pack),
        None => look::section(ui, t("context.emptyTitle"), |ui| {
            look::note(ui, t("context.emptyDesc"));
        }),
    }
    history(ui, shell);
    look::folded(ui, t("context.howTitle"), |ui| {
        for at in 1..=5 {
            look::note(ui, &format!("{at}. {}", t(&format!("context.how{at}"))));
        }
    });
}

fn result(ui: &mut Ui, pack: &ContextPack) {
    let saved = match pack.naive_tokens_est {
        0 => 0.0,
        naive => (1.0 - pack.tokens_est as f64 / naive as f64).max(0.0) * 100.0,
    };
    let built = tf(
        "context.builtAt",
        &[&when(pack.created_at), &ago(pack.created_at)],
    );
    look::card(
        ui,
        t("context.result"),
        |ui| {
            if look::small_button(ui, t("context.copy")) {
                ui.ctx.copy_text(&pack.text);
                ui.ctx.toast(Some(Icon::Check), t("context.copied"));
            }
        },
        |ui| {
            look::small(ui, &built);
            let count = |n: usize| number(n as i64);
            super::figures(
                ui,
                &[
                    (count(pack.tokens_est), t("context.stat.tokens"), look::SKY),
                    (
                        count(pack.items_count),
                        t("context.stat.items"),
                        look::GREEN,
                    ),
                    (
                        count(pack.omitted_count),
                        t("context.stat.omitted"),
                        look::AMBER,
                    ),
                    (
                        count(pack.naive_tokens_est),
                        t("context.stat.naive"),
                        look::VIOLET,
                    ),
                    (
                        words::percent(saved / 100.0),
                        t("context.stat.saved"),
                        look::GREEN,
                    ),
                ],
            );
            let budget = count(pack.budget_tokens);
            let of = tf("context.stat.ofBudget", &[&budget]);
            let share = pack.tokens_est as f64 / pack.budget_tokens.max(1) as f64;
            look::measure(ui, t("context.stat.tokens"), share, &of);
            if let Some(reason) = &pack.abstain_reason {
                look::note(ui, reason);
            }
            look::strong(ui, t("context.composition"));
            if pack.sections.is_empty() {
                look::note(ui, t("context.noSections"));
            }
            for (at, section) in pack.sections.iter().enumerate() {
                let name = words::find(&format!("section.{}", section.name));
                let share = section.tokens_est as f64 / pack.tokens_est.max(1) as f64;
                let items = tf("context.itemCount", &[&section.items.len()]);
                let tokens = count(section.tokens_est);
                look::line(
                    ui,
                    |ui| {
                        ui.label(name.unwrap_or(&section.title));
                    },
                    |ui| {
                        look::small(ui, &format!("{items} · {tokens} {}", t("common.tokens")));
                    },
                );
                look::bar(ui, share, COLORS[at % COLORS.len()]);
            }
            ui.collapsing(t("context.whySelected"), |ui| {
                let items = pack.sections.iter().flat_map(|s| &s.items);
                for item in items.filter(|i| !i.selection_reasons.is_empty()) {
                    let mut why: Vec<String> = item
                        .selection_reasons
                        .iter()
                        .map(|reason| reason_text(*reason).to_string())
                        .collect();
                    why.push(tf("context.reason.budget", &[&item.tokens_est]));
                    if item
                        .provenance
                        .as_ref()
                        .is_some_and(|p| p.grade == "resolved")
                    {
                        why.push(t("context.reason.reference").into());
                    }
                    if item.stale == Some(true) {
                        why.push(t("context.reason.stale").into());
                    }
                    ui.label(&item.title);
                    look::small(ui, &why.join(" · "));
                }
            });
            look::pre(ui, "pack", &pack.text);
        },
    );
}

fn reason_text(reason: SelectionReason) -> &'static str {
    t(match reason {
        SelectionReason::TextMatch => "context.reason.textMatch",
        SelectionReason::Similarity => "context.reason.similarity",
        SelectionReason::FocusFile => "context.reason.focusFile",
        SelectionReason::TaskFile => "context.reason.taskFile",
    })
}

fn history(ui: &mut Ui, shell: &mut Shell) {
    look::section(ui, t("context.recentTitle"), |ui| {
        let mut again = false;
        let found = shell.here.pages.lab.history.draw(ui, &mut again);
        if again {
            load(shell);
        }
        let Some(found) = found else { return };
        if found.is_empty() {
            look::note(ui, t("context.recentEmpty"));
        }
        for item in found.iter() {
            let tokens = format!("{} {}", number(item.whole("tokensEst")), t("common.tokens"));
            let items = tf("context.itemCount", &[&item.whole("itemsCount")]);
            let about = format!("{tokens} · {items} · {}", ago(item.whole("createdAt")));
            if look::entry(ui, look::SKY, item.text("task"), &about, "") {
                let mine = &mut shell.here.pages.lab;
                mine.task = item.text("task").into();
                mine.budget = (item.real("budgetTokens") as f32).clamp(200.0, 4000.0);
                shell.say(t("context.recentLoaded"));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn files_are_taken_apart_at_commas_and_lines() {
        assert_eq!(super::files(" a.rs, b/c.rs\n\n,d"), ["a.rs", "b/c.rs", "d"]);
    }
}
