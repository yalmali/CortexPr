//! Days and times as people write them.

use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};

use crate::words::{is_turkish, t};

/// Month names, the days of the week from Monday on.
pub fn month_name(month: i8) -> &'static str {
    t(&format!("months.{month}"))
}

pub fn weekday(day: i8) -> &'static str {
    t(&format!("weekdays.{day}"))
}

pub fn local(ms: i64) -> DateTime {
    at(ms, &TimeZone::system())
}

pub fn at(ms: i64, zone: &TimeZone) -> DateTime {
    let time = Timestamp::from_millisecond(ms).unwrap_or(Timestamp::UNIX_EPOCH);
    zone.to_datetime(time)
}

pub fn zone(name: &str) -> TimeZone {
    TimeZone::get(name).unwrap_or_else(|_| TimeZone::system())
}

pub fn date(day: Date) -> String {
    let short: String = month_name(day.month()).chars().take(3).collect();
    if is_turkish() {
        format!("{} {short} {}", day.day(), day.year())
    } else {
        format!("{short} {}, {}", day.day(), day.year())
    }
}

pub fn full_date(day: Date) -> String {
    let (month, name) = (
        month_name(day.month()),
        weekday(day.weekday().to_monday_one_offset()),
    );
    if is_turkish() {
        format!("{} {month} {} {name}", day.day(), day.year())
    } else {
        format!("{name}, {month} {}, {}", day.day(), day.year())
    }
}

pub fn clock(time: DateTime) -> String {
    format!("{:02}:{:02}", time.hour(), time.minute())
}

pub fn date_time(time: DateTime) -> String {
    format!("{} {}", date(time.date()), clock(time))
}

pub fn when(ms: i64) -> String {
    date_time(local(ms))
}

/// 2027-01-03, as the server names a day.
pub fn day(text: &str) -> Option<Date> {
    text.get(..10)?.parse().ok()
}

pub fn plus(day: Date, days: i64) -> Date {
    day.checked_add(days.days()).unwrap_or(day)
}

/// First day that a month shows: a Monday.
pub fn first_shown(month: Date) -> Date {
    let first = month.first_of_month();
    plus(first, -i64::from(first.weekday().to_monday_zero_offset()))
}

pub fn now_ms() -> i64 {
    Timestamp::now().as_millisecond()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_month_begins_with_its_monday() {
        let shown = |text| first_shown(day(text).unwrap()).to_string();
        assert_eq!(shown("2027-01-31"), "2026-12-28");
        assert_eq!(shown("2027-02-01"), "2027-02-01");
    }
}
