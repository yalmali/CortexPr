//! Slider, stepper and drag value.

use std::ops::RangeInclusive;

use crate::accessibility::{Action, Role};
use crate::animation::Tuning;
use crate::color::Color;
use crate::context::{Cursor, Response, Sense};
use crate::geometry::{Rect, lerp, smoothstep, vec2, within};
use crate::input::Key;
use crate::material::Corner;
use crate::paint::Feather;
use crate::text::{TextStyle, Weight};
use crate::ui::{Ui, Widget};
use crate::widgets::press::{PressEffect, rubber_band, shared_press};
use crate::widgets::thumb::{TRAVEL, load_thumb, store_thumb, thumb_glass, thumb_rect};

/// Slider with a droplet thumb. While held the thumb is a clear lens, so the
/// end of the filled track stays visible under the finger.
pub struct Slider<'a> {
    value: &'a mut f32,
    range: RangeInclusive<f32>,
    step: Option<f32>,
    ticks: Option<usize>,
    width: Option<f32>,
    scale: f32,
    tint: Option<Color>,
    knob: Option<Color>,
    track: Option<Color>,
}

impl<'a> Slider<'a> {
    /// Creates a slider for `value` within `range`.
    pub fn new(value: &'a mut f32, range: RangeInclusive<f32>) -> Self {
        Self {
            value,
            range,
            step: None,
            ticks: None,
            width: None,
            scale: 1.0,
            tint: None,
            knob: None,
            track: None,
        }
    }
    /// Snaps to multiples of `s`. Up to 12 steps show a tick mark each.
    pub fn step(mut self, s: f32) -> Self {
        self.step = Some(s);
        self
    }
    /// Draws `count` evenly spaced tick marks below the track, from one end
    /// to the other, such as 3 for the ends and the middle. The value stays
    /// continuous. 0 hides the marks of [`step`](Self::step).
    pub fn ticks(mut self, count: usize) -> Self {
        self.ticks = Some(count);
        self
    }
    /// Sets the width. The default is the width left, at most 420.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }
    /// Enlarges the track and the thumb.
    pub fn scale(mut self, s: f32) -> Self {
        self.scale = s;
        self
    }
    /// Sets the color of the filled part. The default is the accent color.
    pub fn tint(mut self, color: Color) -> Self {
        self.tint = Some(color);
        self
    }
    /// Sets the color of the thumb at rest.
    pub fn thumb_color(mut self, color: Color) -> Self {
        self.knob = Some(color);
        self
    }
    /// Sets the color of the empty part of the track.
    pub fn track_color(mut self, color: Color) -> Self {
        self.track = Some(color);
        self
    }
}

impl Widget for Slider<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let k = self.scale;
        let rest = vec2(37.0, 24.0) * k;
        let lifted = vec2(57.8, 37.0) * k;
        let track_h = 6.0 * k;
        let w = self.width.unwrap_or_else(|| ui.available_width().clamp(80.0, 420.0));
        let h = (rest.y + 8.0 * k).max(ui.ctx.theme.control_height.min(32.0));
        let mut r = ui.allocate_response_min(vec2(w, h), vec2(w.min(80.0), h), Sense::Drag);
        ui.focusable(r.id);
        let (lo, hi) = (*self.range.start(), *self.range.end());
        // A range may run from high to low; its start is on the left.
        let span = match hi - lo {
            s if s.is_finite() && s.abs() > 1e-6 => s,
            _ => 1e-6,
        };
        let step = self.step.filter(|s| s.is_finite() && *s > 0.0);
        // The thumb travels inside the track. All x values are relative to it.
        // The layout may give the slider less width than it asked for.
        let ox = r.rect.min.x;
        let w = r.rect.width();
        let ticks = self.ticks.unwrap_or_else(|| {
            let steps = step.map_or(0.0, |s| (span.abs() / s).round());
            if (1.0..=12.0).contains(&steps) { steps as usize + 1 } else { 0 }
        });
        // As on iOS the thumb runs a little past both ends of the track: its
        // center stops 11.5 points short of each end. With tick marks it
        // stops flush with them, over the first and the last mark.
        let past = TRAVEL_PAST_TRACK * k;
        let x0 = rest.x * 0.5 + if ticks > 1 { past } else { 0.0 };
        let x1 = (w - x0).max(x0);
        let mut d = load_thumb(ui.ctx, r.id, (x0, x1), 0);
        let to_x = |v: f32| x0 + (x1 - x0) * ((v - lo) / span).clamp(0.0, 1.0);

        // Grabbing the thumb keeps the offset to the pointer.
        #[derive(Clone, Copy, Default)]
        struct Grab(f32);
        let mut grab: Grab = ui.ctx.get(r.id);
        let mut over = 0.0;
        let before = *self.value;
        if let Some(p) = r.pointer
            && r.held
        {
            if r.pressed {
                let at = d.pos.value + ox;
                grab = Grab(if (p.x - at).abs() < lifted.x * 0.6 { p.x - at } else { 0.0 });
            }
            let x = p.x - ox - grab.0;
            over = rubber_band(x - within(x, x0, x1), 10.0 * k);
            let mut v = lo + span * ((x - x0) / (x1 - x0).max(1.0)).clamp(0.0, 1.0);
            if let Some(s) = step {
                v = lo + ((v - lo) / s).round() * s;
            }
            *self.value = within(v, lo, hi);
        }
        ui.ctx.set(r.id, grab);
        if r.focused {
            // Right and up go towards the end of the range.
            let s = step.map_or(span / 40.0, |s| s * span.signum());
            if ui.ctx.input.take_key(Key::Right) || ui.ctx.input.take_key(Key::Up) {
                *self.value = within(*self.value + s, lo, hi);
            }
            if ui.ctx.input.take_key(Key::Left) || ui.ctx.input.take_key(Key::Down) {
                *self.value = within(*self.value - s, lo, hi);
            }
        }
        if let Some(v) = ui.ctx.take_access_number(r.id) {
            *self.value = within(v as f32, lo, hi);
        }
        if let Some(n) = ui.access(r.id, Role::Slider, r.rect) {
            n.numeric(*self.value as f64, lo.min(hi) as f64, lo.max(hi) as f64, step.map(|s| s as f64));
        }
        r.changed = before != *self.value;
        if r.hovered || r.held {
            ui.ctx.cursor = Cursor::Grab;
        }

        let target = to_x(*self.value) + over;
        // Tight under the finger, loose while catching up after a press elsewhere.
        let gap = (d.pos.value - target).abs() / lifted.x;
        let follow = if r.held && step.is_none() {
            Tuning::new(0.085 + 0.16 * smoothstep(0.4, 1.6, gap), 0.92)
        } else {
            TRAVEL
        };
        let f = d.step(ui.ctx, target, follow, r.held, rest, lifted);
        store_thumb(ui.ctx, r.id, d);
        let px = ox + d.pos.value;

        let cy = r.rect.center().y;
        let accent = self.tint.unwrap_or(ui.ctx.theme.accent);
        let track_c = self.track.unwrap_or(ui.surface.track_color());
        let knob = self.knob.unwrap_or(ui.surface.thumb_color());
        let track = Rect::from_center_size(r.rect.center(), vec2(w - 2.0 * past, track_h));
        let thumb = thumb_rect(ui.ctx, vec2(px, cy), &f);
        let glass = thumb_glass(ui.ctx, thumb, &f, knob, k);
        let tick_c = Color::black(0.25).lerp(Color::WHITE.alpha(0.11), ui.surface.darkness());
        let mut p = ui.painter();
        p.fill(track, Corner::Circular(track_h), track_c);
        // The fill ends under the middle of the thumb. Only once the edge of
        // the lifted thumb passes the end of the track does the end of the
        // fill leave the middle, so it reaches the end of the track with the
        // thumb at the end and is empty with the thumb at the start.
        let end = fill_end(ox + d.pos.value, track, ox + x0, ox + x1, lifted.x * 0.5);
        if end - track.min.x >= track_h {
            p.fill(Rect { min: track.min, max: vec2(end, track.max.y) }, Corner::Circular(track_h), accent);
        } else if end > track.min.x + 0.01 {
            let cut = Rect { min: track.min - vec2(1.0, 1.0), max: vec2(end, track.max.y + 1.0) };
            let m = p.add_mask(cut, 0.0, false, Feather::default());
            let cap = Rect { min: track.min, max: vec2(track.min.x + track_h, track.max.y) };
            p.with_mask(m, |p| p.fill(cap, Corner::Circular(track_h), accent));
        }
        if ticks > 1 {
            // The marks of steps sit where the value snaps, which leaves a
            // rest at the end when the steps do not fill the range.
            let apart = match (self.ticks, step) {
                (None, Some(s)) => s / span.abs(),
                _ => 1.0 / (ticks - 1) as f32,
            };
            // More marks than fit would only draw a line.
            for i in 0..ticks.min(((x1 - x0) / (4.0 * k)) as usize + 2) {
                let x = ox + lerp(x0, x1, (i as f32 * apart).min(1.0));
                let dot = Rect::from_center_size(vec2(x, cy + 8.4 * k), vec2(3.0, 3.0) * k);
                p.fill(dot, Corner::Circular(1.5 * k), tick_c);
            }
        }
        p.glass(&glass);
        ui.focus_ring(r.id, thumb, Corner::Capsule);
        r
    }
}

/// How far the thumb of a slider runs past each end of the track, in points
/// at scale 1, measured on iOS.
const TRAVEL_PAST_TRACK: f32 = 7.0;

/// Where the fill of a slider ends with the thumb centered at `c`. The thumb
/// travels from `x0` to `x1`, inside the ends of `track`, and is `half` wide
/// on each side when lifted. In the middle the fill ends at the center of
/// the thumb. Once the edge of the thumb passes the end of the track the end
/// of the fill eases away from the center to that end of the track, with no
/// kink where it leaves the center.
fn fill_end(c: f32, track: Rect, x0: f32, x1: f32, half: f32) -> f32 {
    let ease = |c: f32, x: f32, end: f32| {
        // How far the center is from the end of the track at the end of its
        // travel, and how long it takes to come back to the center.
        let gap = x - end;
        let span = (end + half * gap.signum() - x).abs().max(1.0);
        let u = ((c - x) / (span * gap.signum())).clamp(0.0, 1.0);
        if (c - x) * gap.signum() <= 0.0 { end } else { c - gap * (1.0 - u) * (1.0 - u) }
    };
    let e = if c - x0 < x1 - c { ease(c, x0, track.min.x) } else { ease(c, x1, track.max.x) };
    within(e, track.min.x, track.max.x)
}

/// Drag left and right, or use the arrows, to change a number.
pub struct DragValue<'a> {
    value: &'a mut f32,
    speed: f32,
    range: RangeInclusive<f32>,
    decimals: usize,
    suffix: &'a str,
}

impl<'a> DragValue<'a> {
    /// Creates a field for `value`.
    pub fn new(value: &'a mut f32) -> Self {
        Self { value, speed: 0.1, range: f32::MIN..=f32::MAX, decimals: 1, suffix: "" }
    }
    /// Sets how much the value changes per point of pointer movement.
    pub fn speed(mut self, speed: f32) -> Self {
        self.speed = speed;
        self
    }
    /// Keeps the value within `range`.
    pub fn range(mut self, range: RangeInclusive<f32>) -> Self {
        self.range = range;
        self
    }
    /// Sets the number of decimals shown.
    pub fn decimals(mut self, decimals: usize) -> Self {
        self.decimals = decimals;
        self
    }
    /// Shows `suffix` after the number, such as a unit.
    pub fn suffix(mut self, suffix: &'a str) -> Self {
        self.suffix = suffix;
        self
    }
}

impl Widget for DragValue<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let text = format!("{:.*}{}", self.decimals, *self.value, self.suffix);
        let st = TextStyle::new(ui.ctx.theme.body_size).weight(Weight::Medium);
        let l = ui.layout_text(&text, &st);
        let size = vec2((l.size.x + 26.0).max(64.0), 30.0);
        let mut r = ui.allocate_response_min(size, size, Sense::Drag);
        ui.focusable(r.id);
        if r.hovered || r.held {
            ui.ctx.cursor = Cursor::ResizeHorizontal;
        }
        let (lo, hi) = (*self.range.start(), *self.range.end());
        let before = *self.value;
        if r.held {
            *self.value = within(*self.value + r.delta.x * self.speed, lo, hi);
        }
        if r.focused {
            let d = ui.ctx.input.key(Key::Right) as i32 - ui.ctx.input.key(Key::Left) as i32;
            *self.value = within(*self.value + d as f32 * self.speed, lo, hi);
        }
        if let Some(v) = ui.ctx.take_access_number(r.id) {
            *self.value = within(v as f32, lo, hi);
        }
        if let Some(n) = ui.access(r.id, Role::SpinButton, r.rect) {
            let (least, most) = (lo.min(hi) as f64, lo.max(hi) as f64);
            n.numeric(*self.value as f64, least, most, Some(self.speed as f64)).value(text.clone());
        }
        r.changed = before != *self.value;
        let gel = PressEffect::update(ui.ctx, &r, 0.6);
        let (c, t) = (ui.surface.fill_color(), ui.surface.text_color());
        let mut p = ui.painter();
        p.fill(gel.rect, 9.0, c.fade(1.0 + gel.hover * 0.6));
        p.text_centered(gel.rect, &l, t, gel.scale);
        ui.focus_ring(r.id, gel.rect, 9.0);
        r
    }
}

/// Minus and plus buttons on one capsule.
pub struct Stepper<'a> {
    value: &'a mut i32,
    range: RangeInclusive<i32>,
}

impl<'a> Stepper<'a> {
    /// Creates a stepper that changes `value` by one within `range`.
    pub fn new(value: &'a mut i32, range: RangeInclusive<i32>) -> Self {
        Self { value, range }
    }
}

impl Widget for Stepper<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let size = vec2(92.0, 32.0);
        let rect = ui.allocate_fixed(size);
        let id = ui.next_id();
        let mut res = ui.interact(id, rect, Sense::Hover);
        let mid = rect.center().x;
        let l = Rect { min: rect.min, max: vec2(mid, rect.max.y) };
        let rr = Rect { min: vec2(mid, rect.min.y), max: rect.max };
        let a = ui.interact(id.with(0), l, Sense::Click);
        let b = ui.interact(id.with(1), rr, Sense::Click);
        ui.focusable(id);
        let before = *self.value;
        if res.focused {
            // As on a slider: right and up count up.
            let input = &mut ui.ctx.input;
            let up = input.take_key(Key::Right) | input.take_key(Key::Up);
            let down = input.take_key(Key::Left) | input.take_key(Key::Down);
            *self.value = self.value.saturating_add(up as i32 - down as i32);
        }
        if a.clicked || ui.ctx.access_requested(id, &Action::Decrement) {
            *self.value = self.value.saturating_sub(1);
        }
        if b.clicked || ui.ctx.access_requested(id, &Action::Increment) {
            *self.value = self.value.saturating_add(1);
        }
        if let Some(v) = ui.ctx.take_access_number(id) {
            *self.value = v.round() as i32;
        }
        let (lo, hi) = (*self.range.start(), *self.range.end());
        let (lo, hi) = (lo.min(hi), lo.max(hi));
        *self.value = (*self.value).clamp(lo, hi);
        if let Some(n) = ui.access(id, Role::SpinButton, rect) {
            n.numeric(*self.value as f64, lo as f64, hi as f64, Some(1.0));
        }
        if let Some(n) = ui.access(a.id, Role::Button, l) {
            n.label("Decrease");
        }
        if let Some(n) = ui.access(b.id, Role::Button, rr) {
            n.label("Increase");
        }
        res.changed = before != *self.value;
        let gel = PressEffect::update(ui.ctx, &shared_press(id, rect, [&a, &b]), 1.0);
        let bar = gel.rect;
        let can = (*self.value > lo, *self.value < hi);
        let mut color = ui.surface.text_color();
        if ui.surface.is_glass() {
            let c = ui.surface.fill_color();
            ui.painter().fill(bar, Corner::Capsule, c);
        } else {
            let m = ui.ctx.theme.regular;
            let mut g = crate::material::Glass::new(bar, Corner::Capsule, m);
            color = ui.ctx.prepare_glass(id, &mut g, true).surface().text_color();
            gel.apply(&mut g);
            ui.painter().glass(&g);
        }
        let sep = color.alpha(0.16);
        let mid = bar.center().x;
        let mut p = ui.painter();
        p.icon(
            vec2(mid - bar.width() * 0.25, bar.center().y),
            16.0 * gel.scale,
            crate::icon::Icon::Minus,
            color.fade(if can.0 { 1.0 } else { 0.3 }),
        );
        p.icon(
            vec2(mid + bar.width() * 0.25, bar.center().y),
            16.0 * gel.scale,
            crate::icon::Icon::Plus,
            color.fade(if can.1 { 1.0 } else { 0.3 }),
        );
        p.line(vec2(mid, bar.min.y + 8.0), vec2(mid, bar.max.y - 8.0), 1.0, sep);
        ui.focus_ring(id, bar, Corner::Capsule);
        res
    }
}

impl Ui<'_> {
    /// Adds a slider for `value` within `range`.
    pub fn slider(&mut self, value: &mut f32, range: RangeInclusive<f32>) -> Response {
        self.add(Slider::new(value, range))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fill_ends_under_the_middle_of_the_thumb_until_the_ends() {
        // A slider 300 wide at scale 1: travel 18.5 to 281.5, track 7 to 293,
        // lifted thumb 25.2 to each side.
        let track = Rect::from_min_size(vec2(7.0, 0.0), vec2(286.0, 7.2));
        let at = |c: f32| fill_end(c, track, 18.5, 281.5, 25.2);
        assert_eq!(at(18.5), 7.0);
        assert_eq!(at(281.5), 293.0);
        assert_eq!(at(0.0), 7.0);
        assert_eq!(at(300.0), 293.0);
        for c in [32.2, 60.0, 150.0, 240.0, 267.8] {
            assert!((at(c) - c).abs() < 1e-3, "{c}: {}", at(c));
        }
        // It moves on without going back or jumping.
        let mut last = at(18.5);
        for i in 1..=2630 {
            let c = 18.5 + i as f32 * 0.1;
            let e = at(c);
            assert!(e >= last && e - last < 0.3, "{c}: {last} then {e}");
            last = e;
        }
    }
}
