//! Events, and what the agent does by itself at a certain time.

use std::sync::Arc;

use jiff::civil::Date;
use jiff::tz::TimeZone;
use rust_glass::accessibility::Role;
use rust_glass::prelude::Date as Day;
use rust_glass::prelude::*;
use serde_json::{Value, json};

use super::chat;
use crate::look;
use crate::pick;
use crate::shell::Shell;
use crate::value::Read;
use crate::when::{self, when};
use crate::words::{self, count, duration, is_turkish, t, tf};

const DAY_MS: i64 = 86_400_000;
const REPEATS: [&str; 6] = ["", "daily", "weekdays", "weekly", "monthly", "yearly"];
const KINDS: [&str; 3] = ["days", "at", "every"];

#[derive(Default)]
pub struct State {
    found: Option<Arc<Value>>,
    jobs: Option<Arc<Value>>,
    month: Option<Date>,
    day: Option<Date>,
    event: Option<EventForm>,
    job: Option<JobForm>,
}

/// An event as it is being typed. `whole` keeps what is not shown.
struct EventForm {
    record: Value,
    title: String,
    all_day: bool,
    starts: (Day, Time),
    ends: (Day, Time),
    repeats: usize,
    until: Option<Day>,
    remind: Option<i64>,
    place: String,
    notes: String,
}

struct JobForm {
    id: Value,
    title: String,
    text: String,
    kind: usize,
    days: [bool; 7],
    time: Time,
    at: (Day, Time),
    every: String,
}

fn zone(shell: &Shell) -> TimeZone {
    let jobs = shell.there.calendar.jobs.as_ref();
    jobs.map_or_else(TimeZone::system, |j| when::zone(j.text("zone")))
}

/// Today on the clock of the server.
fn today(shell: &Shell) -> Date {
    when::at(when::now_ms(), &zone(shell)).date()
}

fn utc_ms(day: Date) -> i64 {
    let start = TimeZone::UTC.to_timestamp(day.at(0, 0, 0, 0));
    start.map_or(0, |time| time.as_millisecond())
}

pub fn load(shell: &mut Shell) {
    shell.call("GET", "/api/jobs", Value::Null, |shell, jobs| {
        shell.there.calendar.jobs = Some(Arc::new(jobs));
        let day = shell.there.calendar.day.unwrap_or_else(|| today(shell));
        let mine = &mut shell.there.calendar;
        mine.day = Some(day);
        let month = *mine.month.get_or_insert(day.first_of_month());
        let from = utc_ms(when::first_shown(month)) - DAY_MS;
        let range = json!({ "from": from, "to": from + 44 * DAY_MS });
        shell.call("POST", "/api/events/between", range, |shell, found| {
            shell.there.calendar.found = Some(Arc::new(found));
        });
    });
}

/// The name of the day decides, so that no time zone can move it.
fn is_on(event: &Value, day: &str) -> bool {
    event.text("day") <= day && day <= event.text("lastDay")
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    let mine = &shell.there.calendar;
    let (Some(found), Some(jobs)) = (mine.found.clone(), mine.jobs.clone()) else {
        look::waits(ui);
        return;
    };
    let now = today(shell);
    let day = shell.there.calendar.day.unwrap_or(now);
    let month = shell.there.calendar.month.unwrap_or(day.first_of_month());
    look::panel(ui, |ui| month_grid(ui, shell, &found, month, day, now));
    if shell.there.calendar.event.is_some() {
        event_form(ui, shell, now);
    } else {
        day_list(ui, shell, &found, day);
    }
    job_list(ui, shell, &jobs, now);
    let has_foreign = found.list("events").iter().any(|e| !e["source"].is_null());
    look::section(ui, t("otherCalendars"), |ui| {
        ui.label(t("otherCalendarsText"));
        ui.horizontal(|ui| {
            if !has_foreign && look::small_button(ui, t("holidays")) {
                let address = format!(
                    "https://calendar.google.com/calendar/ical/{}.turkish%23holiday%40group.v.calendar.google.com/public/basic.ics",
                    words::language()
                );
                let input = json!({ "address": address, "reads": false });
                shell.call("POST", "/api/sources", input, |shell, _| {
                    shell.say(t("saved"));
                    load(shell);
                });
            }
            if look::small_button(ui, t("exportCalendar")) {
                shell.call("GET", "/api/events/ics", Value::Null, |shell, found| {
                    pick::save_text(shell, "cortex.ics", found.text("text"));
                });
            }
        });
    });
}

fn month_grid(ui: &mut Ui, shell: &mut Shell, found: &Value, month: Date, day: Date, now: Date) {
    let mut step = 0;
    look::line(
        ui,
        |ui| {
            let name = when::month_name(month.month());
            look::title_text(ui, &format!("{name} {}", month.year()));
        },
        |ui| {
            for (icon, by, key) in [
                (Icon::ChevronLeft, -1, "app.monthBefore"),
                (Icon::ChevronRight, 1, "app.monthAfter"),
            ] {
                let button = ui.add(Button::icon_only(icon).small());
                ui.ctx.access_label(button.id, t(key));
                if button.clicked() {
                    step = by;
                }
            }
        },
    );
    if step != 0 {
        let next = month
            .checked_add(jiff::Span::new().months(step))
            .unwrap_or(month);
        let same = next == now.first_of_month();
        shell.there.calendar.month = Some(next);
        shell.there.calendar.day = Some(if same { now } else { next });
        load(shell);
    }
    let first = when::first_shown(month);
    // The last week can lie completely in the next month.
    let last_week = when::plus(first, 35).first_of_month() == month;
    let weeks = if last_week { 6 } else { 5 };
    ui.spacing = 4.0;
    ui.grid(7, 4.0, |ui, i| {
        look::small(ui, dates().weekdays[i]);
    });
    for week in 0..weeks {
        ui.grid(7, 4.0, |ui, i| {
            let shown = when::plus(first, week * 7 + i as i64);
            cell(ui, shell, found, shown, (month, day, now));
        });
    }
}

fn cell(ui: &mut Ui, shell: &mut Shell, found: &Value, shown: Date, now: (Date, Date, Date)) {
    const HEIGHT: f32 = 66.0;
    let (month, chosen, today) = now;
    let name = shown.to_string();
    let events: Vec<&Value> = found
        .list("events")
        .iter()
        .filter(|e| is_on(e, &name))
        .collect();
    let id = Id::new("day").with(&name);
    let size = vec2(ui.available_width(), HEIGHT);
    let rect = ui.allocate_min(size, vec2(24.0, HEIGHT));
    let answer = ui.interact(id, rect, Sense::Click);
    ui.focusable(id);
    let mut said = when::full_date(shown);
    if !events.is_empty() {
        said = format!("{said}, {}", count("eventCount", events.len() as u64));
    }
    ui.access(id, Role::Button, rect);
    ui.ctx.access_label(id, said);
    if answer.clicked() {
        shell.there.calendar.day = Some(shown);
    }
    let fill = if shown == chosen {
        look::VIOLET.alpha(0.45)
    } else if answer.hovered {
        Color::white(0.1)
    } else {
        Color::white(0.04)
    };
    ui.painter().fill(rect, 10.0, fill);
    ui.focus_ring(id, rect, 10.0);
    let faded = if shown.first_of_month() == month {
        1.0
    } else {
        0.4
    };
    let text = ui.surface.text_color().fade(faded);
    let number_color = if shown == today {
        look::seen(look::SKY)
    } else {
        text
    };
    let weight = if shown == today {
        Weight::Bold
    } else {
        Weight::Regular
    };
    let number = TextStyle::new(13.0).weight(weight);
    let laid = ui.layout_text(&shown.day().to_string(), &number);
    ui.painter()
        .text(rect.min + vec2(8.0, 5.0), &laid, number_color);
    let mark = |ui: &mut Ui, row: usize, title: &str, color: Color| {
        let at = rect.min + vec2(6.0, 25.0 + row as f32 * 13.0);
        let space = Rect::from_min_size(at, vec2(rect.width() - 10.0, 13.0));
        let fits = (space.width() / 5.6) as usize;
        let mut shown: String = title.chars().take(fits).collect();
        if title.chars().count() > fits {
            shown.pop();
            shown.push('…');
        }
        let laid = ui.layout_text(&shown, &TextStyle::new(10.5));
        ui.painter().text(space.min, &laid, color.fade(faded));
    };
    for (row, event) in events.iter().take(2).enumerate() {
        let foreign = !event["source"].is_null();
        let color = look::seen(if foreign { look::GREEN } else { look::SKY });
        mark(ui, row, event.text("title"), color);
    }
    if events.len() > 2 {
        mark(ui, 2, &format!("+{}", events.len() - 2), text);
    }
}

fn day_list(ui: &mut Ui, shell: &mut Shell, found: &Value, day: Date) {
    let name = day.to_string();
    let events: Vec<&Value> = found
        .list("events")
        .iter()
        .filter(|e| is_on(e, &name))
        .collect();
    let mut new = false;
    look::card(
        ui,
        &when::full_date(day),
        |ui| new = look::main_button(ui, t("newEvent")),
        |ui| {
            if events.is_empty() {
                look::note(ui, t("noEvents"));
            }
            for (i, event) in events.into_iter().enumerate() {
                ui.separator();
                ui.scope_id(Id::new("event").with(i), |ui| event_row(ui, shell, event));
            }
        },
    );
    if new {
        shell.there.calendar.event = Some(EventForm::new(day));
    }
}

fn event_row(ui: &mut Ui, shell: &mut Shell, event: &Value) {
    let zone = zone(shell);
    let clock = |name| when::clock(when::at(event.whole(name), &zone));
    let time = if event.is("allDay") {
        t("wholeDay").to_string()
    } else {
        format!("{} – {}", clock("start"), clock("end"))
    };
    let repeats = event.is("repeats");
    let mut about = vec![time];
    if !event.text("place").is_empty() {
        about.push(event.text("place").to_string());
    }
    for (is, key) in [
        (!event["source"].is_null(), "foreignCalendar"),
        (event.is("byAgent"), "byAgent"),
        (repeats, "repeating"),
    ] {
        if is {
            about.push(t(key).to_string());
        }
    }
    look::strong(ui, event.text("title"));
    look::small(ui, &about.join(" · "));
    if !event.text("notes").is_empty() {
        ui.label(event.text("notes"));
    }
    let id = event.whole("event");
    if id == 0 {
        return;
    }
    ui.horizontal(|ui| {
        let path = format!("/api/events/{id}");
        if look::small_button(ui, t("edit")) {
            shell.call("GET", path.clone(), Value::Null, |shell, record| {
                shell.there.calendar.event = EventForm::of(record);
            });
        }
        if repeats && look::danger_button(ui, t("onlyThisOne")) {
            let input = json!({ "time": event["time"] });
            shell.call("POST", format!("{path}/skip"), input, |shell, _| {
                load(shell)
            });
        }
        if look::danger_button(ui, t(if repeats { "allOfThem" } else { "remove" })) {
            shell.call("DELETE", path, Value::Null, |shell, _| load(shell));
        }
    });
}

fn kit_day(day: Date) -> Day {
    Day::new(day.year().into(), day.month() as u32, day.day() as u32)
}

fn day_text(day: Day) -> String {
    format!("{:04}-{:02}-{:02}", day.year, day.month, day.day)
}

fn time_text(time: Time) -> String {
    format!("{:02}:{:02}", time.hour, time.minute)
}

/// 09:30, or the whole day without a time.
fn read_time(text: &str) -> Option<Time> {
    let (hour, minute) = text.get(..5)?.split_once(':')?;
    Some(Time::new(hour.parse().ok()?, minute.parse().ok()?))
}

/// 2027-01-03T09:30
fn read_both(text: &str) -> Option<(Day, Option<Time>)> {
    Some((
        kit_day(when::day(text)?),
        text.get(11..).and_then(read_time),
    ))
}

fn both_text((day, time): (Day, Time)) -> String {
    format!("{}T{}", day_text(day), time_text(time))
}

impl EventForm {
    fn new(day: Date) -> Self {
        let day = kit_day(day);
        Self {
            record: json!({ "id": 0, "zone": "", "skips": "" }),
            title: String::new(),
            all_day: false,
            starts: (day, Time::new(9, 0)),
            ends: (day, Time::new(10, 0)),
            repeats: 0,
            until: None,
            remind: Some(30),
            place: String::new(),
            notes: String::new(),
        }
    }

    fn of(record: Value) -> Option<Self> {
        let starts = read_both(record.text("starts"))?;
        let ends = read_both(record.text("ends")).unwrap_or(starts);
        let repeats = REPEATS.iter().position(|r| *r == record.text("repeats"));
        Some(Self {
            title: record.text("title").to_string(),
            all_day: starts.1.is_none(),
            starts: (starts.0, starts.1.unwrap_or(Time::new(9, 0))),
            ends: (ends.0, ends.1.unwrap_or(Time::new(10, 0))),
            repeats: repeats.unwrap_or(0),
            until: read_both(record.text("until")).map(|u| u.0),
            remind: record["remind"].as_i64(),
            place: record.text("place").to_string(),
            notes: record.text("notes").to_string(),
            record,
        })
    }

    fn to_record(&self) -> Value {
        let mut record = self.record.clone();
        let time = |both: (Day, Time)| match self.all_day {
            true => day_text(both.0),
            false => both_text(both),
        };
        let until = self.until.filter(|_| self.repeats > 0);
        record["title"] = self.title.clone().into();
        record["starts"] = time(self.starts).into();
        record["ends"] = time(self.ends).into();
        record["repeats"] = REPEATS[self.repeats].into();
        record["until"] = until.map(day_text).unwrap_or_default().into();
        record["remind"] = self.remind.into();
        record["place"] = self.place.clone().into();
        record["notes"] = self.notes.clone().into();
        record["byAgent"] = false.into();
        record
    }
}

fn repeat_names() -> Vec<&'static str> {
    REPEATS
        .iter()
        .map(|r| words::find(&format!("repetitions.{r}")).unwrap_or(r))
        .collect()
}

fn event_form(ui: &mut Ui, shell: &mut Shell, now: Date) {
    let Some(form) = &mut shell.there.calendar.event else {
        return;
    };
    let is_new = form.record.whole("id") == 0;
    let mut save = false;
    let mut close = false;
    look::section(ui, t(if is_new { "newEvent" } else { "editEvent" }), |ui| {
        look::field(ui, t("eventTitle"), &mut form.title, "");
        ui.add(Toggle::new(&mut form.all_day).label(t("wholeDay")));
        let today = kit_day(now);
        let last = t(if form.all_day { "lastDay" } else { "ends" });
        let length = (form.starts.0, form.ends.0);
        for (title, (day, time)) in [(t("starts"), &mut form.starts), (last, &mut form.ends)] {
            let row = DateTimeRow::new(title).date(day).today(today);
            let row = if form.all_day {
                row
            } else {
                row.time(time).minute_step(5)
            };
            row.show(ui);
        }
        // The end goes along with the day of the start.
        if form.starts.0 != length.0 && length.0 == length.1 {
            form.ends.0 = form.starts.0;
        }
        look::choose(ui, t("repeats"), &mut form.repeats, &repeat_names());
        if form.repeats > 0 {
            let mut ends = form.until.is_some();
            if ui
                .add(Toggle::new(&mut ends).label(t("app.hasEnd")))
                .changed()
            {
                form.until = ends.then_some(form.ends.0);
            }
            if let Some(until) = &mut form.until {
                DateTimeRow::new(t("app.lastRepeat")).date(until).show(ui);
            }
        }
        let mut choices = vec![None, Some(0), Some(10), Some(30), Some(60), Some(1440)];
        if !choices.contains(&form.remind) {
            choices.push(form.remind);
        }
        let names: Vec<String> = choices
            .iter()
            .map(|minutes| match minutes {
                None => t("noReminder").to_string(),
                Some(0) => t("atStart").to_string(),
                Some(n) => tf("before", &[&duration(n.unsigned_abs() * 60)]),
            })
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut chosen = choices.iter().position(|c| *c == form.remind).unwrap_or(0);
        if look::choose(ui, t("reminder"), &mut chosen, &names) {
            form.remind = choices[chosen];
        }
        look::field(ui, t("eventPlace"), &mut form.place, "");
        look::area(ui, t("notes"), &mut form.notes, 3);
        ui.horizontal(|ui| {
            save = look::main_button(ui, t("save"));
            close = look::small_button(ui, t("cancel"));
        });
    });
    if save {
        let record = form.to_record();
        let day = when::day(&day_text(form.starts.0));
        shell.call("POST", "/api/events", record, move |shell, _| {
            let mine = &mut shell.there.calendar;
            mine.event = None;
            mine.day = day;
            mine.month = day.map(Date::first_of_month);
            load(shell);
        });
    }
    if close {
        shell.there.calendar.event = None;
    }
}

/// Every day at 09:00, or on Monday and Friday at 09:00.
pub(super) fn plan_text(plan: &Value) -> String {
    if let Some(at) = plan["at"].as_str() {
        let time = at.get(11..16).unwrap_or_default();
        let day = when::day(at).map(when::date).unwrap_or_default();
        return tf("onceAt", &[&format!("{day} {time}")]);
    }
    if plan.whole("every") > 0 {
        return tf("everyTime", &[&duration(plan.count("every") * 60)]);
    }
    let days = plan.list("days");
    let named = if days.len() == 7 {
        t("everyDay").to_string()
    } else {
        let names = days
            .iter()
            .filter_map(Value::as_i64)
            .map(|d| when::weekday(d as i8));
        names.collect::<Vec<_>>().join(", ")
    };
    format!(
        "{named}, {}",
        plan.text("time").get(..5).unwrap_or_default()
    )
}

fn run_state(state: &str) -> &'static str {
    let known = words::find(&format!("runStates.{state}"));
    known
        .or_else(|| words::find(&format!("answerErrors.{state}")))
        .unwrap_or_else(|| t("runStates.failed"))
}

fn job_list(ui: &mut Ui, shell: &mut Shell, jobs: &Value, now: Date) {
    let mut new = false;
    let is_open = shell.there.calendar.job.is_some();
    look::card(
        ui,
        t("jobs"),
        |ui| new = !is_open && look::main_button(ui, t("newJob")),
        |ui| {
            look::note(ui, t("jobsText"));
            job_form(ui, shell, now);
            for job in jobs.list("jobs") {
                ui.separator();
                let id = Id::new("job").with(job.whole("id"));
                ui.scope_id(id, |ui| job_row(ui, shell, job, now));
            }
        },
    );
    if new {
        shell.there.calendar.job = Some(JobForm::of(&json!({ "plan": { "time": "09:00" } }), now));
    }
}

fn job_row(ui: &mut Ui, shell: &mut Shell, job: &Value, now: Date) {
    let id = job.whole("id");
    let on = job.is("on");
    let next = match job["nextAt"].as_i64() {
        Some(at) if on => tf("nextRun", &[&when(at)]),
        _ => t(if job.is("proposed") {
            "proposed"
        } else {
            "isOff"
        })
        .to_string(),
    };
    look::strong(ui, job.text("title"));
    look::small(ui, &format!("{} · {next}", plan_text(&job["plan"])));
    ui.label(job.text("text"));
    ui.horizontal(|ui| {
        if look::turn_button(ui, on) {
            let path = format!("/api/jobs/{id}/on");
            shell.call("POST", path, json!({ "on": !on }), |shell, _| load(shell));
        }
        if look::small_button(ui, t("runNow")) {
            let path = format!("/api/jobs/{id}/now");
            shell.call("POST", path, json!({}), |shell, run| {
                chat::go_to(shell, run.whole("chat"));
            });
        }
        if look::small_button(ui, t("edit")) {
            shell.there.calendar.job = Some(JobForm::of(job, now));
        }
        if look::danger_button(ui, t("remove")) {
            let question = tf("removeJob", &[&job.text("title")]);
            shell.confirm(question, t("remove"), move |shell| {
                let path = format!("/api/jobs/{id}");
                shell.call("DELETE", path, Value::Null, |shell, _| load(shell));
            });
        }
    });
    let runs = job.list("runs");
    let Some(last) = runs.first() else { return };
    let state = run_state(last.text("state"));
    let title = tf("runs", &[&when(last.whole("startedAt")), &state]);
    ui.collapsing(&title, |ui| {
        for (i, run) in runs.iter().enumerate() {
            ui.scope_id(Id::new("run").with(i), |ui| {
                look::line(
                    ui,
                    |ui| {
                        ui.label(&when(run.whole("startedAt")));
                        look::small(ui, run_state(run.text("state")));
                    },
                    |ui| {
                        let chat = run.whole("chat");
                        if chat > 0 && look::small_button(ui, t("open")) {
                            chat::go_to(shell, chat);
                        }
                    },
                );
            });
        }
    });
}

impl JobForm {
    fn of(job: &Value, now: Date) -> Self {
        let plan = &job["plan"];
        let days = plan.list("days");
        let on = |d: i64| days.is_empty() || days.iter().any(|x| x.as_i64() == Some(d));
        let tomorrow = (kit_day(when::plus(now, 1)), Some(Time::new(9, 0)));
        let at = read_both(plan.text("at")).unwrap_or(tomorrow);
        let every = plan.whole("every");
        Self {
            id: job["id"].clone(),
            title: job.text("title").to_string(),
            text: job.text("text").to_string(),
            kind: match () {
                () if plan["at"].is_string() => 1,
                () if every > 0 => 2,
                () => 0,
            },
            days: std::array::from_fn(|i| on(i as i64 + 1)),
            time: read_time(plan.text("time")).unwrap_or(Time::new(9, 0)),
            at: (at.0, at.1.unwrap_or(Time::new(9, 0))),
            every: if every > 0 { every } else { 60 }.to_string(),
        }
    }

    fn plan(&self) -> Value {
        match KINDS[self.kind] {
            "at" => json!({ "at": both_text(self.at) }),
            "every" => json!({ "every": self.every.trim().parse::<u32>().unwrap_or(0) }),
            _ => {
                let days = (1..=7).filter(|d| self.days[d - 1]).collect::<Vec<usize>>();
                json!({ "days": days, "time": time_text(self.time) })
            }
        }
    }
}

fn job_form(ui: &mut Ui, shell: &mut Shell, now: Date) {
    let Some(form) = &mut shell.there.calendar.job else {
        return;
    };
    let mut save = false;
    let mut close = false;
    look::field(ui, t("jobTitle"), &mut form.title, "");
    look::area(ui, t("jobText"), &mut form.text, 3);
    let kinds = KINDS.map(|k| words::find(&format!("jobKinds.{k}")).unwrap_or(k));
    look::choose(ui, t("jobWhen"), &mut form.kind, &kinds);
    match KINDS[form.kind] {
        "at" => {
            let row = DateTimeRow::new(t("time")).date(&mut form.at.0);
            row.time(&mut form.at.1).today(kit_day(now)).show(ui);
        }
        "every" => {
            look::field(ui, t("minutes"), &mut form.every, "60");
        }
        _ => {
            ui.horizontal(|ui| {
                for (day, on) in (1..).zip(&mut form.days) {
                    let button = Button::new(when::weekday(day)).small().selected(*on);
                    if ui.add(button).clicked() {
                        *on = !*on;
                    }
                }
            });
            DateTimeRow::new(t("time")).time(&mut form.time).show(ui);
        }
    }
    ui.horizontal(|ui| {
        save = look::main_button(ui, t("save"));
        close = look::small_button(ui, t("cancel"));
    });
    if save {
        let input = json!({
            "id": form.id, "title": form.title, "text": form.text, "plan": form.plan(),
        });
        shell.call("POST", "/api/jobs", input, |shell, _| {
            shell.there.calendar.job = None;
            load(shell);
        });
    }
    if close {
        shell.there.calendar.job = None;
    }
}

/// How the kit writes dates.
pub fn dates() -> DateStyle {
    if !is_turkish() {
        return DateStyle::DEFAULT;
    }
    DateStyle {
        months: [
            "Ocak", "Şubat", "Mart", "Nisan", "Mayıs", "Haziran", "Temmuz", "Ağustos", "Eylül",
            "Ekim", "Kasım", "Aralık",
        ],
        short_months: [
            "Oca", "Şub", "Mar", "Nis", "May", "Haz", "Tem", "Ağu", "Eyl", "Eki", "Kas", "Ara",
        ],
        weekdays: ["Pzt", "Sal", "Çar", "Per", "Cum", "Cmt", "Paz"],
        ..DateStyle::DEFAULT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_goes_through_the_form_unchanged() {
        let record = json!({
            "id": 4, "title": "Dentist", "starts": "2027-01-04T09:30", "ends": "2027-01-04T10:00",
            "repeats": "weekly", "until": "2027-03-01", "remind": 45, "place": "", "notes": "x",
            "zone": "Europe/Istanbul", "skips": "2027-01-11", "byAgent": false,
        });
        assert_eq!(EventForm::of(record.clone()).unwrap().to_record(), record);
    }

    #[test]
    fn a_job_keeps_its_plan() {
        let now = when::day("2027-01-04").unwrap();
        for plan in [
            json!({ "days": [1, 5], "time": "07:15" }),
            json!({ "at": "2027-01-09T12:00" }),
            json!({ "every": 90 }),
        ] {
            assert_eq!(JobForm::of(&json!({ "plan": plan }), now).plan(), plan);
        }
    }
}
