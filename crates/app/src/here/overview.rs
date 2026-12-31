//! What the project holds, what waits for the user, and where to go next.

use std::sync::Arc;

use cortex_core::api::{NodeLite, Overview, overview};
use cortex_core::integrations::{IntegrationPaths, integration_infos};
use cortex_core::review::ReviewItem;
use cortex_core::savings::{SavingsBucket, SavingsSummary};
use rust_glass::prelude::*;

use super::{Found, REGIONS, ago, at_least, compact, number, region_color, review};
use crate::look;
use crate::shell::{Page, Shell};
use crate::when::now_ms;
use crate::words::{self, t, tf};

const LIMIT: usize = 100;
const RECENT: usize = 8;
const SHOWN: usize = 12;

#[derive(Default)]
pub struct State {
    found: Found<Seen>,
    filter: usize,
}

struct Seen {
    whole: Overview,
    savings: SavingsSummary,
    events: Vec<Event>,
    failed: Option<String>,
    pending: Vec<String>,
    open_code_missing: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Memory,
    Check,
    Checkpoint,
}

struct Event {
    sort: Sort,
    at: i64,
    label: &'static str,
    title: String,
    bad: bool,
}

pub fn load(shell: &mut Shell) {
    let root = super::root(shell);
    shell.read(
        "overview",
        |p| &mut p.overview.found,
        move |store, project| {
            let reviews = store.review_queue(project, Some("all"), None, LIMIT)?;
            let pending = store.review_queue(project, Some("pending"), None, LIMIT)?;
            let checks = store.list_verifications(project, LIMIT)?;
            let checkpoints = store.list_checkpoints(project, LIMIT)?;
            let last = checks
                .first()
                .filter(|c| c.result == "fail" || c.result == "error");
            let failed = last.map(|c| c.name.clone());
            let mut events: Vec<Event> = reviews.iter().flat_map(of_review).collect();
            events.extend(checks.into_iter().map(|check| {
                let passed = check.result == "pass";
                Event {
                    sort: Sort::Check,
                    at: check.created_at,
                    label: if passed {
                        "activity.checkPassed"
                    } else {
                        "activity.checkFailed"
                    },
                    title: check.name,
                    bad: !passed,
                }
            }));
            events.extend(checkpoints.into_iter().map(|c| Event {
                sort: Sort::Checkpoint,
                at: c.created_at,
                label: "activity.checkpoint",
                title: c.label,
                bad: false,
            }));
            events.sort_by_key(|e| std::cmp::Reverse(e.at));
            let mut paths = IntegrationPaths::from_env();
            paths.project_root = root;
            let hosts = integration_infos(&paths);
            Ok(Seen {
                whole: overview(store, project)?,
                savings: store.savings_summary(project, 12)?,
                events,
                failed,
                pending: pending.into_iter().map(|item| item.node.id).collect(),
                open_code_missing: hosts
                    .iter()
                    .any(|h| h.target == "opencode" && !h.configured),
            })
        },
    );
}

fn of_review(item: &ReviewItem) -> Vec<Event> {
    let event = |at, label| Event {
        sort: Sort::Memory,
        at,
        label,
        title: item.node.title.clone(),
        bad: false,
    };
    let decided = if item.state == "approved" {
        "activity.approved"
    } else {
        "activity.rejected"
    };
    let mut all = vec![event(item.captured_at, "activity.captured")];
    all.extend(item.reviewed_at.map(|at| event(at, decided)));
    all
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    let name = shell
        .here
        .project
        .as_ref()
        .map_or("", |p| &p.name)
        .to_string();
    let part = match crate::when::local(now_ms()).hour() {
        0..5 => "night",
        5..12 => "morning",
        12..18 => "afternoon",
        _ => "evening",
    };
    look::small(ui, t(&format!("overview.greeting.{part}")));
    super::heading(ui, &name, t("overview.subtitle"));
    let mut again = false;
    let Some(seen) = shell.here.pages.overview.found.draw(ui, &mut again) else {
        if again {
            load(shell);
        }
        return;
    };
    super::usage::warning(ui, shell);
    next_steps(ui, shell, &seen);
    numbers(ui, &seen.whole);
    recent(ui, shell, &seen.whole.recent);
    quick(ui, shell, seen.open_code_missing);
    activity(ui, shell, &seen.events);
    regions(ui, &seen.whole);
    savings(ui, shell, &seen.savings);
    look::folded(ui, t("overview.howTitle"), |ui| {
        look::note(ui, t("overview.howSubtitle"));
        for step in 1..=4 {
            look::strong(
                ui,
                &format!("{step}. {}", t(&format!("overview.how{step}Title"))),
            );
            look::note(ui, t(&format!("overview.how{step}Desc")));
        }
    });
}

fn next_steps(ui: &mut Ui, shell: &mut Shell, seen: &Arc<Seen>) {
    let kept = super::kept_for(shell, "seen").as_i64();
    let since = kept.unwrap_or_else(|| {
        // The first visit is where "new" begins.
        super::keep_for(shell, "seen", now_ms().into());
        now_ms()
    });
    let later = review::later(shell);
    let waiting = seen
        .pending
        .iter()
        .filter(|id| !later.contains(*id))
        .count();
    let more = seen.pending.len() >= LIMIT;
    let task = seen
        .whole
        .recent
        .iter()
        .find(|n| n.kind == "task" && n.status == "open");

    let new = |sort, only_bad: bool| -> Vec<&str> {
        let list = seen
            .events
            .iter()
            .filter(|e| e.sort == sort && e.at > since);
        list.filter(|e| !only_bad || e.bad)
            .map(|e| e.title.as_str())
            .collect()
    };
    let recent = seen.whole.recent.iter();
    let memories = recent
        .filter(|n| n.updated_at > since)
        .map(|n| n.title.as_str());
    let changes = [
        ("next.newMemories", RECENT, memories.collect::<Vec<_>>()),
        ("next.newFailedChecks", LIMIT, new(Sort::Check, true)),
        ("next.newCheckpoints", LIMIT, new(Sort::Checkpoint, false)),
    ];
    let has_changes = changes.iter().any(|(.., titles)| !titles.is_empty());
    if seen.failed.is_none() && waiting == 0 && !more && task.is_none() && !has_changes {
        return;
    }
    let mut mark = false;
    look::card(
        ui,
        t("next.title"),
        |ui| mark = has_changes && look::small_button(ui, t("next.seen")),
        |ui| {
            if let Some(name) = &seen.failed
                && look::row(ui, Icon::Warning, &tf("next.failedCheck", &[name]), false)
            {
                shell.show(Page::Checkpoints);
            }
            if waiting > 0 || more {
                let count = format!("{waiting}{}", if more { "+" } else { "" });
                if look::row(ui, Icon::Check, &tf("next.reviews", &[&count]), false) {
                    shell.show(Page::Ledger);
                }
            }
            if let Some(task) = task
                && look::row(
                    ui,
                    Icon::ChevronRight,
                    &tf("next.task", &[&task.title]),
                    false,
                )
            {
                super::memory::open(shell, &task.id);
            }
            if has_changes {
                look::small(ui, t("next.sinceSeen"));
            }
            for (key, limit, titles) in &changes {
                if titles.is_empty() {
                    continue;
                }
                ui.label(&tf(key, &[&at_least(titles.len(), *limit)]));
                look::small(ui, &titles[..titles.len().min(3)].join(" · "));
            }
        },
    );
    if mark {
        super::keep_for(shell, "seen", now_ms().into());
    }
}

fn numbers(ui: &mut Ui, whole: &Overview) {
    let stats = &whole.stats;
    let truth = if stats.claims_total > 0 {
        tf(
            "overview.stat.truthSub",
            &[&stats.claims_verified, &stats.claims_total],
        )
    } else {
        t("overview.stat.truthEmpty").into()
    };
    let context = if stats.context_packs > 0 {
        tf("overview.stat.contextSub", &[&stats.context_packs])
    } else {
        t("overview.stat.contextEmpty").into()
    };
    let cards = [
        (
            "overview.stat.memories",
            number(stats.total_nodes),
            tf(
                "overview.stat.memoriesSub",
                &[&number(stats.total_edges), &stats.by_kind.len()],
            ),
            look::VIOLET,
        ),
        (
            "overview.stat.truth",
            words::percent(whole.verified_ratio),
            truth,
            look::GREEN,
        ),
        (
            "overview.stat.context",
            compact(whole.tokens_saved),
            context,
            look::SKY,
        ),
        (
            "overview.stat.safety",
            number(stats.checkpoints),
            tf(
                "overview.stat.safetySub",
                &[&stats.verifications, &stats.verifications_failed],
            ),
            look::AMBER,
        ),
    ];
    let columns = if ui.available_width() >= 720.0 { 4 } else { 2 };
    for row in cards.chunks(columns) {
        ui.grid(columns, 14.0, |ui, i| {
            let (title, value, about, color) = &row[i];
            look::panel(ui, |ui| {
                super::figure(ui, value, t(title), *color);
                look::small(ui, about);
            });
        });
    }
}

fn recent(ui: &mut Ui, shell: &mut Shell, list: &[NodeLite]) {
    let mut all = false;
    look::card(
        ui,
        t("overview.recentTitle"),
        |ui| {
            all = !list.is_empty() && look::small_button(ui, t("overview.recentViewAll"));
        },
        |ui| {
            if list.is_empty() {
                look::strong(ui, t("overview.recentEmpty"));
                look::note(ui, t("overview.recentEmptyDesc"));
                ui.horizontal(|ui| {
                    if look::main_button(ui, t("overview.quickMemory")) {
                        super::memory::add(shell);
                    }
                    if look::small_button(ui, t("overview.loadDemo")) {
                        super::start::demo(shell);
                    }
                });
            }
            ui.spacing = 4.0;
            for node in list {
                memory_row(ui, shell, node);
            }
        },
    );
    if all {
        shell.show(Page::Map);
    }
}

/// One memory in a list; a click opens it.
pub fn memory_row(ui: &mut Ui, shell: &mut Shell, node: &NodeLite) {
    let kind = words::named("kind", &node.kind);
    let state = words::named("status", &node.status);
    let about = format!("{kind} · {state} · {}", ago(node.updated_at));
    let color = region_color(&node.region);
    if look::entry(ui, color, &node.title, &about, &node.summary) {
        super::memory::open(shell, &node.id);
    }
}

fn quick(ui: &mut Ui, shell: &mut Shell, open_code_missing: bool) {
    type Then = fn(&mut Shell);
    let mut list: Vec<(Icon, &str, Then)> = vec![
        (Icon::Grid, "overview.quickContext", |s| s.show(Page::Lab)),
        (Icon::Plus, "overview.quickMemory", super::memory::add),
        (Icon::Folder, "overview.quickScan", |s| {
            s.show(Page::Workspace)
        }),
        (Icon::Star, "overview.quickSkills", |s| {
            super::settings::go(s, "skills")
        }),
        (Icon::Search, "overview.quickCode", |s| {
            super::settings::go(s, "code")
        }),
    ];
    if open_code_missing {
        list.insert(
            0,
            (Icon::Link, "overview.quickConnect", |s| s.show(Page::Tools)),
        );
    }
    look::section(ui, t("overview.quickTitle"), |ui| {
        ui.spacing = 4.0;
        for (icon, key, then) in list {
            if look::row(ui, icon, t(key), false) {
                then(shell);
            }
            ui.padded(vec2(32.0, 0.0), |ui| {
                look::small(ui, t(&format!("{key}Desc")))
            });
        }
    });
}

fn activity(ui: &mut Ui, shell: &mut Shell, events: &[Event]) {
    if events.is_empty() {
        return;
    }
    look::section(ui, t("activity.title"), |ui| {
        look::note(ui, t("activity.subtitle"));
        let filter = &mut shell.here.pages.overview.filter;
        let names = [
            "activity.all",
            "activity.memories",
            "activity.checks",
            "activity.checkpoints",
        ];
        look::tabs(ui, filter, &names.map(t));
        let wanted = [
            None,
            Some(Sort::Memory),
            Some(Sort::Check),
            Some(Sort::Checkpoint),
        ][*filter];
        let list = events.iter().filter(|e| wanted.is_none_or(|w| w == e.sort));
        let list: Vec<&Event> = list.take(SHOWN).collect();
        if list.is_empty() {
            look::note(ui, t("activity.none"));
        }
        for event in list {
            look::line(
                ui,
                |ui| {
                    ui.label(&event.title);
                },
                |ui| {
                    if event.bad {
                        look::wrong(ui, t(event.label));
                    } else {
                        look::small(ui, t(event.label));
                    }
                    look::small(ui, &ago(event.at));
                },
            );
        }
    });
}

fn regions(ui: &mut Ui, whole: &Overview) {
    look::section(ui, t("overview.regionsTitle"), |ui| {
        look::note(ui, t("overview.regionsSubtitle"));
        let total = whole.stats.total_nodes;
        if total == 0 {
            look::note(ui, t("overview.regionsEmpty"));
            return;
        }
        for (region, color) in REGIONS {
            let count = whole
                .regions
                .iter()
                .find(|r| r.region == region)
                .map_or(0, |r| r.count);
            let name = t(&format!("region.{region}"));
            let hint = t(&format!("region.{region}.hint"));
            look::line(
                ui,
                |ui| {
                    ui.label(&format!("{name} · {hint}"));
                },
                |ui| {
                    look::small(ui, &number(count));
                },
            );
            if count > 0 {
                look::bar(ui, count as f64 / total as f64, color);
            }
        }
    });
}

fn savings(ui: &mut Ui, shell: &mut Shell, found: &SavingsSummary) {
    let mut reset = false;
    let about = |n: i64| format!("~{}", compact(n));
    look::card(
        ui,
        t("p3.savings.title"),
        |ui| {
            look::small(ui, t("p3.savings.estimatePill"));
            ui.add_enabled(found.events > 0, |ui| {
                reset = look::small_button(ui, t("p3.savings.reset"));
            });
        },
        |ui| {
            look::note(ui, t("p3.savings.subtitle"));
            let ledger = t(if found.enabled {
                "p3.savings.on"
            } else {
                "p3.savings.off"
            });
            super::figures(
                ui,
                &[
                    (
                        about(found.net_saved_tokens),
                        t("p3.savings.netSaved"),
                        look::GREEN,
                    ),
                    (
                        about(found.saved_tokens),
                        t("p3.savings.grossSaved"),
                        look::SKY,
                    ),
                    (
                        about(found.overhead_tokens),
                        t("p3.savings.overhead"),
                        look::AMBER,
                    ),
                    (number(found.events), t("p3.savings.events"), look::VIOLET),
                    (ledger.to_string(), t("p3.savings.ledger"), look::VIOLET),
                ],
            );
            let measured = found
                .by_category
                .iter()
                .filter(|c| c.label == "measured-in-process");
            let measured: Vec<_> = measured.take(6).collect();
            let most = measured
                .iter()
                .map(|c| c.net_saved_tokens)
                .max()
                .unwrap_or(1)
                .max(1);
            for c in measured {
                let share = c.net_saved_tokens.max(0) as f64 / most as f64;
                let name = words::named("p3.op", &c.category);
                look::line(
                    ui,
                    |ui| {
                        ui.label(&name);
                    },
                    |ui| {
                        look::small(ui, &about(c.net_saved_tokens));
                    },
                );
                look::bar(ui, share, look::GREEN);
            }
            // The three are never added up, and what nobody measured is not 0.
            let bucket =
                |b: &SavingsBucket| format!("{} ({})", about(b.net_saved_tokens), number(b.events));
            let billed = match found.observed_billed.events {
                0 => t("p3.savings.observedUnknown").to_string(),
                _ => bucket(&found.observed_billed),
            };
            for (key, text) in [
                ("p3.savings.measuredBucket", bucket(&found.measured)),
                ("p3.savings.potentialBucket", bucket(&found.potential)),
                ("p3.savings.observedBucket", billed),
            ] {
                look::small(ui, &format!("{}: {text}", t(key)));
            }
            if found.observed_billed.events == 0 {
                look::copy_box(ui, "cortex usage");
            }
            for c in &found.computed {
                let name = words::named("p3.computed", &c.item);
                let tag = t("p3.savings.potentialTag");
                look::small(ui, &format!("{name}: ~{} · {tag}", number(c.saved_tokens)));
            }
            if !found.recent.is_empty() {
                ui.collapsing(t("p3.savings.recentTitle"), |ui| {
                    for event in found.recent.iter().take(4) {
                        let name = words::named("p3.op", &event.category);
                        let saved = about(event.net_saved_tokens);
                        look::small(ui, &format!("{name} · {saved} · {}", ago(event.created_at)));
                    }
                });
            }
            if found.potential.events > 0 {
                look::small(ui, t("p3.savings.potentialNote"));
            }
            look::small(ui, t("p3.savings.disclaimer"));
            look::small(ui, t("p3.savings.estimator"));
        },
    );
    if reset {
        shell.confirm(t("app.savingsSure"), t("p3.savings.reset"), |shell| {
            shell.with_project(
                "savings_reset",
                |store, project| store.reset_savings(project),
                |shell, _| {
                    shell.say(t("p3.savings.resetDone"));
                    load(shell);
                },
            );
        });
    }
}
