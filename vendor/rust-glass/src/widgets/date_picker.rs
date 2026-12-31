//! Pickers for a date and a time of day.
//!
//! Layout and motion are measured on iOS 27 Calendar at 60 fps.

use std::f32::consts::{FRAC_PI_2, PI};
use std::fmt;
use std::ops::RangeInclusive;

use crate::accessibility::Role;
use crate::color::Color;
use crate::context::{Cursor, Id, Response, Sense};
use crate::geometry::{Rect, Vec2, smoothstep, vec2};
use crate::input::Key;
use crate::material::Corner;
use crate::paint::Painter;
use crate::text::{TextStyle, Weight};
use crate::ui::{Ui, Widget};
use crate::widgets::list::SettingsRow;
use crate::widgets::wheel_picker::{HEIGHT as WHEEL, WheelColumn, WheelPicker};

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const SHORT_MONTHS: [&str; 12] =
    ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const DAYS: [&str; 7] = ["MON", "TUE", "WED", "THU", "FRI", "SAT", "SUN"];

/// Largest row of days, and the space above the first one.
const ROW: f32 = 44.6;
const HEAD: f32 = 74.0;
const TITLE_Y: f32 = 22.6;
const TITLE_X: f32 = 13.0;
const DAYS_Y: f32 = 64.8;
const WHEEL_Y: f32 = 169.8;
/// Seconds from the calendar to the wheels.
const FADE: f32 = 0.24;

/// A day of the Gregorian calendar. It prints as `22 Dec 2026`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    /// The year.
    pub year: i32,
    /// The month, 1 to 12.
    pub month: u32,
    /// The day of the month, from 1.
    pub day: u32,
}

impl Date {
    /// Creates a date. A month or a day out of range becomes the nearest one
    /// that exists.
    ///
    /// ```
    /// # use rust_glass::prelude::*;
    /// assert_eq!(Date::new(2027, 2, 31).to_string(), "28 Feb 2027");
    /// ```
    pub fn new(year: i32, month: u32, day: u32) -> Self {
        let month = month.clamp(1, 12);
        Self { year, month, day: day.clamp(1, Self::days_in_month(year, month)) }
    }
    /// How many days `month` has.
    pub fn days_in_month(year: i32, month: u32) -> u32 {
        match month {
            2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        }
    }
    /// The day of the week, 0 for Monday to 6 for Sunday.
    pub fn weekday(self) -> u32 {
        const SHIFT: [i64; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
        let month = self.month.clamp(1, 12);
        let y = self.year as i64 - (month < 3) as i64;
        let leaps = y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400);
        (y + leaps + SHIFT[month as usize - 1] + self.day as i64 + 6).rem_euclid(7) as u32
    }
    /// The English name of the month.
    pub fn month_name(self) -> &'static str {
        MONTHS[self.month.clamp(1, 12) as usize - 1]
    }
    /// The same day `months` later, or earlier if negative. The day moves to
    /// the end of a month that is too short for it.
    pub fn add_months(self, months: i32) -> Self {
        let all = self.year as i64 * 12 + self.month as i64 - 1 + months as i64;
        let year = all.div_euclid(12).clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        Self::new(year, all.rem_euclid(12) as u32 + 1, self.day)
    }
    /// The day `days` later, or earlier if negative.
    fn add_days(self, days: i32) -> Self {
        let mut date = self;
        let mut day = self.day as i32 + days;
        while day < 1 {
            date = Self { day: 1, ..date }.add_months(-1);
            day += Self::days_in_month(date.year, date.month) as i32;
        }
        while day > Self::days_in_month(date.year, date.month) as i32 {
            day -= Self::days_in_month(date.year, date.month) as i32;
            date = Self { day: 1, ..date }.add_months(1);
        }
        Self { day: day as u32, ..date }
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} {} {}", self.day, &self.month_name()[..3], self.year)
    }
}

/// A time of day. It prints as `17:05`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Time {
    /// The hour, 0 to 23.
    pub hour: u32,
    /// The minute, 0 to 59.
    pub minute: u32,
}

impl Time {
    /// Creates a time. An hour or a minute out of range becomes the last one.
    pub fn new(hour: u32, minute: u32) -> Self {
        Self { hour: hour.min(23), minute: minute.min(59) }
    }
}

impl fmt::Display for Time {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.hour, self.minute)
    }
}

/// A chevron `size` large that points right, turned by `angle`.
fn chevron(p: &mut Painter, at: Vec2, size: Vec2, angle: f32, width: f32, color: Color) {
    let half = (size - Vec2::splat(width)) * 0.5;
    let (sin, cos) = angle.sin_cos();
    let turn = |v: Vec2| at + vec2(v.x * cos - v.y * sin, v.x * sin + v.y * cos);
    p.line(turn(vec2(-half.x, -half.y)), turn(vec2(half.x, 0.0)), width, color);
    p.line(turn(vec2(half.x, 0.0)), turn(vec2(-half.x, half.y)), width, color);
}

/// How the pickers write dates and times: the names of the months and days,
/// the first day of the week, and the 24 or 12 hour clock. Set it with
/// [`Theme::dates`](crate::Theme::dates). The default is English with weeks
/// from Monday and 24 hours.
///
/// ```
/// # use rust_glass::prelude::*;
/// # fn f(ctx: &mut Context) {
/// ctx.theme.dates = DateStyle {
///     weekdays: ["LUN", "MAR", "MER", "JEU", "VEN", "SAM", "DIM"],
///     months: [
///         "janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre",
///         "octobre", "novembre", "décembre",
///     ],
///     short_months: [
///         "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.",
///         "déc.",
///     ],
///     ..DateStyle::DEFAULT
/// };
/// assert_eq!(ctx.theme.dates.date(Date::new(2027, 2, 8)), "8 févr. 2027");
/// # }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateStyle {
    /// The months, from January.
    pub months: [&'static str; 12],
    /// Short names of the months, for a [`DateTimeRow`].
    pub short_months: [&'static str; 12],
    /// The days of the week above a calendar, from Monday.
    pub weekdays: [&'static str; 7],
    /// The day a week starts with, 0 for Monday to 6 for Sunday.
    pub first_weekday: u32,
    /// Counts hours from 1 to 12, with a wheel for the half of the day.
    pub twelve_hour: bool,
    /// The names of the two halves of the day.
    pub day_halves: [&'static str; 2],
}

impl DateStyle {
    /// English, with weeks from Monday and 24 hours.
    pub const DEFAULT: DateStyle = DateStyle {
        months: MONTHS,
        short_months: SHORT_MONTHS,
        weekdays: DAYS,
        first_weekday: 0,
        twelve_hour: false,
        day_halves: ["AM", "PM"],
    };

    /// Returns the name of the month of `date`.
    pub fn month(&self, date: Date) -> &'static str {
        self.months[date.month.clamp(1, 12) as usize - 1]
    }
    /// Writes a date with the short name of its month.
    pub fn date(&self, date: Date) -> String {
        format!("{} {} {}", date.day, self.short_months[date.month.clamp(1, 12) as usize - 1], date.year)
    }
    /// Writes a time, such as `17:05` or `5:05 PM`.
    pub fn time(&self, time: Time) -> String {
        if !self.twelve_hour {
            return time.to_string();
        }
        let half = self.day_halves[(time.hour >= 12) as usize];
        format!("{}:{:02} {half}", twelve(time.hour), time.minute)
    }
    /// The column of a calendar that `date` is in.
    fn column(&self, date: Date) -> u32 {
        (date.weekday() + 7 - self.first_weekday % 7) % 7
    }
}

impl Default for DateStyle {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// An hour of the day as a 12 hour clock shows it.
fn twelve(hour: u32) -> u32 {
    (hour + 11) % 12 + 1
}

/// A calendar to pick a day from. A click on the month shows wheels for the
/// month and the year in its place.
///
/// ```
/// # use rust_glass::prelude::*;
/// # fn f(ui: &mut Ui, birthday: &mut Date) {
/// if ui.add(DatePicker::new(birthday).years(1900..=2026)).changed {
///     println!("{birthday}");
/// }
/// # }
/// ```
pub struct DatePicker<'a> {
    date: &'a mut Date,
    today: Option<Date>,
    years: RangeInclusive<i32>,
    tint: Option<Color>,
}

#[derive(Clone, Copy)]
struct State {
    /// The first of the month on show.
    month: Date,
    /// The date as last shown.
    date: Date,
    wheels: bool,
    /// Part of the way to the wheels.
    fade: f32,
}

impl<'a> DatePicker<'a> {
    /// Creates a calendar that shows and edits `date`.
    pub fn new(date: &'a mut Date) -> Self {
        Self { date, today: None, years: 1900..=2100, tint: None }
    }
    /// Marks today with the tint.
    pub fn today(mut self, today: Date) -> Self {
        self.today = Some(today);
        self
    }
    /// Sets the years to pick from, 1900 to 2100 by default.
    pub fn years(mut self, years: RangeInclusive<i32>) -> Self {
        self.years = years;
        self
    }
    /// Sets the color of the chosen day and the arrows, the accent color by
    /// default.
    pub fn tint(mut self, tint: Color) -> Self {
        self.tint = Some(tint);
        self
    }

    /// The date nearest to `date` in the years to pick from.
    fn within(&self, date: Date) -> Date {
        let (first, last) = (*self.years.start(), (*self.years.end()).max(*self.years.start()));
        if date.year < first {
            Date::new(first, 1, 1)
        } else if date.year > last {
            Date::new(last, 12, 31)
        } else {
            date
        }
    }

    /// The names of the weekdays and the days of a month.
    fn days(&mut self, ui: &mut Ui, id: Id, s: &State, rect: Rect, row: f32, tint: Color) {
        let (text, quiet) = (ui.surface.text_color(), ui.surface.secondary_color());
        let cell = rect.width() / 7.0;
        let x = |column: u32| rect.min.x + (column as f32 + 0.5) * cell;
        let small = TextStyle::new(13.0_f32.min(cell * 0.32)).weight(Weight::Semibold);
        let dates = ui.ctx.theme.dates;
        for i in 0..7 {
            let name = dates.weekdays[(i + dates.first_weekday as usize % 7) % 7];
            let name = ui.layout_text(name, &small);
            let at = vec2(x(i as u32), rect.min.y + DAYS_Y);
            ui.painter().text(at - name.size * 0.5, &name, quiet);
        }
        let start = dates.column(s.month);
        let days = Date::days_in_month(s.month.year, s.month.month);
        // Six weeks take the room of five.
        let pitch = if start + days > 35 { row * 5.0 / 6.0 } else { row };
        let circle = 44.0_f32.min(pitch).min(cell);
        let style = TextStyle::new(20.0_f32.min(circle * 0.5));
        for day in 1..=days {
            let (column, week) = ((start + day - 1) % 7, (start + day - 1) / 7);
            let at = vec2(x(column), rect.min.y + HEAD + (week as f32 + 0.5) * pitch);
            let hit = Rect::from_center_size(at, vec2(cell, pitch));
            let date = Date { day, ..s.month };
            let day_id = id.with(("day", day));
            if !s.wheels {
                let r = ui.interact(day_id, hit, Sense::Click);
                if r.clicked {
                    *self.date = date;
                }
                if r.hovered {
                    ui.ctx.cursor = Cursor::Pointer;
                }
                if let Some(n) = ui.access(day_id, Role::Button, hit) {
                    n.label(format!("{} {} {}", day, dates.month(date), date.year));
                    n.selected(date == *self.date);
                }
            }
            let chosen = date == *self.date;
            let style = if chosen { style.weight(Weight::Semibold) } else { style };
            let number = ui.layout_text(&day.to_string(), &style);
            let mut p = ui.painter();
            if chosen {
                p.fill(Rect::from_center_size(at, Vec2::splat(circle)), Corner::Capsule, tint);
            }
            let color = match chosen {
                true => Color::WHITE,
                false if Some(date) == self.today => tint,
                false => text,
            };
            p.text(at - number.size * 0.5, &number, color);
        }
    }
}

impl Widget for DatePicker<'_> {
    fn ui(mut self, ui: &mut Ui) -> Response {
        let id = ui.next_id();
        let width = ui.available_width();
        let row = (width / 7.0).min(ROW);
        let size = vec2(width, HEAD + row * 5.0);
        let rect = ui.allocate_min(size, vec2(220.0, HEAD + row * 5.0));
        let given = *self.date;
        *self.date = self.within(Date::new(given.year, given.month, given.day));
        let before = *self.date;
        let tint = self.tint.unwrap_or(ui.ctx.theme.accent);
        let mut out = Response::idle(id, rect, ui.ctx.input.pointer);
        let first = |date: Date| Date { day: 1, ..date };
        let mut s: State = ui.ctx.try_get(id).unwrap_or(State {
            month: first(before),
            date: before,
            wheels: false,
            fade: 0.0,
        });
        if s.date != before {
            s.month = first(before);
        }

        // The month opens the wheels.
        let dates = ui.ctx.theme.dates;
        let title = format!("{} {}", dates.month(s.month), s.month.year);
        let title_text = ui.layout_text(&title, &TextStyle::new(17.0).weight(Weight::Semibold));
        let at = rect.min + vec2(TITLE_X, TITLE_Y);
        let end = at.x + title_text.size.x;
        let hit = Rect { min: vec2(rect.min.x, at.y - 22.0), max: vec2(end + 22.0, at.y + 22.0) };
        let title_id = id.with("month");
        let r = ui.interact(title_id, hit, Sense::Click);
        ui.focusable(title_id);
        if r.clicked {
            s.wheels = !s.wheels;
        }
        if r.hovered {
            ui.ctx.cursor = Cursor::Pointer;
        }
        if let Some(n) = ui.access(title_id, Role::Button, hit) {
            n.label(title).expanded(s.wheels);
        }
        let to = s.wheels as u32 as f32;
        if s.fade != to {
            let step = if ui.ctx.theme.reduce_motion { 1.0 } else { ui.ctx.dt / FADE };
            s.fade = if s.wheels { (s.fade + step).min(1.0) } else { (s.fade - step).max(0.0) };
            ui.ctx.request_repaint();
        }
        let fade = smoothstep(0.0, 1.0, s.fade);
        let color = if s.wheels || r.held { tint } else { ui.surface.text_color() };
        let mut p = ui.painter();
        p.text(vec2(at.x, at.y - title_text.size.y * 0.5), &title_text, color);
        chevron(&mut p, vec2(end + 10.5, at.y), vec2(7.0, 12.0), fade * FRAC_PI_2, 1.6, tint);
        ui.focus_ring(title_id, hit.shrink(6.0), Corner::Capsule);

        let opacity = ui.opacity;
        if fade < 1.0 {
            ui.opacity = opacity * (1.0 - fade);
            for (i, from_end) in [61.2, 14.5].into_iter().enumerate() {
                let at = vec2(rect.max.x - from_end, at.y);
                let (hit, by) = (Rect::from_center_size(at, Vec2::splat(44.0)), i as i32 * 2 - 1);
                let to = first(s.month.add_months(by));
                let there = self.years.contains(&to.year);
                let mut ink = tint;
                if !s.wheels && there {
                    let arrow = id.with(("arrow", i));
                    let r = ui.interact(arrow, hit, Sense::Click);
                    ui.focusable(arrow);
                    if r.clicked {
                        s.month = to;
                    }
                    if r.hovered {
                        ui.ctx.cursor = Cursor::Pointer;
                    }
                    if let Some(n) = ui.access(arrow, Role::Button, hit) {
                        n.label(["Previous month", "Next month"][i]);
                    }
                    ui.focus_ring(arrow, hit.shrink(6.0), Corner::Capsule);
                    if r.held {
                        ink = tint.fade(0.4);
                    }
                } else if !there {
                    ink = ui.surface.tertiary_color();
                }
                let angle = if i == 0 { PI } else { 0.0 };
                chevron(&mut ui.painter(), at, vec2(11.0, 18.0), angle, 1.9, ink);
            }
            let grid = Rect { min: rect.min + vec2(0.0, HEAD), max: rect.max };
            if !s.wheels {
                // The arrow keys move the chosen day.
                let r = ui.interact(id, grid, Sense::Click);
                ui.focusable(id);
                if r.focused {
                    let input = &mut ui.ctx.input;
                    for (key, days) in [(Key::Left, -1), (Key::Right, 1), (Key::Up, -7), (Key::Down, 7)] {
                        if input.take_key(key) {
                            *self.date = self.date.add_days(days);
                        }
                    }
                }
                ui.focus_ring(id, grid, 12.0);
            }
            self.days(ui, id, &s, rect, row, tint);
        }
        if fade > 0.0 {
            ui.opacity = opacity * fade;
            let years = self.years.clone();
            let count = (*years.end() - *years.start()).max(0) as usize + 1;
            let mut month = self.date.month as usize - 1;
            let mut year = ((self.date.year - *years.start()).max(0) as usize).min(count - 1);
            let area = Rect::from_center_size(
                vec2(rect.center().x, rect.min.y + WHEEL_Y),
                vec2(rect.width(), WHEEL),
            );
            let picker = WheelPicker::new()
                .column(WheelColumn::new(&mut month, 12, |i| dates.months[i].into()).wraps().label("Month"))
                .column(
                    WheelColumn::new(&mut year, count, |i| (*years.start() + i as i32).to_string())
                        .label("Year"),
                );
            // Names of another length need columns of another width.
            if ui.in_rect((id, "wheels", dates.months), area, |ui| ui.add(picker)).changed && s.wheels {
                *self.date = Date::new(*years.start() + year as i32, month as u32 + 1, self.date.day);
            }
        }
        ui.opacity = opacity;

        if *self.date != before {
            *self.date = self.within(*self.date);
            s.month = first(*self.date);
            ui.ctx.request_repaint();
        }
        out.changed = *self.date != given;
        s.date = *self.date;
        ui.ctx.set(id, s);
        out
    }
}

/// Wheels for the hour and the minute, and for the half of the day with
/// [`DateStyle::twelve_hour`].
///
/// ```
/// # use rust_glass::prelude::*;
/// # fn f(ui: &mut Ui, alarm: &mut Time) {
/// ui.add(TimePicker::new(alarm).minute_step(5));
/// # }
/// ```
pub struct TimePicker<'a> {
    time: &'a mut Time,
    step: u32,
}

impl<'a> TimePicker<'a> {
    /// Creates wheels that show and edit `time`.
    pub fn new(time: &'a mut Time) -> Self {
        Self { time, step: 1 }
    }
    /// Offers every `step` minutes, such as 5. Use a divisor of 60.
    pub fn minute_step(mut self, step: u32) -> Self {
        self.step = step.clamp(1, 60);
        self
    }
}

impl Widget for TimePicker<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let step = self.step;
        let (mut hour, mut minute) = (self.time.hour as usize, (self.time.minute / step) as usize);
        let two = |v: u32| format!("{v:02}");
        let dates = ui.ctx.theme.dates;
        let mut half = (hour >= 12) as usize;
        let hours = if dates.twelve_hour {
            hour %= 12;
            WheelColumn::new(&mut hour, 12, |i| twelve(i as u32).to_string())
        } else {
            WheelColumn::new(&mut hour, 24, |i| two(i as u32))
        };
        let mut picker = WheelPicker::new().column(hours.wraps().label("Hour")).column(
            WheelColumn::new(&mut minute, 60_u32.div_ceil(step) as usize, |i| two(i as u32 * step))
                .wraps()
                .label("Minute"),
        );
        if dates.twelve_hour {
            let halves = WheelColumn::new(&mut half, 2, |i| dates.day_halves[i].into());
            picker = picker.column(halves.label("Half of the day"));
        }
        let r = ui.add(picker);
        if r.changed {
            let hour = if dates.twelve_hour { hour + half * 12 } else { hour };
            *self.time = Time::new(hour as u32, minute as u32 * step);
        }
        r
    }
}

/// A row with a date, a time or both. A click on one of them opens its picker
/// below the row, and a second click closes it.
///
/// ```
/// # use rust_glass::prelude::*;
/// # fn f(ui: &mut Ui, date: &mut Date, time: &mut Time) {
/// DateTimeRow::new("Starts").date(date).time(time).minute_step(5).show(ui);
/// # }
/// ```
pub struct DateTimeRow<'a> {
    title: &'a str,
    date: Option<&'a mut Date>,
    time: Option<&'a mut Time>,
    today: Option<Date>,
    step: u32,
    tint: Option<Color>,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Open {
    #[default]
    None,
    Date,
    Time,
}

impl<'a> DateTimeRow<'a> {
    /// Creates a row with a title.
    pub fn new(title: &'a str) -> Self {
        Self { title, date: None, time: None, today: None, step: 1, tint: None }
    }
    /// Shows and edits a date.
    pub fn date(mut self, date: &'a mut Date) -> Self {
        self.date = Some(date);
        self
    }
    /// Shows and edits a time.
    pub fn time(mut self, time: &'a mut Time) -> Self {
        self.time = Some(time);
        self
    }
    /// Marks today in the calendar. See [`DatePicker::today`].
    pub fn today(mut self, today: Date) -> Self {
        self.today = Some(today);
        self
    }
    /// Offers every `step` minutes. See [`TimePicker::minute_step`].
    pub fn minute_step(mut self, step: u32) -> Self {
        self.step = step;
        self
    }
    /// Sets the color of the calendar. See [`DatePicker::tint`].
    pub fn tint(mut self, tint: Color) -> Self {
        self.tint = Some(tint);
        self
    }

    /// Shows the row, and the open picker below it. Returns `true` when the
    /// date or the time changed.
    pub fn show(self, ui: &mut Ui) -> bool {
        let id = ui.make_id(("date and time", self.title));
        let mut open: Open = ui.ctx.get(id);
        let dates = ui.ctx.theme.dates;
        let date = self.date.as_ref().map(|d| (Open::Date, dates.date(**d)));
        let time = self.time.as_ref().map(|t| (Open::Time, dates.time(**t)));
        SettingsRow::new(self.title).show(ui, |ui| {
            for (which, text) in [date, time].into_iter().flatten() {
                if capsule(ui, &text, open == which).clicked {
                    open = if open == which { Open::None } else { which };
                }
            }
        });
        ui.ctx.set(id, open);
        let picker = match (open, self.date, self.time) {
            (Open::Date, Some(date), _) => {
                let mut picker = DatePicker::new(date);
                (picker.today, picker.tint) = (self.today, self.tint);
                Ok(picker)
            }
            (Open::Time, _, Some(time)) => Err(TimePicker::new(time).minute_step(self.step)),
            _ => return false,
        };
        ui.separator();
        ui.scope_id(id.with("picker"), |ui| match picker {
            Ok(date) => ui.add(date),
            Err(time) => ui.add(time),
        })
        .0
        .changed
    }
}

/// A value on a gray capsule.
fn capsule(ui: &mut Ui, text: &str, open: bool) -> Response {
    let size = ui.ctx.theme.body_size;
    let layout = ui.layout_text(text, &TextStyle::new(size));
    let r = ui.allocate_response(vec2(layout.size.x + size * 1.42, size * 2.06), Sense::Click);
    ui.focusable(r.id);
    if r.hovered {
        ui.ctx.cursor = Cursor::Pointer;
    }
    if let Some(n) = ui.access(r.id, Role::Button, r.rect) {
        n.value(text).expanded(open);
    }
    let color = ui.surface.text_color();
    let ink = if r.held { color.fade(0.7) } else { color };
    let mut p = ui.painter();
    p.fill(r.rect, Corner::Capsule, color.fade(0.1));
    p.text(r.rect.center() - layout.size * 0.5, &layout, ink);
    ui.focus_ring(r.id, r.rect, Corner::Capsule);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_fall_on_the_right_weekday() {
        assert_eq!(Date::new(2026, 12, 22).weekday(), 1);
        assert_eq!(Date::new(2027, 1, 1).weekday(), 4);
        assert_eq!(Date::new(2024, 2, 29).weekday(), 3);
        assert_eq!(Date::new(2000, 1, 1).weekday(), 5);
    }

    #[test]
    fn a_style_sets_the_clock_and_the_first_day() {
        let us = DateStyle { first_weekday: 6, twelve_hour: true, ..DateStyle::DEFAULT };
        for (hour, text) in [(0, "12:05 AM"), (1, "1:05 AM"), (12, "12:05 PM"), (23, "11:05 PM")] {
            assert_eq!(us.time(Time::new(hour, 5)), text);
            assert_eq!(DateStyle::DEFAULT.time(Time::new(hour, 5)), Time::new(hour, 5).to_string());
        }
        // A Tuesday and a Sunday.
        let days = [Date::new(2026, 12, 22), Date::new(2026, 12, 20)];
        assert_eq!(days.map(|d| us.column(d)), [2, 0]);
        assert_eq!(days.map(|d| DateStyle::DEFAULT.column(d)), [1, 6]);
        assert_eq!(us.date(days[0]), days[0].to_string());
    }

    #[test]
    fn days_and_months_carry_over() {
        assert_eq!(Date::new(2026, 12, 31).add_days(1), Date::new(2027, 1, 1));
        assert_eq!(Date::new(2028, 3, 1).add_days(-1), Date::new(2028, 2, 29));
        assert_eq!(Date::new(2026, 1, 31).add_months(1), Date::new(2026, 2, 28));
        assert_eq!(Date::new(2026, 1, 5).add_months(-1), Date::new(2025, 12, 5));
    }
}
