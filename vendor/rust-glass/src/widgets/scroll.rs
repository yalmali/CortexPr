//! Scroll areas: vertical, horizontal, both, and long lists that lay out
//! only the visible rows.

use std::ops::Range;

use crate::animation::{POINTS, Spring, Tuning};
use crate::color::Color;
use crate::context::{Id, Sense};
use crate::geometry::{Rect, Vec2, smoothstep, vec2};
use crate::material::Corner;
use crate::paint::Feather;
use crate::ui::Ui;
use crate::widgets::press::{finger_speed, rubber_band};
use crate::widgets::progress::{PETALS, petals, turning};

/// Scrolling with smooth wheel steps, elastic ends and overlay scroll bars.
/// Vertical by default; [`Self::horizontal`] lays the content out in a row
/// and [`Self::both`] scrolls on two axes. `fade` dissolves content at the
/// edges, which keeps floating glass legible without a solid bar behind it.
///
/// A finger drags the content: it follows, glides on after the release and
/// gives at the ends, as on iOS.
///
/// Long lists draw only what is visible with [`Self::show_rows`].
pub struct ScrollArea<'a> {
    height: Option<f32>,
    width: Option<f32>,
    x: bool,
    y: bool,
    content_width: Option<f32>,
    fade: Feather,
    inset_top: f32,
    inset_bottom: f32,
    bar_inset: f32,
    id: &'static str,
    refresh: Option<&'a mut bool>,
}

/// How fast content pulled past an end returns, as the rate of its decay per
/// second.
const RETURN: f32 = 47.0;
/// How fast a throw slows down, as the rate of its decay per second. Content
/// loses 0.2 percent of its speed in each millisecond, as on iOS.
const GLIDE: f32 = 2.0;
/// Content pulled past an end by a finger goes back. Fitted to iOS 27 Mail.
const BOUNCE: Tuning = Tuning::new(0.56, 1.0);

/// How far the list stays down during a refresh.
const HOLD: f32 = 60.0;
/// Pull that starts a refresh, at most this part of the height.
const TRIGGER: (f32, f32) = (170.0, 0.2);
/// Where the petals of the spinner appear, as parts of that pull.
const APPEAR: [f32; PETALS] = [0.09, 0.24, 0.54, 0.63, 0.68, 0.73, 0.76, 0.78];
/// Diameter of the spinner, and its center below the top of the content.
const SPINNER: f32 = 29.7;
const SPINNER_Y: f32 = 40.0;
/// Seconds the list takes to close after a refresh.
const CLOSE: f32 = 0.31;

/// What moves an axis.
#[derive(Clone, Copy, Default, PartialEq)]
enum Motion {
    /// The wheel, a scroll bar or nothing.
    #[default]
    Wheel,
    Finger,
    /// Gliding on after a release, in points per second.
    Glide(f32),
    /// Back to the target after a pull.
    Bounce,
    /// Up again after a refresh: where from, and for how long.
    Close(f32, f32),
}

#[derive(Clone, Copy, Default)]
struct Axis {
    offset: Spring,
    target: f32,
    content: f32,
    grab: f32,
    motion: Motion,
    /// Speed of the finger, in points per second.
    speed: f32,
    /// The end the finger pulls from.
    low: f32,
}

#[derive(Clone, Copy, Default)]
struct State {
    axes: [Axis; 2],
    bar: Spring,
    last_move: f64,
    /// The minimum of the content in the frame before.
    content_min: Vec2,
    /// Size of the view.
    view: Vec2,
    /// A refresh runs, and since when.
    refreshing: bool,
    since: f64,
}

impl Default for ScrollArea<'_> {
    fn default() -> Self {
        Self::new()
    }
}

/// How far a finger went for an elastic end to give by `y`.
fn unband(y: f32, limit: f32) -> f32 {
    y * limit / (limit - y.abs()).max(1.0) / 0.55
}

impl<'a> ScrollArea<'a> {
    /// Vertical scrolling.
    pub fn new() -> Self {
        Self {
            height: None,
            width: None,
            x: false,
            y: true,
            content_width: None,
            fade: Feather::default(),
            inset_top: 0.0,
            inset_bottom: 0.0,
            bar_inset: 4.0,
            id: "scroll",
            refresh: None,
        }
    }
    /// Horizontal scrolling. Children are placed side by side and centered
    /// on the height of the area. Vertical wheel movement passes to the area
    /// around it; shift with the wheel or a sideways swipe scrolls this one.
    pub fn horizontal() -> Self {
        Self { x: true, y: false, ..Self::new() }
    }
    /// Scrolling on both axes, for content larger than the view both ways.
    /// Children are stacked vertically in a column [`Self::content_width`]
    /// wide, or as wide as they need when that is not set.
    pub fn both() -> Self {
        Self { x: true, ..Self::new() }
    }
    /// Names the area. Needed when one `Ui` holds more than one scroll area.
    pub fn id(mut self, id: &'static str) -> Self {
        self.id = id;
        self
    }
    /// Sets the height. The default is the height left in the layout.
    pub fn height(mut self, height: f32) -> Self {
        self.height = Some(height);
        self
    }
    /// Sets the width. The default is the width left in the layout.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }
    /// Width of the column the content is laid out in. A vertical area
    /// centers a narrower column and keeps the scroll bar at its own edge, so
    /// a readable column in a wide window still scrolls from the window edge.
    /// For [`Self::both`] it is the width of the content.
    pub fn content_width(mut self, w: f32) -> Self {
        self.content_width = Some(w);
        self
    }
    /// Distance of the scroll bars from the edges of the area, in points.
    /// The default is 4.
    pub fn bar_inset(mut self, inset: f32) -> Self {
        self.bar_inset = inset.max(0.0);
        self
    }
    /// Dissolve content over this distance at the top and bottom.
    pub fn fade(mut self, top: f32, bottom: f32) -> Self {
        self.fade.top = top;
        self.fade.bottom = bottom;
        self
    }
    /// Dissolve content over this distance at the left and right.
    pub fn fade_sides(mut self, left: f32, right: f32) -> Self {
        self.fade.left = left;
        self.fade.right = right;
        self
    }
    /// Space kept free for floating bars. Content scrolls below them.
    pub fn insets(mut self, top: f32, bottom: f32) -> Self {
        self.inset_top = top;
        self.inset_bottom = bottom;
        self
    }

    /// Lets a finger refresh the content by pulling it down: a spinner fills
    /// with the pull and `refreshing` turns `true`. The content stays down
    /// until the app sets it back to `false`. Setting it to `true` shows the
    /// spinner too, for a refresh that a key or a button started.
    ///
    /// ```
    /// # use rust_glass::prelude::*;
    /// # fn f(ui: &mut Ui, refreshing: &mut bool, mail: &[String]) {
    /// ScrollArea::new().refresh(refreshing).show(ui, |ui| {
    ///     for message in mail {
    ///         ui.label(message);
    ///     }
    /// });
    /// # }
    /// ```
    pub fn refresh(mut self, refreshing: &'a mut bool) -> Self {
        self.refresh = Some(refreshing);
        self
    }

    /// Shows the area with the content drawn by `f`.
    pub fn show<R>(self, ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> R {
        self.show_inner(ui, |ui, _| f(ui))
    }

    /// A vertical list of `count` rows, each `row_height` tall, of which only
    /// the visible ones are laid out. `f` gets the range of rows to draw and
    /// must give each row exactly `row_height`.
    ///
    /// ```
    /// # use rust_glass::prelude::*;
    /// # fn f(ui: &mut Ui, names: &[String]) {
    /// ScrollArea::new().height(300.0).show_rows(ui, 28.0, names.len(), |ui, rows| {
    ///     for i in rows {
    ///         ui.label(&names[i]);
    ///     }
    /// });
    /// # }
    /// ```
    pub fn show_rows<R>(
        self,
        ui: &mut Ui,
        row_height: f32,
        count: usize,
        f: impl FnOnce(&mut Ui, Range<usize>) -> R,
    ) -> R {
        let inset = self.inset_top;
        self.show_inner(ui, |ui, visible| {
            // A row without a height would make every row visible.
            let stride = (row_height + ui.spacing).max(1.0);
            let top = (visible.min.y - inset).max(0.0);
            let first = ((top / stride).floor() as usize).min(count);
            let n = ((visible.height() / stride).ceil() as usize).saturating_add(2);
            let last = first.saturating_add(n).min(count);
            ui.space(first as f32 * stride);
            let out = f(ui, first..last);
            let total = (count as f32 * stride - ui.spacing).max(0.0);
            ui.reserve(vec2(0.0, total));
            out
        })
    }

    /// The finger takes the content where it is.
    fn grab(&self, ui: &mut Ui, id: Id, s: &mut State) {
        ui.ctx.grab(id);
        let p = ui.ctx.input.pointer.unwrap_or_default();
        for (a, (p, size)) in [(p.x, s.view.x), (p.y, s.view.y)].into_iter().enumerate() {
            let ax = &mut s.axes[a];
            ax.low = if a == 1 && s.refreshing { -HOLD } else { 0.0 };
            let now = ax.offset.value;
            let end = now.max(ax.low).min((ax.content - size).max(ax.low));
            ax.grab = end + unband(now - end, size.max(1.0)) + p;
            ax.speed = 0.0;
            ax.motion = Motion::Finger;
        }
        ui.ctx.request_repaint();
    }

    /// The spinner above content that is pulled down. Its petals appear one
    /// after the other. Once the refresh runs it turns a little and goes on
    /// in steps.
    fn spinner(&self, ui: &mut Ui, s: &State, view: Rect, pull: f32) {
        let center = vec2(view.center().x, view.min.y + self.inset_top + SPINNER_Y);
        let time = ui.ctx.time;
        if s.refreshing {
            let t = (time - s.since) as f32;
            let calm = smoothstep(0.0, 1.4, t);
            let turn = std::f32::consts::FRAC_PI_2 * smoothstep(0.0, 0.6, t);
            let size = SPINNER * (1.0 + 0.2 * (1.0 - t / 0.06).max(0.0));
            petals(ui, center, size, turn, |i| 0.62 + (turning(time, i) - 0.62) * calm);
            ui.ctx.request_repaint();
        } else if s.axes[1].motion == Motion::Finger || s.axes[1].motion == Motion::Bounce {
            petals(ui, center, SPINNER, 0.0, |i| {
                0.62 * ((pull - APPEAR[i]) / (0.98 - APPEAR[i])).clamp(0.0, 1.0)
            });
        }
    }

    /// `f` gets the visible part of the content, relative to its top left.
    fn show_inner<R>(mut self, ui: &mut Ui, f: impl FnOnce(&mut Ui, Rect) -> R) -> R {
        let id = ui.make_id(self.id);
        let h = self.height.unwrap_or_else(|| ui.available_height());
        let w = self.width.unwrap_or_else(|| ui.available_width());
        let mut s: State = ui.ctx.get(id);
        // Along a scrolling axis the area needs room for a row; across it,
        // what its content needed in the frame before.
        let row = |size: f32| size.min(44.0);
        let least = vec2(
            if self.width.is_some() {
                w
            } else if self.x {
                row(w)
            } else {
                s.content_min.x
            },
            if self.height.is_some() {
                h
            } else if self.y {
                row(h)
            } else {
                s.content_min.y
            },
        );
        let view = ui.allocate_min(vec2(w, h), least);
        s.view = vec2(w, h);
        let dt = ui.ctx.dt;
        let on = [self.x, self.y];
        let size = [w, h];
        let max = [0, 1].map(|a| (s.axes[a].content - size[a]).max(0.0));
        let wheel = ui.ctx.scroll_area_axes(id, view.intersect(ui.clip), ui.layer, self.x, self.y);
        let wheel = [wheel.x, wheel.y];
        let limit = if ui.ctx.theme.reduce_motion { 0.5 } else { 46.0 };
        let (layer, area) = (ui.layer, view.intersect(ui.clip));
        // A press stops content that glides.
        let gliding = s.axes.iter().any(|a| !matches!(a.motion, Motion::Wheel | Motion::Finger));
        if gliding && ui.ctx.input.pressed && ui.ctx.may_take(area, layer) {
            self.grab(ui, id, &mut s);
        }
        let held = ui.ctx.is_active(id) && ui.ctx.input.down;
        let pointer = ui.ctx.input.pointer.unwrap_or_default();
        let pointer = [pointer.x, pointer.y];
        let trigger = TRIGGER.0.min(h * TRIGGER.1);
        let refreshing = self.refresh.as_ref().is_some_and(|r| **r);
        let (began, ended) = (refreshing && !s.refreshing, !refreshing && s.refreshing);
        s.refreshing = refreshing;
        if began {
            // Started by the app: the spinner turns at once.
            s.since = ui.ctx.time - 2.0;
        }
        let mut shown = [0.0; 2];
        for a in 0..2 {
            let ax = &mut s.axes[a];
            if !on[a] {
                *ax = Axis::default();
                continue;
            }
            let low = if a == 1 && refreshing { -HOLD } else { 0.0 };
            let now = ax.offset.value;
            if a == 1 && ax.motion != Motion::Finger {
                if began && now <= 0.5 {
                    ax.motion = Motion::Bounce;
                    ax.target = low;
                } else if ended && now < 0.0 {
                    ax.motion = Motion::Close(now, 0.0);
                }
            }
            if wheel[a] != 0.0 && ax.motion != Motion::Finger {
                if ax.motion != Motion::Wheel {
                    ax.motion = Motion::Wheel;
                    ax.target = now;
                }
                ax.target -= wheel[a];
                s.last_move = ui.ctx.time;
                ui.ctx.add_scroll_energy(wheel[a] * 0.004);
            }
            if ax.motion == Motion::Finger {
                let at = if held {
                    let raw = ax.grab - pointer[a];
                    let end = raw.max(ax.low).min(max[a].max(ax.low));
                    end + rubber_band(raw - end, size[a].max(1.0))
                } else {
                    now
                };
                if held {
                    ax.speed = finger_speed(ax.speed, at - now, dt);
                    ax.offset.set(at);
                } else {
                    let out = if now < low { -1.0 } else { (now > max[a].max(low)) as u32 as f32 };
                    // A flick back from beyond an end goes on.
                    ax.motion = if out == 0.0 || out * ax.speed < -300.0 {
                        Motion::Glide(ax.speed)
                    } else {
                        ax.offset.velocity = ax.speed;
                        ax.target = if out < 0.0 { low } else { max[a].max(low) };
                        Motion::Bounce
                    };
                }
            }
            if let Motion::Glide(v) = ax.motion {
                let decay = (-GLIDE * dt).exp();
                let at = ax.offset.value + v * (1.0 - decay) / GLIDE;
                let v = v * decay;
                ax.offset.set(at);
                ax.target = at;
                let end = at.max(low).min(max[a].max(low));
                ax.motion = Motion::Glide(v);
                if (at - end) * v > 0.0 || (at != end && v.abs() < 30.0) {
                    ax.offset.velocity = v;
                    ax.target = end;
                    ax.motion = Motion::Bounce;
                } else if v.abs() < 8.0 {
                    ax.motion = Motion::Wheel;
                }
            } else if ax.motion == Motion::Bounce {
                if !ax.offset.step_within(ax.target, ui.ctx.tuning(BOUNCE), dt, POINTS) {
                    ax.motion = Motion::Wheel;
                }
            } else if let Motion::Close(from, t) = ax.motion {
                let t = t + dt;
                let k = if ui.ctx.theme.reduce_motion { 1.0 } else { smoothstep(0.0, CLOSE, t) };
                ax.offset.set(from * (1.0 - k));
                ax.target = ax.offset.value;
                ax.motion = if k < 1.0 { Motion::Close(from, t) } else { Motion::Wheel };
            }
            if ax.motion != Motion::Wheel {
                if a == 1
                    && ax.motion == Motion::Finger
                    && !refreshing
                    && ax.offset.value <= -trigger
                    && let Some(refresh) = self.refresh.as_deref_mut()
                {
                    *refresh = true;
                    s.refreshing = true;
                    s.since = ui.ctx.time;
                }
                s.last_move = ui.ctx.time;
                ui.ctx.request_repaint();
                shown[a] = (ax.offset.value * ui.ctx.pixels_per_point).round() / ui.ctx.pixels_per_point;
                continue;
            }
            // Past the ends the target gives like rubber while the wheel
            // turns, and returns at the same speed at any frame rate.
            let end = ax.target.max(low).min(max[a].max(low));
            let over = ax.target - end;
            if over != 0.0 {
                let over =
                    if wheel[a] != 0.0 { rubber_band(over, limit) } else { over * (-dt * RETURN).exp() };
                ax.target = end + if over.abs() < 0.4 { 0.0 } else { over };
                ui.ctx.request_repaint();
            }
            if ax.offset.step_within(ax.target, Tuning::new(0.17, 1.0), dt, POINTS) {
                s.last_move = ui.ctx.time;
                ui.ctx.request_repaint();
            }
            shown[a] = (ax.offset.value * ui.ctx.pixels_per_point).round() / ui.ctx.pixels_per_point;
        }
        let off = [s.axes[0].offset.value, s.axes[1].offset.value];

        if self.refresh.is_some() && off[1] < -0.5 {
            self.spinner(ui, &s, view, -off[1] / trigger);
        }

        let (old_clip, old_mask) = (ui.clip, ui.mask);
        // Room for shadows and for glass that swells under a press, on the
        // sides that do not scroll.
        let room = vec2(if self.x { 0.0 } else { 30.0 }, if self.y { 0.0 } else { 30.0 });
        let sides = view.expand2(room);
        ui.clip = ui.clip.intersect(sides);
        let edge = |o: f32, m: f32| (o / 24.0).clamp(0.0, 1.0) * (m > 0.5) as u32 as f32;
        let feather = Feather {
            left: self.fade.left * edge(off[0], max[0]),
            right: self.fade.right * edge(max[0] - off[0], max[0]),
            top: self.fade.top * edge(off[1], max[1]),
            bottom: self.fade.bottom * edge(max[1] - off[1], max[1]),
        };
        if self.fade.left + self.fade.right + self.fade.top + self.fade.bottom > 0.0 {
            ui.mask = ui.painter().add_mask(sides, 0.0, false, feather);
        }
        // A vertical area centers a column narrower than itself.
        let column = match self.content_width {
            Some(cw) if !self.x => cw.min(view.width()),
            _ => view.width(),
        };
        let indent = ((view.width() - column) * 0.5).max(0.0);
        let min = vec2(view.min.x - shown[0] + indent, view.min.y - shown[1] + self.inset_top);
        let visible = Rect::from_min_size(vec2(off[0], off[1]), view.size());
        let revealing = ui.ctx.reveal.is_some() && ui.ctx.reveal_rect.is_none();
        let (out, used, content_min) = if self.x && !self.y {
            let body = Rect { min, max: vec2(min.x + 1.0e5, view.max.y - self.inset_bottom) };
            ui.row_measured(id, body, |ui| f(ui, visible))
        } else {
            let width = if self.x { self.content_width.unwrap_or(1.0e5) } else { column };
            let body = Rect { min, max: vec2(min.x + width, min.y + 1.0e5) };
            ui.in_rect_measured(id, body, |ui| f(ui, visible))
        };
        let content_min = content_min + vec2(0.0, self.inset_top + self.inset_bottom);
        ui.clip = old_clip;
        ui.mask = old_mask;
        // Areas inside this one had their chance to take the drag.
        if ui.ctx.by_touch() && (0..2).any(|a| on[a] && ui.ctx.take_drag(id, area, layer, a)) {
            self.grab(ui, id, &mut s);
        }
        // A widget inside got focus from the keyboard or a screen reader:
        // scroll just far enough to show it.
        if revealing && let Some(target) = ui.ctx.reveal_rect {
            const MARGIN: f32 = 12.0;
            let shown = [
                (view.min.x + MARGIN, view.max.x - MARGIN),
                (view.min.y + self.inset_top + MARGIN, view.max.y - self.inset_bottom - MARGIN),
            ];
            let wanted = [(target.min.x, target.max.x), (target.min.y, target.max.y)];
            for a in 0..2 {
                let ((start, end), (low, high)) = (shown[a], wanted[a]);
                let shift = if low < start {
                    low - start
                } else if high > end {
                    (high - end).min(low - start)
                } else {
                    0.0
                };
                if on[a] && shift != 0.0 {
                    s.axes[a].motion = Motion::Wheel;
                    s.axes[a].target = (s.axes[a].target + shift).clamp(0.0, max[a]);
                    s.last_move = ui.ctx.time;
                    ui.ctx.request_repaint();
                }
            }
        }
        let content = [used.x, used.y + self.inset_top + self.inset_bottom];
        if (content_min - s.content_min).length() > 0.5 {
            s.content_min = content_min;
            ui.ctx.request_repaint();
        }
        for a in 0..2 {
            if on[a] && (content[a] - s.axes[a].content).abs() > 0.5 {
                s.axes[a].content = content[a];
                ui.ctx.request_repaint();
            }
        }

        // Scroll bars.
        let recent = ui.ctx.time - s.last_move < 0.9;
        let mut engaged = false;
        let mut bars = [None; 2];
        for a in 0..2 {
            if !on[a] || max[a] <= 1.0 {
                continue;
            }
            let (t0, t1) = if a == 1 {
                (view.min.y + self.inset_top.max(6.0), view.max.y - self.inset_bottom.max(6.0))
            } else {
                (view.min.x + 6.0, view.max.x - if on[1] && max[1] > 1.0 { 14.0 } else { 6.0 })
            };
            let ax = &mut s.axes[a];
            let track = t1 - t0;
            // An area too short for a bar shows none.
            if track < 8.0 {
                continue;
            }
            let len = (size[a] / ax.content * track).clamp(28.0f32.min(track), track);
            let over = (off[a] - off[a].clamp(0.0, max[a])).abs();
            let len = (len - over * 0.6).max(12.0);
            let start = t0 + (track - len) * (off[a] / max[a]).clamp(0.0, 1.0);
            let reach = 10.0 + self.bar_inset;
            let hit = if a == 1 {
                Rect { min: vec2(view.max.x - reach, start), max: vec2(view.max.x, start + len) }
            } else {
                Rect { min: vec2(start, view.max.y - reach), max: vec2(start + len, view.max.y) }
            };
            let r = ui.interact(id.with(("bar", a)), hit, Sense::Drag);
            let p0 = if a == 1 { ui.ctx.input.press_origin.y } else { ui.ctx.input.press_origin.x };
            if r.pressed {
                ax.grab = p0 - start;
            }
            if r.held
                && let Some(p) = r.pointer
            {
                let p = if a == 1 { p.y } else { p.x };
                ax.motion = Motion::Wheel;
                ax.target = ((p - ax.grab - t0) / (track - len).max(1.0)).clamp(0.0, 1.0) * max[a];
                ax.offset.set(ax.target);
            }
            engaged |= r.hovered || r.held;
            bars[a] = Some((a, r.id, r.hovered || r.held, start, len));
        }
        if s.bar.step((recent || engaged) as u32 as f32, Tuning::new(0.3, 1.0), dt) {
            ui.ctx.request_repaint();
        } else if recent {
            // The bars rest until they start to fade.
            let left = 0.9 - (ui.ctx.time - s.last_move);
            ui.ctx.request_repaint_after(std::time::Duration::from_secs_f64(left.max(0.001)));
        }
        let c = Color::black(0.38).lerp(Color::white(0.45), ui.surface.darkness());
        let alpha = s.bar.value;
        for (a, bar_id, hot, start, len) in bars.into_iter().flatten() {
            let wide = ui.ctx.animate_bool(bar_id.with("wide"), hot, Tuning::SNAP);
            let bw = 4.0 + 3.0 * wide;
            let i = self.bar_inset;
            let r = if a == 1 {
                Rect { min: vec2(view.max.x - i - bw, start), max: vec2(view.max.x - i, start + len) }
            } else {
                Rect { min: vec2(start, view.max.y - i - bw), max: vec2(start + len, view.max.y - i) }
            };
            ui.painter().fill(r, Corner::Capsule, c.fade(alpha));
        }
        ui.ctx.set(id, s);
        out
    }
}

/// Scroll position of the area `id` inside `ui`, for saving and restoring.
pub fn scroll_offset(ui: &mut Ui, id: &'static str) -> Vec2 {
    let id: Id = ui.make_id(id);
    let s: State = ui.ctx.get(id);
    vec2(s.axes[0].target, s.axes[1].target)
}

/// Jump the area `id` inside `ui` to `offset`. Call before the area is shown.
pub fn set_scroll_offset(ui: &mut Ui, id: &'static str, offset: Vec2) {
    let id: Id = ui.make_id(id);
    let mut s: State = ui.ctx.get(id);
    for (a, v) in [offset.x, offset.y].into_iter().enumerate() {
        s.axes[a].motion = Motion::Wheel;
        s.axes[a].target = v.max(0.0);
        s.axes[a].offset.set(v.max(0.0));
    }
    ui.ctx.set(id, s);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::Context;
    use crate::geometry::rect;
    use crate::widgets::panel::region;

    #[test]
    fn an_area_shorter_than_its_bar_does_not_panic() {
        let mut ctx = Context::new();
        for t in 0..3 {
            ctx.begin_frame(vec2(400.0, 300.0), 1.0, t as f64 / 60.0, &[]);
            region(&mut ctx, "page", rect(0.0, 0.0, 400.0, 300.0), |ui| {
                ScrollArea::new().height(20.0).show(ui, |ui| {
                    for _ in 0..20 {
                        ui.label("Row");
                    }
                });
            });
            ctx.end_frame();
        }
    }

    #[test]
    fn a_narrow_column_is_centered_with_the_bar_at_the_edge() {
        let mut ctx = Context::new();
        let mut at = Rect::default();
        for t in 0..3 {
            ctx.begin_frame(vec2(1000.0, 300.0), 1.0, t as f64 / 60.0, &[]);
            region(&mut ctx, "page", rect(0.0, 0.0, 1000.0, 300.0), |ui| {
                ScrollArea::new().content_width(400.0).show(ui, |ui| {
                    at = ui.label("Row").rect;
                });
            });
            ctx.end_frame();
        }
        assert_eq!(at.min.x, 300.0);
    }

    #[test]
    fn masks_inside_a_fading_area_keep_its_fade() {
        let mut ctx = Context::new();
        let mut selected = 0;
        ctx.begin_frame(vec2(400.0, 300.0), 1.0, 0.0, &[]);
        region(&mut ctx, "page", rect(0.0, 0.0, 400.0, 300.0), |ui| {
            ScrollArea::new().fade(20.0, 20.0).height(100.0).show(ui, |ui| {
                for _ in 0..10 {
                    ui.segmented(&mut selected, &["One", "Two"]);
                }
            });
        });
        ctx.end_frame();
        let masks = &ctx.paint.data.masks;
        // The first mask is the fade of the area, the rest belong to the
        // segmented controls and must be combined with it.
        assert!(masks.len() > 1);
        assert_eq!(masks[0].parent, 0);
        assert!(masks[1..].iter().all(|m| m.parent == 1));
    }
}
