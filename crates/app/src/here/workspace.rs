//! What lies in the project folder and should not be there.

use cortex_core::hygiene::{CleanOutcome, HygieneIssue, HygieneReport};
use rust_glass::prelude::*;

use super::{Found, ago, number};
use crate::look;
use crate::shell::Shell;
use crate::words::{self, t, tf};

const SHOWN: usize = 200;
const GROUPS: [(&str, &str); 4] = [
    ("secret", "workspace.groupSecret"),
    ("risk", "workspace.groupRisk"),
    ("junk", "workspace.groupJunk"),
    ("untracked", "workspace.groupUntracked"),
];

#[derive(Default)]
pub struct State {
    found: Found<HygieneReport>,
    tab: usize,
    cleaned: Option<CleanOutcome>,
}

/// A kind that a newer core knows and this window does not is a risk.
fn group(issue: &HygieneIssue) -> &'static str {
    match issue.kind.as_str() {
        "secret" | "sensitive_file" => "secret",
        "junk" => "junk",
        "untracked" => "untracked",
        _ => "risk",
    }
}

pub fn scan(shell: &mut Shell) {
    if super::root(shell).is_some() {
        shell.read(
            "hygiene_scan",
            |p| &mut p.workspace.found,
            |store, project| store.hygiene_scan(project),
        );
    }
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    super::heading(ui, t("workspace.title"), t("workspace.subtitle"));
    if super::root(shell).is_none() {
        look::section(ui, t("workspace.noRootTitle"), |ui| {
            look::note(ui, t("workspace.noRootDesc"));
            if look::main_button(ui, t("onboarding.openBtn")) {
                shell.here.start.open = true;
            }
        });
        return;
    }
    if let Some(cleaned) = &shell.here.pages.workspace.cleaned {
        look::panel(ui, |ui| {
            look::strong(
                ui,
                &tf("workspace.cleanedBanner", &[&cleaned.removed_count]),
            );
            if !cleaned.failed.is_empty() {
                look::wrong(ui, t("workspace.cleanErrors"));
                look::pre(ui, "failed", &cleaned.failed.join("\n"));
            }
        });
    }
    let mut again = false;
    let found = shell.here.pages.workspace.found.draw(ui, &mut again);
    if let Some(found) = found {
        summary(ui, shell, &found, &mut again);
        issues(ui, shell, &found);
    }
    if again {
        shell.here.pages.workspace.cleaned = None;
        scan(shell);
    }
}

fn summary(ui: &mut Ui, shell: &mut Shell, found: &HygieneReport, again: &mut bool) {
    let mut clean = false;
    let busy = shell.work.is_busy();
    look::card(
        ui,
        &found.root,
        |ui| {
            ui.add_enabled(!busy, |ui| {
                *again |= look::small_button(ui, t("workspace.scan"));
            });
            ui.add_enabled(!busy && found.cleanable_count > 0, |ui| {
                clean = look::danger_button(ui, t("workspace.clean"));
            });
        },
        |ui| {
            let count = |n: usize| number(n as i64);
            super::figures(
                ui,
                &[
                    (
                        count(found.scanned_files),
                        t("workspace.stat.scanned"),
                        look::SKY,
                    ),
                    (
                        count(found.junk_count),
                        t("workspace.stat.junk"),
                        look::AMBER,
                    ),
                    (
                        count(found.secret_count),
                        t("workspace.stat.secrets"),
                        look::RED,
                    ),
                    (
                        count(found.untracked_count),
                        t("workspace.stat.untracked"),
                        look::VIOLET,
                    ),
                ],
            );
            let cleanable = match found.cleanable_count {
                0 => t("workspace.noCleanable").to_string(),
                n => tf("workspace.cleanableSummary", &[&n]),
            };
            let scanned = tf("workspace.lastScanned", &[&ago(found.scanned_at)]);
            look::small(ui, &format!("{scanned} · {cleanable}"));
            look::note(ui, t("workspace.notice"));
            if found.truncated {
                look::wrong(ui, t("workspace.truncated"));
            }
        },
    );
    if clean {
        let paths = found
            .issues
            .iter()
            .filter(|i| i.cleanable)
            .map(|i| i.path.as_str());
        let mut paths: Vec<&str> = paths.collect();
        let count = paths.len();
        paths.truncate(12);
        if count > paths.len() {
            paths.push("…");
        }
        let body = tf("workspace.cleanBody", &[&count]);
        let list = format!("{}:\n{}", t("workspace.cleanPaths"), paths.join("\n"));
        shell.confirm(
            format!("{body}\n\n{list}"),
            t("workspace.cleanConfirm"),
            |shell| {
                shell.with_project(
                    "hygiene_clean",
                    |store, project| store.hygiene_clean_junk(project),
                    |shell, cleaned| {
                        shell.say(tf("workspace.cleaned", &[&cleaned.removed_count]));
                        shell.here.pages.workspace.cleaned = Some(cleaned);
                        scan(shell);
                    },
                );
            },
        );
    }
}

fn issues(ui: &mut Ui, shell: &mut Shell, found: &HygieneReport) {
    look::panel(ui, |ui| {
        if found.issues.is_empty() {
            look::strong(ui, t("workspace.emptyIssuesTitle"));
            look::note(ui, t("workspace.emptyIssuesDesc"));
            return;
        }
        let count = |name: &str| found.issues.iter().filter(|i| group(i) == name).count();
        let mut names = vec![format!(
            "{} ({})",
            t("workspace.tab.all"),
            found.issues.len()
        )];
        names.extend(
            GROUPS.iter().map(|(name, _)| {
                format!("{} ({})", t(&format!("workspace.tab.{name}")), count(name))
            }),
        );
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let tab = &mut shell.here.pages.workspace.tab;
        look::tabs(ui, tab, &names);
        let tab = *tab;
        if tab > 0 && count(GROUPS[tab - 1].0) == 0 {
            look::note(ui, t("workspace.emptyFiltered"));
        }
        for (at, (name, title)) in GROUPS.into_iter().enumerate() {
            let list = found.issues.iter().filter(|i| group(i) == name);
            if (tab != 0 && tab != at + 1) || count(name) == 0 {
                continue;
            }
            look::strong(ui, t(title));
            for issue in list.take(SHOWN) {
                one(ui, issue);
            }
            if count(name) > SHOWN {
                look::small(ui, &tf("code.more", &[&(count(name) - SHOWN)]));
            }
        }
    });
}

fn one(ui: &mut Ui, issue: &HygieneIssue) {
    let color = match issue.severity.as_str() {
        "high" => look::RED,
        "medium" => look::AMBER,
        _ => look::SKY,
    };
    let mut about = vec![
        words::named("workspace.severity", &issue.severity),
        words::named("workspace.kind", &issue.kind),
    ];
    if issue.cleanable {
        about.push(t("workspace.cleanable").into());
    }
    look::fact(ui, color, &issue.path, &about.join(" · "), &issue.detail);
}
