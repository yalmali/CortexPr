//! Wheels with rows of text to pick from.
//!
//! Shape and motion are measured on iOS 27 Calendar at 60 fps.

use std::f32::consts::FRAC_PI_2;

use crate::accessibility::Role;
use crate::animation::{Spring, Tuning};
use crate::context::{Cursor, Id, Response, Sense};
use crate::geometry::{Rect, smoothstep, vec2};
use crate::input::{Key, SLOP};
use crate::material::Corner;
use crate::text::TextStyle;
use crate::ui::{Ui, Widget};
use crate::widgets::press::{finger_speed, rubber_band};

/// Height of a wheel picker.
pub(crate) const HEIGHT: f32 = 216.0;
/// Radius of the wheel, and the length of its rim one row takes.
const RADIUS: f32 = 87.7;
const ROW: f32 = 32.0;
/// The band over the chosen row, and its distance from the sides.
const BAND: f32 = 34.0;
const BAND_INSET: f32 = 9.0;
/// Size of the text, and how much larger it is inside the band.
const TEXT: f32 = 21.0;
const LENS: f32 = 1.11;
/// Between two columns.
const GAP: f32 = 52.0;
/// How far away the eye is. The far rows of the wheel are smaller.
const EYE: f32 = 800.0;
/// Decay of a throw per second, and the speed in rows per second at which the
/// wheel stops: it runs out evenly and clicks onto its row while it still
/// turns a little, instead of creeping there. This is how a scroll view of
/// iOS slows down, 0.998 per millisecond. Fits two throws of iOS 27 Calendar
/// within 0.02 rows.
const GLIDE: f32 = 2.0;
const CLICK: f32 = 0.3;
/// From between two rows to the nearest one. Let go there, the wheel is drawn
/// to the row like to a magnet, at full pull from the first frame: it closes
/// the distance at this rate per second, measured on iOS 27 Calendar.
const SETTLE: Tuning = Tuning::new(0.42, 1.0);
const PULL: f32 = 12.0;
/// Seconds a clicked row takes to the band.
const STEP: f32 = 0.29;

/// One column of a [`WheelPicker`].
pub struct WheelColumn<'a> {
    selected: &'a mut usize,
    count: usize,
    text: Box<dyn Fn(usize) -> String + 'a>,
    wraps: bool,
    label: &'a str,
}

impl<'a> WheelColumn<'a> {
    /// Creates a column of `count` rows that shows and edits the index
    /// `selected`. `text` names each row.
    pub fn new(selected: &'a mut usize, count: usize, text: impl Fn(usize) -> String + 'a) -> Self {
        Self { selected, count, text: Box::new(text), wraps: false, label: "" }
    }
    /// The first row follows the last one, as for hours.
    pub fn wraps(mut self) -> Self {
        self.wraps = true;
        self
    }
    /// Names the column for screen readers.
    pub fn label(mut self, label: &'a str) -> Self {
        self.label = label;
        self
    }

    /// The row at `position` of the rim.
    fn row(&self, position: i64) -> Option<usize> {
        let n = self.count as i64;
        let row = if self.wraps && n > 0 { position.rem_euclid(n) } else { position };
        (0..n).contains(&row).then_some(row as usize)
    }
}

/// Wheels to pick a value from, side by side, as in a time picker. A drag
/// turns a wheel, a throw goes on and ends on a row, and a click brings a row
/// to the band. The value changes once the wheel rests.
///
/// ```
/// # use rust_glass::prelude::*;
/// # fn f(ui: &mut Ui, size: &mut usize, count: &mut usize) {
/// const SIZES: [&str; 3] = ["Small", "Medium", "Large"];
/// let picker = WheelPicker::new()
///     .column(WheelColumn::new(size, 3, |i| SIZES[i].to_string()).label("Size"))
///     .column(WheelColumn::new(count, 12, |i| (i + 1).to_string()).label("Count"));
/// if ui.add(picker).changed {
///     println!("{} {}", *count + 1, SIZES[*size]);
/// }
/// # }
/// ```
#[derive(Default)]
pub struct WheelPicker<'a> {
    columns: Vec<WheelColumn<'a>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Motion {
    Rest,
    Drag,
    /// To a row at the end of a throw.
    Glide(f32),
    Settle(f32),
    /// To a row in even time: from, to, and how long.
    Step(f32, f32, f32),
}

#[derive(Clone, Copy)]
struct State {
    /// The row in the band, with the part to the next one.
    at: Spring,
    motion: Motion,
    /// The value as the wheel last showed it.
    selected: usize,
    grab: f32,
    speed: f32,
    /// The press moved, or caught a wheel that turned.
    dragged: bool,
    wheel: f32,
    /// Width of the widest text.
    width: f32,
    count: usize,
}

impl State {
    /// Where the wheel is going.
    fn target(&self) -> f32 {
        match self.motion {
            Motion::Glide(to) | Motion::Settle(to) | Motion::Step(_, to, _) => to,
            _ => self.at.value.round(),
        }
    }
}

impl<'a> WheelPicker<'a> {
    /// Creates a picker without columns.
    pub fn new() -> Self {
        Self::default()
    }
    /// Adds a column to the right of the others.
    pub fn column(mut self, column: WheelColumn<'a>) -> Self {
        self.columns.push(column);
        self
    }

    /// Moves a column and gives back its position on the rim.
    fn turn(ui: &mut Ui, column: &mut WheelColumn, id: Id, s: &mut State, rect: Rect) -> Response {
        let mut r = ui.interact(id, rect, Sense::Drag);
        ui.focusable(id);
        if r.hovered {
            ui.ctx.cursor = Cursor::Pointer;
        }
        let dt = ui.ctx.dt;
        let last = column.count as f32 - 1.0;
        let end = |v: f32| if column.wraps { v } else { v.max(0.0).min(last) };
        // Set from outside: the wheel turns there, the short way round.
        if *column.selected != s.selected {
            s.selected = *column.selected;
            let (n, mut to) = (column.count as f32, s.selected as f32);
            if column.wraps {
                to += ((s.at.value - to) / n).round() * n;
            }
            s.motion = Motion::Settle(end(to));
        }
        let y = r.pointer.map_or(0.0, |p| p.y);
        if r.pressed {
            s.dragged = s.motion != Motion::Rest;
            s.motion = Motion::Drag;
            s.speed = 0.0;
            s.grab = s.at.value + y / ROW;
        }
        if s.motion == Motion::Drag {
            if r.held {
                s.dragged |= (y - ui.ctx.input.press_origin.y).abs() > SLOP;
                if s.dragged {
                    let raw = s.grab - y / ROW;
                    let to = end(raw) + rubber_band(raw - end(raw), HEIGHT / ROW);
                    s.speed = finger_speed(s.speed, to - s.at.value, dt);
                    s.at.set(to);
                    // A finger that holds still loses its speed, so letting go
                    // later throws nothing.
                    if s.speed.abs() > CLICK {
                        ui.ctx.request_repaint();
                    } else {
                        s.speed = 0.0;
                    }
                }
            } else if !s.dragged && r.clicked {
                // The row under the pointer, on the front of the wheel.
                let across = ((y - rect.center().y) / RADIUS).clamp(-1.0, 1.0).asin();
                let to = end((s.at.value + across * RADIUS / ROW).round());
                s.motion = Motion::Step(s.at.value, to, 0.0);
            } else {
                let run = (s.speed.abs() - CLICK).max(0.0) / GLIDE;
                let to = (s.at.value + run.copysign(s.speed)).round();
                let far = (to - s.at.value).abs() >= 1.0;
                let inside = s.at.value == end(s.at.value);
                s.at.velocity = if far || !inside { s.speed } else { (end(to) - s.at.value) * PULL };
                s.motion = if far { Motion::Glide(to) } else { Motion::Settle(end(to)) };
            }
        }
        // A notch of the wheel is one row or a little more.
        s.wheel -= ui.scroll_wheel(id, rect, false, true).y / ROW;
        let mut rows = s.wheel.trunc();
        s.wheel -= rows;
        if r.focused {
            rows += ui.ctx.input.take_key(Key::Down) as u32 as f32;
            rows -= ui.ctx.input.take_key(Key::Up) as u32 as f32;
        }
        if rows != 0.0 && s.motion != Motion::Drag {
            s.motion = Motion::Settle(end(s.target() + rows));
        }
        if let Some(v) = ui.ctx.take_access_number(id) {
            s.motion = Motion::Settle(((v - 1.0) as f32).max(0.0).min(last).round());
        }

        let land = |s: &mut State, to: f32| {
            s.at.set(to);
            s.motion = Motion::Rest;
        };
        match s.motion {
            Motion::Glide(to) => {
                let left = to - s.at.value;
                // As if it ran on a little past the row, which stops it.
                let past = CLICK / GLIDE;
                let rest = (left.abs() + past) * (-GLIDE * dt).exp() - past;
                let at = to - rest.max(0.0).copysign(left);
                s.at.set(at);
                if at != end(at) {
                    s.at.velocity = (left.abs() + past).copysign(left) * GLIDE;
                    s.motion = Motion::Settle(end(at));
                } else if rest <= 0.0 {
                    land(s, to);
                }
            }
            Motion::Settle(to) => {
                if !s.at.step(to, ui.ctx.tuning(SETTLE), dt) {
                    land(s, to);
                }
            }
            Motion::Step(from, to, t) => {
                let t = t + dt;
                let part = if ui.ctx.theme.reduce_motion { 1.0 } else { smoothstep(0.0, STEP, t) };
                s.at.set(from + (to - from) * part);
                s.motion = Motion::Step(from, to, t);
                if part >= 1.0 {
                    land(s, to);
                }
            }
            Motion::Rest | Motion::Drag => {}
        }
        if s.motion == Motion::Rest {
            if let Some(row) = column.row(s.at.value.round() as i64) {
                r.changed = row != *column.selected;
                s.selected = row;
                *column.selected = row;
                // Small again, so turning on and on loses no precision.
                s.at.set(row as f32);
            }
        } else if s.motion != Motion::Drag {
            ui.ctx.request_repaint();
        }
        let value = column.row(s.target() as i64).map(|i| (column.text)(i)).unwrap_or_default();
        if let Some(n) = ui.access(id, Role::SpinButton, rect) {
            n.label(column.label).value(value);
            n.numeric(s.selected as f64 + 1.0, 1.0, column.count as f64, Some(1.0));
        }
        r
    }
}

impl Widget for WheelPicker<'_> {
    fn ui(mut self, ui: &mut Ui) -> Response {
        let id = ui.next_id();
        let style = TextStyle::new(TEXT);
        let mut states = Vec::with_capacity(self.columns.len());
        for (i, column) in self.columns.iter_mut().enumerate() {
            let id = id.with(i);
            let first = (*column.selected).min(column.count.saturating_sub(1));
            let mut s: State = ui.ctx.try_get(id).unwrap_or(State {
                at: Spring::new(first as f32),
                motion: Motion::Rest,
                selected: *column.selected,
                grab: 0.0,
                speed: 0.0,
                dragged: false,
                wheel: 0.0,
                width: 0.0,
                count: usize::MAX,
            });
            if s.count != column.count {
                s.count = column.count;
                s.width = 0.0;
                // A sample is enough for long columns of numbers.
                for row in (0..column.count).step_by(column.count / 64 + 1) {
                    s.width = s.width.max(ui.layout_text(&(column.text)(row), &style).size.x);
                }
            }
            states.push((id, s));
        }
        let texts: f32 = states.iter().map(|(_, s)| s.width).sum();
        let gaps = states.len().saturating_sub(1) as f32;
        let least = texts * LENS + (gaps * 12.0) + BAND_INSET * 4.0;
        let rect = ui.allocate_min(vec2(ui.available_width(), HEIGHT), vec2(least, HEIGHT));
        let mut out = Response::idle(id, rect, ui.ctx.input.pointer);
        let room = rect.width() - BAND_INSET * 4.0 - texts;
        let gap = GAP.min(room / gaps.max(1.0)).max(0.0);
        let center = rect.center();
        let band = Rect::from_center_size(center, vec2((rect.width() - BAND_INSET * 2.0).max(0.0), BAND));
        let color = ui.surface.text_color();
        ui.painter().fill(band, Corner::Capsule, color.fade(0.05));

        let mut left = center.x - (texts + gap * gaps) * 0.5;
        let columns = states.len();
        for (i, (column, (id, mut s))) in self.columns.iter_mut().zip(states).enumerate() {
            let from = if i == 0 { rect.min.x } else { left - gap * 0.5 };
            let to = if i + 1 == columns { rect.max.x } else { left + s.width + gap * 0.5 };
            let hit = Rect { min: vec2(from, center.y - RADIUS), max: vec2(to, center.y + RADIUS) };
            if column.count > 0 {
                let r = Self::turn(ui, column, id, &mut s, hit);
                out.changed |= r.changed;
                out.hovered |= r.hovered;
                out.held |= r.held;
            }
            let at = s.at.value;
            let middle = left + s.width * 0.5;
            for position in (at - 4.3).ceil() as i64..=(at + 4.3).floor() as i64 {
                let Some(row) = column.row(position) else { continue };
                let angle = (position as f32 - at) * ROW / RADIUS;
                if angle.abs() >= FRAC_PI_2 {
                    continue;
                }
                let (sin, cos) = angle.sin_cos();
                let text = ui.layout_text(&(column.text)(row), &style);
                let y = center.y + RADIUS * sin;
                let half = text.size.y * 0.5 * cos;
                // Text at rest has its baseline on a whole pixel. The wheel
                // turns around that place, so no row hops when it stops.
                let ppp = ui.ctx.pixels_per_point;
                let base =
                    (center.y - text.size.y * 0.5 + text.glyphs.first().map_or(0.0, |g| g.pos.y)) * ppp;
                let place = vec2(left, y - text.size.y * 0.5 + (base.round() - base) / ppp);
                let near = 1.0 / (1.0 + RADIUS * (1.0 - cos) / EYE);
                let mut p = ui.painter();
                let clip = p.clip;
                p.text_squash = cos;
                // The band is a lens: the text is larger and darker in it.
                if y + half * LENS > band.min.y && y - half * LENS < band.max.y {
                    p.clip = clip.intersect(band);
                    p.text_scaled(place, &text, color, LENS * near, vec2(middle, y));
                }
                let quiet = color.fade(0.4 * (cos * 1.2).min(1.0));
                for (above, below) in [(rect.min.y, band.min.y), (band.max.y, rect.max.y)] {
                    if y + half > above && y - half < below {
                        let part = Rect { min: vec2(clip.min.x, above), max: vec2(clip.max.x, below) };
                        p.clip = clip.intersect(part);
                        p.text_scaled(place, &text, quiet, near, vec2(center.x, y));
                    }
                }
                p.clip = clip;
                p.text_squash = 1.0;
            }
            let ring = vec2(s.width * LENS + 16.0, BAND);
            ui.focus_ring(id, Rect::from_center_size(vec2(middle, center.y), ring), Corner::Capsule);
            ui.ctx.set(id, s);
            left += s.width + gap;
        }
        out
    }
}
