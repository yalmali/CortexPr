//! The owner's health data: what was measured, what is written down, and
//! where it comes from.

use std::sync::Arc;
use std::time::Duration;

use rust_glass::input::Key;
use rust_glass::prelude::*;
use serde_json::{Value, json};

use crate::look;
use crate::shell::{Page, Shell, ask_server};
use crate::value::{Read, exact};
use crate::when::{self, when};
use crate::words::{self, t, tf};

const PAGE: usize = 100;
const SHOWN: usize = 60;
/// A large file takes a while.
const EVERY: Duration = Duration::from_millis(1500);
const KINDS: [&str; 10] = [
    "",
    "measure",
    "condition",
    "allergy",
    "medicine",
    "vaccine",
    "procedure",
    "report",
    "document",
    "visit",
];

#[derive(Default)]
struct New {
    path: String,
    name: String,
    address: String,
    token: String,
    patient: String,
}

struct Open {
    title: String,
    unit: String,
    points: Vec<(i64, f64)>,
}

#[derive(Default)]
pub struct State {
    found: Option<Arc<Value>>,
    measures: Arc<Vec<Value>>,
    records: Vec<Arc<Value>>,
    whole: bool,
    kind: usize,
    search: String,
    typed: String,
    find: String,
    open: Option<Arc<Open>>,
    new: New,
    watching: bool,
}

pub fn load(shell: &mut Shell, more: bool) {
    read(shell, more, Duration::ZERO);
}

fn read(shell: &mut Shell, more: bool, wait: Duration) {
    let mine = &shell.there.health;
    let skip = if more { mine.records.len() } else { 0 };
    let wanted = json!({ "kind": KINDS[mine.kind], "search": mine.search, "skip": skip });
    shell.with_server(
        move |client| {
            std::thread::sleep(wait);
            let found = ask_server(client, "GET", "/api/medical", &Value::Null)?;
            if found.list("sources").is_empty() {
                return Ok((found, Value::Null, Value::Null));
            }
            let measures = ask_server(client, "GET", "/api/medical/measures", &Value::Null)?;
            let records = ask_server(client, "POST", "/api/medical/records", &wanted)?;
            Ok((found, measures, records))
        },
        move |shell, answer| {
            let (found, measures, records) = match answer {
                Ok(answer) => answer,
                Err(why) => return shell.say(why.words()),
            };
            let mine = &mut shell.there.health;
            let reading = |s: &Value| s.text("state") == "reading";
            let again = found.list("sources").iter().any(reading);
            mine.found = Some(Arc::new(found));
            mine.measures = Arc::new(measures.list("measures").to_vec());
            if !more {
                mine.records.clear();
            }
            let records = records.list("records");
            mine.whole = records.len() < PAGE;
            mine.records.extend(records.iter().cloned().map(Arc::new));
            if wait > Duration::ZERO {
                mine.watching = false;
            }
            if again && shell.page == Page::Health && !shell.there.health.watching {
                shell.there.health.watching = true;
                read(shell, false, EVERY);
            }
        },
    );
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    let Some(found) = shell.there.health.found.clone() else {
        look::waits(ui);
        return;
    };
    let sources = found.list("sources");
    if !sources.is_empty() {
        if !shell.there.health.measures.is_empty() {
            measures(ui, shell);
        }
        records(ui, shell);
    }
    from_where(ui, shell, &found, sources);
}

fn amount(value: f64) -> String {
    let text = format!("{value:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if words::is_turkish() {
        text.replace('.', ",")
    } else {
        text.to_string()
    }
}

fn usual(of: &Value) -> Option<String> {
    let side = |name: &str| of[name].as_f64().map(amount);
    match (side("low"), side("high")) {
        (Some(low), Some(high)) => Some(tf("usualRange", &[&low, &high])),
        (Some(low), None) => Some(tf("usualFrom", &[&low])),
        (None, Some(high)) => Some(tf("usualTo", &[&high])),
        (None, None) => None,
    }
}

fn is_out(of: &Value) -> bool {
    let value = of.real("value");
    of["low"].as_f64().is_some_and(|low| value < low)
        || of["high"].as_f64().is_some_and(|high| value > high)
}

fn measures(ui: &mut Ui, shell: &mut Shell) {
    let all = shell.there.health.measures.clone();
    look::section(ui, t("measures"), |ui| {
        look::search(ui, t("findMeasure"), &mut shell.there.health.find);
        let wanted = shell.there.health.find.trim().to_lowercase();
        let fits = |m: &&Value| m.text("title").to_lowercase().contains(&wanted);
        for one in all.iter().filter(fits).take(SHOWN) {
            let id = Id::new("measure").with(one.text("title"));
            ui.separator();
            ui.scope_id(id.with(one.text("unit")), |ui| {
                ui.spacing = 6.0;
                measure(ui, shell, one);
            });
        }
    });
}

fn measure(ui: &mut Ui, shell: &mut Shell, one: &Value) {
    let (title, unit) = (one.text("title"), one.text("unit"));
    let open = shell.there.health.open.clone();
    let open = open.filter(|o| o.title == title && o.unit == unit);
    let mut about = vec![when(one.whole("at"))];
    about.extend(usual(one));
    about.push(tf("healthCount", &[&one.whole("count")]));
    look::line(
        ui,
        |ui| {
            look::strong(
                ui,
                &format!("{title}: {} {unit}", amount(one.real("value"))),
            );
            look::small(ui, &about.join(" · "));
        },
        |ui| {
            let button = if open.is_some() { "close" } else { "open" };
            if look::small_button(ui, t(button)) {
                shell.there.health.open = None;
                if open.is_none() {
                    open_measure(shell, title.to_string(), unit.to_string());
                }
            }
        },
    );
    if is_out(one) {
        look::wrong(ui, t("outOfRange"));
    }
    let Some(open) = open else { return };
    curve(ui, &open.points, one["low"].as_f64(), one["high"].as_f64());
    let last = open.points.iter().rev().take(12);
    let last: Vec<String> = last
        .map(|(at, value)| {
            format!(
                "{}: {}",
                when::date(when::local(*at).date()),
                amount(*value)
            )
        })
        .collect();
    look::small(ui, &last.join(" · "));
}

fn open_measure(shell: &mut Shell, title: String, unit: String) {
    let input = json!({ "title": title, "unit": unit });
    shell.call("POST", "/api/medical/series", input, move |shell, found| {
        let point = |p: &Value| Some((p[0].as_i64()?, p[1].as_f64()?));
        let points = found.list("points").iter().filter_map(point).collect();
        shell.there.health.open = Some(Arc::new(Open {
            title,
            unit,
            points,
        }));
    });
}

/// The values over time as a line, with the usual range behind it.
fn curve(ui: &mut Ui, points: &[(i64, f64)], low: Option<f64>, high: Option<f64>) {
    const HEIGHT: f32 = 130.0;
    const EDGE: f32 = 8.0;
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return;
    };
    let values = points.iter().map(|p| p.1).chain(low).chain(high);
    let (least, most) = values.fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
    let span = if most > least { most - least } else { 1.0 };
    let time = (last.0 - first.0).max(1) as f64;
    let rect = ui.allocate(vec2(ui.available_width(), HEIGHT));
    let y =
        |value: f64| rect.max.y - EDGE - ((value - least) / span) as f32 * (HEIGHT - 2.0 * EDGE);
    let place = |(at, value): (i64, f64)| {
        let share = ((at - first.0) as f64 / time) as f32;
        vec2(
            rect.min.x + EDGE + share * (rect.width() - 2.0 * EDGE),
            y(value),
        )
    };
    let mut p = ui.painter();
    p.fill(rect, 10.0, Color::black(0.25));
    if low.is_some() || high.is_some() {
        let top = vec2(rect.min.x, y(high.unwrap_or(most)));
        let bottom = vec2(rect.max.x, y(low.unwrap_or(least)));
        let usual = Rect {
            min: top,
            max: bottom,
        };
        p.fill(usual, 0.0, look::GREEN.fade(0.12));
    }
    for pair in points.windows(2) {
        p.line(place(pair[0]), place(pair[1]), 2.0, look::VIOLET);
    }
    if points.len() < 80 {
        for one in points {
            let dot = Rect::from_center_size(place(*one), Vec2::splat(6.0));
            p.fill(dot, 3.0, look::VIOLET);
        }
    }
}

fn records(ui: &mut Ui, shell: &mut Shell) {
    look::section(ui, t("healthRecords"), |ui| {
        let kinds: Vec<String> = KINDS
            .iter()
            .map(|kind| match *kind {
                "" => t("allKinds").to_string(),
                kind => words::named("healthKinds", kind),
            })
            .collect();
        let kinds: Vec<&str> = kinds.iter().map(String::as_str).collect();
        if look::choose(ui, "", &mut shell.there.health.kind, &kinds) {
            load(shell, false);
        }
        let typed = &mut shell.there.health.typed;
        let width = ui.available_width();
        let hint = t("searchHealth");
        let field = ui.add(TextEdit::new(typed).search().hint(hint).width(width));
        ui.ctx.access_label(field.id, hint);
        if field.focused && ui.ctx.input.key(Key::Enter) {
            let mine = &mut shell.there.health;
            mine.search = mine.typed.trim().to_string();
            load(shell, false);
        }
        let all = shell.there.health.records.clone();
        if all.is_empty() {
            look::note(ui, t("noNews"));
        }
        for one in &all {
            ui.separator();
            ui.scope_id(Id::new("entry").with(one.whole("id")), |ui| {
                ui.spacing = 6.0;
                record(ui, one);
            });
        }
        if !all.is_empty() && !shell.there.health.whole && look::small_button(ui, t("olderNews")) {
            load(shell, true);
        }
    });
}

fn record(ui: &mut Ui, one: &Value) {
    const SHORT: usize = 300;
    let value = one["value"].as_f64();
    let value = value.map(|v| format!(": {} {}", amount(v), one.text("unit")));
    look::strong(
        ui,
        &format!("{}{}", one.text("title"), value.unwrap_or_default()),
    );
    let mut about = vec![words::named("healthKinds", one.text("kind"))];
    about.extend(one["at"].as_i64().map(when));
    about.extend(usual(one));
    about.push(exact(one.text("source")));
    look::small(ui, &about.join(" · "));
    let text = one.text("text");
    if text.chars().count() > SHORT {
        let start: String = text.chars().take(80).collect();
        let start = start.replace('\n', " ");
        ui.collapsing(&format!("{start}…"), |ui| look::pre(ui, "text", text));
    } else if !text.is_empty() {
        ui.label(text);
    }
}

fn from_where(ui: &mut Ui, shell: &mut Shell, found: &Value, sources: &[Value]) {
    look::section(ui, t("health"), |ui| {
        look::note(ui, t("healthText"));
        let mut open = found.is("open");
        let toggle = ui.add(Toggle::new(&mut open).label(t("healthOpen")));
        if toggle.changed() {
            let input = json!({ "open": open });
            shell.call("POST", "/api/medical/open", input, |shell, _| {
                load(shell, false)
            });
        }
        look::note(ui, t("healthOpenText"));
    });
    look::section(ui, t("healthSources"), |ui| {
        if sources.is_empty() {
            look::note(ui, t("noHealth"));
        }
        for one in sources {
            ui.scope_id(Id::new("source").with(one.whole("id")), |ui| {
                ui.spacing = 6.0;
                source(ui, shell, one);
            });
            ui.separator();
        }
        let new = &mut shell.there.health.new;
        look::field(ui, t("healthAdd"), &mut new.path, "/home/ada/export.zip");
        look::note(ui, t("healthAddText"));
        if look::main_button(ui, t("healthRead")) {
            let input = json!({ "path": new.path.trim() });
            begin(shell, "/api/medical/file", input);
        }
        look::folded(ui, t("healthServer"), |ui| {
            let new = &mut shell.there.health.new;
            look::field(ui, t("toolName"), &mut new.name, "");
            let hint = "https://fhir.example.org/r4";
            look::field(ui, t("sourceAddress"), &mut new.address, hint);
            look::key_field(ui, t("healthToken"), &mut new.token);
            look::field(ui, t("healthPatient"), &mut new.patient, "");
            if look::small_button(ui, t("connectTool")) {
                let input = json!({
                    "name": new.name, "address": new.address, "token": new.token,
                    "patient": new.patient,
                });
                begin(shell, "/api/medical/server", input);
            }
        });
    });
}

fn begin(shell: &mut Shell, path: &'static str, input: Value) {
    shell.call("POST", path, input, |shell, _| {
        shell.there.health.new = New::default();
        shell.say(t("healthReading"));
        load(shell, false);
    });
}

fn source(ui: &mut Ui, shell: &mut Shell, one: &Value) {
    let state = one.text("state");
    let color = match state {
        "works" => look::GREEN,
        "broken" => look::RED,
        _ => look::SKY,
    };
    let mut about = vec![words::named("healthStates", state)];
    about.extend(one["okAt"].as_i64().map(when));
    about.push(tf("healthCount", &[&one.whole("count")]));
    about.push(exact(one.text("address")));
    ui.horizontal(|ui| {
        look::dot(ui, color);
        look::strong(ui, &exact(one.text("name")));
    });
    look::small(ui, &about.join(" · "));
    let problem = one.text("problem");
    if !problem.is_empty() {
        look::wrong(ui, &words::named("healthProblems", problem));
    }
    if state == "reading" {
        return;
    }
    let path = format!("/api/medical/sources/{}", one.whole("id"));
    ui.horizontal(|ui| {
        if look::small_button(ui, t("healthAgain")) {
            shell.call("POST", path.clone(), json!({}), |shell, _| {
                load(shell, false)
            });
        }
        if look::danger_button(ui, t("remove")) {
            let question = tf("removeHealth", &[&one.text("name")]);
            shell.confirm(question, t("remove"), move |shell| {
                shell.call("DELETE", path, Value::Null, |shell, _| {
                    shell.there.health.open = None;
                    load(shell, false);
                });
            });
        }
    });
}
