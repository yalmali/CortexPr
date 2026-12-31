//! The calendar: events of the owner and the agent, and those of calendars
//! that the server reads (`sources`), in one view.
//!
//! An own event is turned into the text of the standard before it is laid out
//! in time. So there is one way for all of them, and the export is that text.
//! Reminders of foreign calendars are ignored: they could be made to disturb.

use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result};
use ical::component::IcalComponent;
use ical::ical::Ical;
use ical::recur::IcalRecurDateTime;
use ical::recur::instant::IcalRecurTimeline;
use ical::tree::cst::IcalCst;
use ical::tz::IcalTz;
use ical::tzdb;
use ical::value::IcalValue;
use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::store::ServerStore;

const DAY: i64 = 86_400;
/// Longest time that is shown at once.
const MAX_WINDOW: i64 = 400 * DAY;
/// Of one series, and of one calendar.
const MAX_OF_SERIES: usize = 500;
const MAX_SHOWN: usize = 3_000;
const MAX_TITLE: usize = 200;
const MAX_NOTES: usize = 4_000;
const REMINDED: &str = "calendar.reminded";
/// A reminder that is later than this is none any more.
const LATEST_REMINDER: i64 = 60 * 60;
/// Most minutes before an event: four weeks.
const EARLIEST_REMINDER: i64 = 28 * 24 * 60;

/// An own event. Times are those of the clock in `zone`: `2027-01-03T09:00`,
/// or `2027-01-03` for whole days, with the last day in `ends`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Event {
    pub id: i64,
    pub title: String,
    pub place: String,
    pub notes: String,
    pub starts: String,
    pub ends: String,
    pub zone: String,
    /// Empty, `daily`, `weekdays`, `weekly`, `monthly` or `yearly`.
    pub repeats: String,
    /// Last day of a repetition, or empty.
    pub until: String,
    /// Single times of a repetition that were taken out.
    pub skips: String,
    /// Minutes before the start.
    pub remind: Option<i64>,
    pub by_agent: bool,
}

/// One time at which something happens.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    /// An own event, or a foreign calendar.
    pub event: Option<i64>,
    pub source: Option<i64>,
    pub title: String,
    pub place: String,
    pub notes: String,
    /// In milliseconds since 1970.
    pub start: i64,
    pub end: i64,
    pub all_day: bool,
    /// Days on the clock of this server; the last one is included.
    pub day: String,
    pub last_day: String,
    /// Names this time in a repetition.
    pub time: String,
    pub repeats: bool,
    pub by_agent: bool,
}

fn escaped(text: &str) -> String {
    let mut safe = String::new();
    for c in text.chars() {
        match c {
            '\\' | ';' | ',' => safe.extend(['\\', c]),
            '\n' => safe.push_str("\\n"),
            c if c.is_control() => {}
            c => safe.push(c),
        }
    }
    safe
}

/// `20270103T090000` or `20270103`.
fn compact(at: DateTime, whole_day: bool) -> String {
    if whole_day {
        at.strftime("%Y%m%d").to_string()
    } else {
        at.strftime("%Y%m%dT%H%M%S").to_string()
    }
}

fn from_library(at: IcalRecurDateTime) -> Option<DateTime> {
    DateTime::new(
        at.year.try_into().ok()?,
        at.month.try_into().ok()?,
        at.day.try_into().ok()?,
        at.hour.try_into().ok()?,
        at.minute.try_into().ok()?,
        at.second.min(59).try_into().ok()?,
        0,
    )
    .ok()
}

pub fn own_zone() -> String {
    let zone = TimeZone::system();
    zone.iana_name().unwrap_or("UTC").to_string()
}

impl Event {
    fn is_whole_day(&self) -> bool {
        !self.starts.contains('T')
    }

    fn times(&self) -> Option<(DateTime, DateTime)> {
        let read = |text: &str| -> Option<DateTime> {
            if self.is_whole_day() {
                Some(text.parse::<Date>().ok()?.to_datetime(Default::default()))
            } else {
                text.parse().ok()
            }
        };
        Some((read(&self.starts)?, read(&self.ends)?))
    }

    /// Put in order what was typed. None if it is no event.
    fn cleaned(mut self) -> Option<Self> {
        let cut = |text: &str, most: usize| text.trim().chars().take(most).collect::<String>();
        self.title = cut(&self.title, MAX_TITLE).replace(['\n', '\r'], " ");
        self.place = cut(&self.place, MAX_TITLE).replace(['\n', '\r'], " ");
        self.notes = cut(&self.notes, MAX_NOTES);
        if self.zone.is_empty() {
            self.zone = own_zone();
        }
        if self.ends.is_empty() {
            self.ends = if self.is_whole_day() {
                self.starts.clone()
            } else {
                let start: DateTime = self.starts.parse().ok()?;
                start.checked_add(1.hour()).ok()?.to_string()
            };
        }
        let (start, end) = self.times()?;
        let is_repetition = ["", "daily", "weekdays", "weekly", "monthly", "yearly"];
        let is_good = !self.title.is_empty()
            && end >= start
            && (1970..=2200).contains(&start.year())
            && end.year() <= 2200
            && TimeZone::get(&self.zone).is_ok()
            && is_repetition.contains(&self.repeats.as_str())
            && (self.until.is_empty() || self.until.parse::<Date>().ok()? >= start.date());
        self.remind = self.remind.map(|m| m.clamp(0, EARLIEST_REMINDER));
        is_good.then_some(self)
    }

    /// As the standard has it.
    fn lines(&self) -> Option<String> {
        let (start, end) = self.times()?;
        let whole = self.is_whole_day();
        let (kind, end) = if whole {
            // There the end is the first day after it.
            (";VALUE=DATE".to_string(), end.checked_add(1.day()).ok()?)
        } else {
            (format!(";TZID={}", self.zone), end)
        };
        let mut lines = format!(
            "BEGIN:VEVENT\r\nUID:{}@cortex-server\r\nDTSTAMP:20270101T000000Z\r\n\
             DTSTART{kind}:{}\r\nDTEND{kind}:{}\r\nSUMMARY:{}\r\n",
            self.id,
            compact(start, whole),
            compact(end, whole),
            escaped(&self.title),
        );
        for (name, text) in [("LOCATION", &self.place), ("DESCRIPTION", &self.notes)] {
            if !text.is_empty() {
                lines.push_str(&format!("{name}:{}\r\n", escaped(text)));
            }
        }
        let rule = match self.repeats.as_str() {
            "" => None,
            "weekdays" => Some("WEEKLY;BYDAY=MO,TU,WE,TH,FR".to_string()),
            other => Some(other.to_ascii_uppercase()),
        };
        if let Some(rule) = rule {
            lines.push_str(&format!("RRULE:FREQ={rule}"));
            if let Ok(until) = self.until.parse::<Date>() {
                let end = until.at(23, 59, 59, 0);
                let end = if whole {
                    compact(end, true)
                } else {
                    let zone = TimeZone::get(&self.zone).ok()?;
                    let utc = end
                        .to_zoned_datetime(zone)
                        .ok()?
                        .with_time_zone(TimeZone::UTC);
                    format!("{}Z", compact(utc.datetime(), false))
                };
                lines.push_str(&format!(";UNTIL={end}"));
            }
            lines.push_str("\r\n");
            for skip in self.skips.split(',').filter(|s| !s.is_empty()) {
                lines.push_str(&format!("EXDATE{kind}:{skip}\r\n"));
            }
        }
        lines.push_str("END:VEVENT\r\n");
        Some(lines)
    }
}

fn as_calendar(events: &[Event]) -> String {
    let mut text =
        String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Cortex//Server//EN\r\n");
    text.extend(events.iter().filter_map(Event::lines));
    text.push_str("END:VCALENDAR\r\n");
    text
}

fn text_of<'a>(component: &'a IcalComponent, name: &str) -> &'a str {
    let found = component.props.iter().find(|p| *p.name == *name);
    match found.map(|p| &p.value) {
        Some(IcalValue::Text(text)) => &text.0,
        Some(IcalValue::DateTime(at)) => &at.0,
        Some(IcalValue::Date(at)) => &at.0,
        _ => "",
    }
}

/// The name of a foreign calendar, or None if the text is none.
pub fn title(body: &str) -> Option<String> {
    let all = IcalCst::parse_recovering(body);
    let calendar = all
        .calendars
        .iter()
        .find(|c| !c.decode().components.is_empty());
    let calendar = calendar.or(all.calendars.first())?.decode();
    let name = calendar.props.iter().find(|p| {
        p.name.eq_ignore_ascii_case("X-WR-CALNAME") || p.name.eq_ignore_ascii_case("NAME")
    });
    let name = match name.map(|p| &p.value) {
        Some(IcalValue::Text(text)) => text.0.trim().to_string(),
        Some(IcalValue::Unknown(_)) => body
            .lines()
            .find_map(|l| l.strip_prefix("X-WR-CALNAME:"))
            .unwrap_or_default()
            .trim()
            .to_string(),
        _ => String::new(),
    };
    Some(name.chars().take(MAX_TITLE).collect())
}

/// Everything in a calendar between two times, in seconds since 1970.
fn lay_out(body: &str, from: i64, to: i64, zone: &TimeZone) -> Vec<Shown> {
    let last_year = IcalRecurDateTime::from_seconds(to).year.saturating_add(1);
    let mut shown = Vec::new();
    for calendar in &IcalCst::parse_recovering(body).calendars {
        let mut calendar: Ical = calendar.decode();
        let mut zones = tzdb::zones(&calendar.components, last_year);
        if let Some(name) = IcalTz::x_wr_timezone(&calendar).map(str::to_string) {
            let named: Vec<IcalTz> = tzdb::zone(&name, last_year).into_iter().collect();
            IcalTz::apply_x_wr_timezone(&mut calendar, &named);
            zones.extend(named);
        }
        let mut series: BTreeMap<String, Vec<IcalComponent>> = BTreeMap::new();
        for (at, component) in calendar.components.iter().enumerate() {
            if *component.name == *"VEVENT" {
                let id = match text_of(component, "UID") {
                    "" => format!("no name {at}"),
                    id => id.to_string(),
                };
                series.entry(id).or_default().push(component.clone());
            }
        }
        for (id, events) in &series {
            let timeline = if id.starts_with("no name ") {
                IcalRecurTimeline::of_component(&events[0], &zones)
            } else {
                IcalRecurTimeline::of_uid(events, id, &zones)
            };
            shown.extend(one_series(events, &timeline, from, to, zone));
            if shown.len() >= MAX_SHOWN {
                return shown;
            }
        }
    }
    shown
}

/// Lay out a foreign calendar once, a year from now on.
pub fn try_out(body: &str) {
    let now = Timestamp::now().as_second();
    lay_out(body, now, now + MAX_WINDOW, &TimeZone::system());
}

fn one_series(
    events: &[IcalComponent],
    timeline: &IcalRecurTimeline,
    from: i64,
    to: i64,
    zone: &TimeZone,
) -> Vec<Shown> {
    let is_changed = |e: &&IcalComponent| !text_of(e, "RECURRENCE-ID").is_empty();
    let usual = events.iter().find(|e| !is_changed(e)).unwrap_or(&events[0]);
    // A time without a zone can lie up to a day beside its instant.
    let all = timeline.expand(from - DAY, to + DAY).take(MAX_OF_SERIES);
    let mut shown = Vec::new();
    for one in all {
        let Some(named) = from_library(one.id) else {
            continue;
        };
        let time = compact(named, one.date);
        let event = events
            .iter()
            .filter(is_changed)
            .find(|e| one.over && text_of(e, "RECURRENCE-ID").starts_with(&time))
            .unwrap_or(usual);
        if text_of(event, "STATUS").eq_ignore_ascii_case("CANCELLED") {
            continue;
        }
        let on_clock = |seconds: i64| -> Option<(Timestamp, DateTime)> {
            if one.floating {
                let local = from_library(IcalRecurDateTime::from_seconds(seconds))?;
                let at = local.to_zoned_datetime(zone.clone()).ok()?.timestamp();
                return Some((at, local));
            }
            let at = Timestamp::from_second(seconds).ok()?;
            Some((at, at.to_zoned_datetime(zone.clone()).datetime()))
        };
        let (Some((start, first)), Some((end, _))) = (on_clock(one.start), on_clock(one.end))
        else {
            continue;
        };
        if start.as_second() >= to || end.as_second().max(start.as_second() + 1) <= from {
            continue;
        }
        // One that ends at midnight does not reach into the next day.
        let last = on_clock((one.end - 1).max(one.start)).map_or(first, |(_, last)| last);
        shown.push(Shown {
            event: None,
            source: None,
            title: text_of(event, "SUMMARY").chars().take(MAX_TITLE).collect(),
            place: text_of(event, "LOCATION").chars().take(MAX_TITLE).collect(),
            notes: text_of(event, "DESCRIPTION")
                .chars()
                .take(MAX_NOTES)
                .collect(),
            start: start.as_millisecond(),
            end: end.as_millisecond(),
            all_day: one.date,
            day: first.date().to_string(),
            last_day: last.date().to_string(),
            time,
            repeats: events[0].props.iter().any(|p| *p.name == *"RRULE"),
            by_agent: false,
        });
    }
    shown
}

impl ServerStore {
    pub fn events(&self) -> Result<Vec<Event>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, title, place, notes, starts, ends, zone, repeats, until, skips, remind,
                    by_agent FROM events ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Event {
                id: r.get(0)?,
                title: r.get(1)?,
                place: r.get(2)?,
                notes: r.get(3)?,
                starts: r.get(4)?,
                ends: r.get(5)?,
                zone: r.get(6)?,
                repeats: r.get(7)?,
                until: r.get(8)?,
                skips: r.get(9)?,
                remind: r.get(10)?,
                by_agent: r.get(11)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn event(&self, id: i64) -> Result<Option<Event>> {
        Ok(self.events()?.into_iter().find(|e| e.id == id))
    }

    /// Enter an event, or change the one with its id. None if it is no event
    /// or not there.
    pub fn put_event(&self, event: Event) -> Result<Option<i64>> {
        let Some(e) = event.cleaned() else {
            return Ok(None);
        };
        let conn = self.conn();
        let values = params![
            e.title, e.place, e.notes, e.starts, e.ends, e.zone, e.repeats, e.until, e.skips,
            e.remind, e.by_agent, e.id
        ];
        if e.id == 0 {
            conn.execute(
                "INSERT INTO events(title, place, notes, starts, ends, zone, repeats, until, skips,
                                    remind, by_agent)
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11 WHERE ?12 = 0",
                values,
            )?;
            return Ok(Some(conn.last_insert_rowid()));
        }
        let changed = conn.execute(
            "UPDATE events SET title = ?1, place = ?2, notes = ?3, starts = ?4, ends = ?5,
                               zone = ?6, repeats = ?7, until = ?8, skips = ?9, remind = ?10,
                               by_agent = ?11
             WHERE id = ?12",
            values,
        )?;
        Ok((changed == 1).then_some(e.id))
    }

    /// Remove an event; of a repetition with `time` only this one.
    pub fn remove_event(&self, id: i64, time: &str) -> Result<bool> {
        if time.is_empty() {
            let sql = "DELETE FROM events WHERE id = ?1";
            return Ok(self.conn().execute(sql, [id])? == 1);
        }
        if !time.bytes().all(|b| b.is_ascii_digit() || b == b'T') {
            return Ok(false);
        }
        let sql = "UPDATE events SET skips = skips || CASE skips WHEN '' THEN '' ELSE ',' END || ?2
                   WHERE id = ?1 AND repeats <> ''";
        Ok(self.conn().execute(sql, params![id, time])? == 1)
    }

    pub fn export_events(&self) -> Result<String> {
        Ok(as_calendar(&self.events()?))
    }

    /// Everything between two times (milliseconds since 1970), by time.
    pub fn agenda(&self, from: i64, to: i64) -> Result<Vec<Shown>> {
        let (from, to) = (from / 1000, to / 1000);
        self.agenda_of(from, to.min(from + MAX_WINDOW), true)
    }

    fn agenda_of(&self, from: i64, to: i64, others: bool) -> Result<Vec<Shown>> {
        let zone = TimeZone::system();
        let mut all = Vec::new();
        for event in self.events()? {
            let text = as_calendar(std::slice::from_ref(&event));
            all.extend(lay_out(&text, from, to, &zone).into_iter().map(|s| Shown {
                event: Some(event.id),
                by_agent: event.by_agent,
                ..s
            }));
        }
        if others {
            let foreign: Vec<(i64, String)> = {
                let conn = self.conn();
                let mut stmt =
                    conn.prepare("SELECT id, body FROM sources WHERE kind = 'calendar' AND is_on")?;
                let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            for (id, body) in foreign {
                all.extend(lay_out(&body, from, to, &zone).into_iter().map(|s| Shown {
                    source: Some(id),
                    ..s
                }));
            }
        }
        all.sort_by(|a, b| (a.start, !a.all_day, &a.title).cmp(&(b.start, !b.all_day, &b.title)));
        all.truncate(MAX_SHOWN);
        Ok(all)
    }

    /// Own events whose reminder has come since the last call.
    pub fn due_reminders(&self, now: i64) -> Result<Vec<Shown>> {
        let now = now / 1000;
        let last: Option<i64> = self.setting(REMINDED)?.parse().ok();
        self.set_setting(REMINDED, &now.to_string())?;
        // At the first start, and after the clock was set back, from now on.
        let Some(last) = last.filter(|last| *last < now) else {
            return Ok(Vec::new());
        };
        let remind: HashMap<i64, i64> = self
            .events()?
            .into_iter()
            .filter_map(|e| Some((e.id, e.remind? * 60)))
            .collect();
        if remind.is_empty() {
            return Ok(Vec::new());
        }
        let to = now + EARLIEST_REMINDER * 60 + 1;
        let soon = self.agenda_of(last - LATEST_REMINDER, to, false)?;
        let is_due = |s: &Shown| {
            let Some(before) = s.event.and_then(|id| remind.get(&id)) else {
                return false;
            };
            let (start, at) = (s.start / 1000, s.start / 1000 - before);
            at > last && at <= now && now < start + LATEST_REMINDER
        };
        Ok(soon.into_iter().filter(is_due).collect())
    }

    /// Whether an own event is one that the agent entered.
    pub fn is_of_agent(&self, id: i64) -> Result<bool> {
        let sql = "SELECT by_agent FROM events WHERE id = ?1";
        let conn = self.conn();
        let found = conn.query_row(sql, [id], |r| r.get(0)).optional()?;
        Ok(found.unwrap_or(false))
    }
}

/// `2027-01-03` or `2027-01-03T09:00` on the clock of this server, in
/// milliseconds since 1970.
pub fn moment(text: &str) -> Result<i64> {
    let at: DateTime = match text.parse::<Date>() {
        Ok(day) if !text.contains('T') => day.to_datetime(Default::default()),
        _ => text.parse().context("write a time as 2027-01-03T09:00")?,
    };
    Ok(at
        .to_zoned_datetime(TimeZone::system())?
        .timestamp()
        .as_millisecond())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> i64 {
        text.parse::<Timestamp>().unwrap().as_second()
    }

    fn event(starts: &str, ends: &str, repeats: &str) -> Event {
        Event {
            id: 7,
            title: "Toplantı; oda, 3".into(),
            starts: starts.into(),
            ends: ends.into(),
            zone: "Europe/Berlin".into(),
            repeats: repeats.into(),
            ..Event::default()
        }
    }

    fn times(e: Event, from: &str, to: &str) -> Vec<Shown> {
        let text = as_calendar(&[e.cleaned().unwrap()]);
        let zone = TimeZone::get("Europe/Berlin").unwrap();
        lay_out(&text, at(from), at(to), &zone)
    }

    #[test]
    fn a_repetition_stays_at_its_hour_when_the_clocks_change() {
        let mut weekly = event("2027-03-22T09:00", "2027-03-22T10:30", "weekly");
        weekly.until = "2027-04-12".into();
        weekly.skips = "20270405T090000".into();
        let shown = times(weekly, "2027-01-01T00:00:00Z", "2028-01-01T00:00:00Z");
        let starts: Vec<i64> = shown.iter().map(|s| s.start / 1000).collect();
        // Summer time begins on 28 March 2027.
        assert_eq!(
            starts,
            [
                at("2027-03-22T08:00:00Z"),
                at("2027-03-29T07:00:00Z"),
                at("2027-04-12T07:00:00Z")
            ]
        );
        assert_eq!(shown[0].title, "Toplantı; oda, 3");
        assert_eq!(shown[0].end - shown[0].start, 90 * 60 * 1000);
    }

    #[test]
    fn whole_days_do_not_move_and_include_their_last_day() {
        let shown = times(
            event("2027-05-01", "2027-05-03", ""),
            "2027-04-01T00:00:00Z",
            "2027-06-01T00:00:00Z",
        );
        assert_eq!(
            (shown[0].day.as_str(), shown[0].last_day.as_str()),
            ("2027-05-01", "2027-05-03")
        );
        assert!(shown[0].all_day && !shown[0].repeats);
        let after = times(
            event("2027-05-01", "2027-05-03", ""),
            "2027-05-03T22:00:00Z",
            "2027-05-05T00:00:00Z",
        );
        assert!(after.is_empty());
    }

    #[test]
    fn what_is_no_event_is_refused() {
        for (starts, ends, repeats) in [
            ("2027-02-30", "", ""),
            ("2027-02-20T10:00", "2027-02-20T09:00", ""),
            ("2027-02-20", "", "hourly"),
            ("", "", ""),
        ] {
            assert!(event(starts, ends, repeats).cleaned().is_none(), "{starts}");
        }
        let hour = event("2027-02-20T10:00", "", "").cleaned().unwrap();
        assert_eq!(hour.ends, "2027-02-20T11:00:00");
    }

    #[test]
    fn a_foreign_calendar_is_read_with_its_changes() {
        let body = "BEGIN:VCALENDAR\r\nX-WR-CALNAME:Okul\r\nVERSION:2.0\r\n\
            BEGIN:VEVENT\r\nUID:a\r\nDTSTART:20270105T090000Z\r\nDURATION:PT1H\r\n\
            RRULE:FREQ=DAILY;COUNT=3\r\nSUMMARY:Ders\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:a\r\nRECURRENCE-ID:20270106T090000Z\r\n\
            DTSTART:20270106T120000Z\r\nDURATION:PT1H\r\nSUMMARY:Ders (yeni saat)\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:a\r\nRECURRENCE-ID:20270107T090000Z\r\nSTATUS:CANCELLED\r\n\
            DTSTART:20270107T090000Z\r\nSUMMARY:Ders\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        assert_eq!(title(body).unwrap(), "Okul");
        let zone = TimeZone::get("Europe/Istanbul").unwrap();
        let all = lay_out(
            body,
            at("2027-01-01T00:00:00Z"),
            at("2027-02-01T00:00:00Z"),
            &zone,
        );
        let seen: Vec<(&str, i64)> = all
            .iter()
            .map(|s| (s.title.as_str(), s.start / 1000))
            .collect();
        assert_eq!(
            seen,
            [
                ("Ders", at("2027-01-05T09:00:00Z")),
                ("Ders (yeni saat)", at("2027-01-06T12:00:00Z"))
            ]
        );
    }
}
