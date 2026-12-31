//! What the agents on this computer used, day by day, from the records that
//! they keep themselves, and how much of the monthly limit is gone.

use std::collections::BTreeMap;
use std::path::PathBuf;

use cortex_core::usage::{
    MonthBudget, PriceTable, UsageDayRow, UsageReport, UsageTotals, default_claude_projects_dir,
    default_opencode_db_path, read_claude_usage, read_opencode_usage,
};
use rust_glass::prelude::*;

use super::{Found, compact, figures, number};
use crate::look;
use crate::shell::{Page, Shell};
use crate::words::{self, t, tf};

const LIMIT_KEY: &str = "usage.month_limit_usd";
const SHOWN_DAYS: usize = 30;
const SHOWN_ROWS: usize = 8;

/// Where the programs keep their records.
#[derive(Clone)]
pub struct Sources {
    pub claude: PathBuf,
    pub open_code: Option<PathBuf>,
}

pub struct Seen {
    programs: Vec<(&'static str, UsageReport)>,
    days: Vec<UsageDayRow>,
    today: String,
    month: MonthBudget,
}

pub struct State {
    found: Found<Seen>,
    pub sources: Sources,
    limit: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            found: Default::default(),
            sources: Sources {
                claude: default_claude_projects_dir(),
                open_code: default_opencode_db_path(),
            },
            limit: None,
        }
    }
}

fn read(from: &Sources) -> cortex_core::Result<Vec<(&'static str, UsageReport)>> {
    let prices = PriceTable::builtin()?;
    let mut programs = Vec::new();
    if from.claude.is_dir() {
        let report = read_claude_usage(&from.claude, None, &prices)?;
        programs.push(("Claude Code", report));
    }
    if let Some(file) = from.open_code.as_ref().filter(|f| f.is_file()) {
        let report = read_opencode_usage(file, None, &prices)?;
        programs.push(("OpenCode", report));
    }
    programs.retain(|(_, report)| report.totals.messages > 0);
    Ok(programs)
}

pub fn load(shell: &mut Shell) {
    let from = shell.here.pages.usage.sources.clone();
    let asked = shell.here.pages.usage.found.ask();
    // On a connection of its own: a year of records takes a few seconds.
    shell.with_own_store(
        "usage",
        move |store| {
            let programs = read(&from)?;
            let mut days: BTreeMap<String, UsageDayRow> = BTreeMap::new();
            for day in programs.iter().flat_map(|(_, report)| &report.days) {
                let sum = days.entry(day.day.clone()).or_insert_with(|| UsageDayRow {
                    messages: 0,
                    tokens: 0,
                    cost_usd: 0.0,
                    ..day.clone()
                });
                sum.messages += day.messages;
                sum.tokens = sum.tokens.saturating_add(day.tokens);
                sum.cost_usd += day.cost_usd;
            }
            let days: Vec<UsageDayRow> = days.into_values().collect();
            let month = store.month_budget(&days)?;
            Ok(Seen {
                programs,
                days,
                today: crate::when::local(crate::when::now_ms()).date().to_string(),
                month,
            })
        },
        move |shell, result| shell.here.pages.usage.found.take(asked, result),
    );
}

/// Reads for the warning only when there is a limit to warn about.
pub fn watch(shell: &mut Shell) {
    if shell.here.pages.usage.found.read.is_some() {
        return;
    }
    shell.with_store(
        "usage",
        |store| Ok(store.setting_int(LIMIT_KEY)),
        |shell, limit| {
            if limit > 0 && shell.here.pages.usage.found.asked == 0 {
                load(shell);
            }
        },
    );
}

fn dollars(sum: f64) -> String {
    format!("${}", words::decimal(sum, 2))
}

/// What is known best: the program's own figure, or else the list price.
fn cost(totals: &UsageTotals) -> f64 {
    if totals.reported_cost_messages > 0 {
        totals.reported_cost_usd
    } else {
        totals.computed_cost_usd
    }
}

/// On the overview: nothing until most of the limit is used.
pub fn warning(ui: &mut Ui, shell: &mut Shell) {
    let Some(seen) = shell.here.pages.usage.found.get() else {
        return;
    };
    let text = match seen.month.state() {
        "near" => "usage.near",
        "over" => "usage.over",
        _ => return,
    };
    let (spent, limit) = (dollars(seen.month.spent_usd), seen.month.limit_usd);
    look::panel(ui, |ui| {
        look::line(
            ui,
            |ui| look::wrong(ui, &tf(text, &[&spent, &limit])),
            |ui| {
                if look::small_button(ui, t("nav.usage")) {
                    shell.show(Page::Usage);
                }
            },
        );
    });
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    super::heading(ui, t("nav.usage"), t("usage.subtitle"));
    numbers(ui, shell);
    super::sessions::show(ui, shell);
}

fn numbers(ui: &mut Ui, shell: &mut Shell) {
    let mut again = false;
    let found = shell.here.pages.usage.found.draw(ui, &mut again);
    if again {
        load(shell);
    }
    let Some(seen) = found else { return };
    if seen.programs.is_empty() {
        look::section(ui, t("usage.none"), |ui| {
            look::note(ui, t("usage.noneText"));
        });
        return;
    }
    month(ui, shell, &seen);
    look::section(ui, t("usage.days"), |ui| days(ui, &seen));
    for (name, report) in &seen.programs {
        program(ui, name, report);
    }
    look::small(ui, t("usage.estimate"));
}

fn month(ui: &mut Ui, shell: &mut Shell, seen: &Seen) {
    let today = seen.days.iter().find(|d| d.day == seen.today);
    let month = &seen.month;
    look::section(ui, t("usage.month"), |ui| {
        figures(
            ui,
            &[
                (
                    dollars(today.map_or(0.0, |d| d.cost_usd)),
                    t("usage.today"),
                    look::SKY,
                ),
                (dollars(month.spent_usd), t("usage.spent"), look::VIOLET),
                (
                    dollars(month.expected_usd),
                    t("usage.expected"),
                    look::VIOLET,
                ),
            ],
        );
        if month.limit_usd > 0 {
            let share = month.spent_usd / month.limit_usd as f64;
            let text = tf("usage.ofLimit", &[&words::percent(share), &month.limit_usd]);
            look::measure(ui, t("usage.limit"), share, &text);
        }
        let mine = &mut shell.here.pages.usage;
        let typed = mine
            .limit
            .get_or_insert_with(|| month.limit_usd.to_string());
        look::field(ui, t("usage.setLimit"), typed, "0");
        let limit = typed.trim().parse::<i64>().ok();
        let limit = limit.filter(|l| (0..=1_000_000).contains(l));
        if limit.is_none() {
            look::wrong(ui, t("usage.wrongLimit"));
        }
        look::small(ui, t("usage.limitText"));
        if let Some(limit) = limit.filter(|l| *l != month.limit_usd)
            && look::small_button(ui, t("save"))
        {
            shell.with_store(
                "settings_set",
                move |store| store.set_setting_str(LIMIT_KEY, &limit.to_string()),
                |shell, _| load(shell),
            );
        }
    });
}

/// A column for each of the last days, also for those without work.
fn days(ui: &mut Ui, seen: &Seen) {
    const HEIGHT: f32 = 120.0;
    const GAP: f32 = 3.0;
    let Ok(today) = seen.today.parse::<jiff::civil::Date>() else {
        return;
    };
    let known: BTreeMap<&str, &UsageDayRow> =
        seen.days.iter().map(|d| (d.day.as_str(), d)).collect();
    let back = |n: usize| today.saturating_sub(jiff::Span::new().days(n as i64));
    let shown: Vec<_> = (0..SHOWN_DAYS).rev().map(back).collect();
    let costs = shown.iter().map(|day| {
        let day = known.get(day.to_string().as_str());
        day.map_or(0.0, |d| d.cost_usd)
    });
    let costs: Vec<f64> = costs.collect();
    let most = costs.iter().copied().fold(0.0, f64::max);
    look::small(ui, &tf("usage.most", &[&dollars(most)]));
    let rect = ui.allocate(vec2(ui.available_width(), HEIGHT));
    let wide = (rect.width() + GAP) / SHOWN_DAYS as f32;
    let mut p = ui.painter();
    for (at, cost) in costs.iter().enumerate() {
        let x = rect.min.x + at as f32 * wide;
        let share = if most > 0.0 { cost / most } else { 0.0 };
        // A day without work is a thin line, so that it is seen as a day.
        let high = (share as f32 * HEIGHT).max(2.0);
        let column = Rect {
            min: vec2(x, rect.max.y - high),
            max: vec2(x + wide - GAP, rect.max.y),
        };
        let is_today = at + 1 == SHOWN_DAYS;
        let color = if is_today { look::SKY } else { look::VIOLET };
        let color = look::seen(color).fade(if *cost > 0.0 { 1.0 } else { 0.35 });
        p.fill(column, 2.0_f32.min(high / 2.0), color);
    }
    look::line(
        ui,
        |ui| {
            look::small(ui, &crate::when::date(shown[0]));
        },
        |ui| {
            look::small(ui, t("usage.today"));
        },
    );
    ui.collapsing(t("usage.dayList"), |ui| {
        for day in seen.days.iter().rev().take(SHOWN_DAYS) {
            let name = day.day.parse().map(crate::when::date);
            let name = name.unwrap_or_else(|_| day.day.clone());
            row(ui, &name, day.messages, day.tokens, day.cost_usd);
        }
    });
}

fn row(ui: &mut Ui, name: &str, messages: u64, tokens: u64, cost: f64) {
    look::line(
        ui,
        |ui| {
            ui.label(name);
        },
        |ui| {
            let (messages, tokens) = (number(messages as i64), compact(tokens as i64));
            look::small(ui, &tf("usage.row", &[&messages, &tokens, &dollars(cost)]));
        },
    );
}

fn program(ui: &mut Ui, name: &str, report: &UsageReport) {
    let all = &report.totals;
    look::section(ui, name, |ui| {
        row(
            ui,
            t("usage.all"),
            all.messages,
            all.total_tokens,
            cost(all),
        );
        look::small(
            ui,
            &tf("usage.cache", &[&words::percent(all.cache_hit_ratio)]),
        );
        look::strong(ui, t("usage.models"));
        let most = report.models.iter().map(|m| cost(&m.totals));
        let most = most.fold(0.0, f64::max).max(f64::MIN_POSITIVE);
        for model in report.models.iter().take(SHOWN_ROWS) {
            let sums = &model.totals;
            row(
                ui,
                &model.model,
                sums.messages,
                sums.total_tokens,
                cost(sums),
            );
            look::bar(ui, cost(sums) / most, look::VIOLET);
        }
        if all.unpriced_messages > 0 && all.reported_cost_messages == 0 {
            let count = number(all.unpriced_messages as i64);
            look::small(ui, &tf("usage.unpriced", &[&count]));
        }
        ui.collapsing(t("usage.projects"), |ui| {
            for project in report.projects.iter().take(SHOWN_ROWS) {
                let folder = &project.project_dir;
                let name = folder.rsplit(['/', '\\']).next().unwrap_or(folder);
                let sums = &project.totals;
                row(ui, name, sums.messages, sums.total_tokens, cost(sums));
            }
        });
    });
}
