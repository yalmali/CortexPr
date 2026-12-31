//! Actions behind a row, shown by swiping it sideways.
//!
//! Sizes and springs are measured on iOS 27 Mail at 60 fps.

use std::hash::Hash;
use std::rc::Rc;

use crate::accessibility::Role;
use crate::animation::{Spring, Tuning};
use crate::color::Color;
use crate::context::{Id, Sense};
use crate::geometry::{Rect, Vec2, lerp, vec2};
use crate::icon::Icon;
use crate::material::Corner;
use crate::paint::Painter;
use crate::text::{TextLayout, TextStyle, Weight};
use crate::ui::Ui;
use crate::widgets::press::{finger_speed, rubber_band};

/// Most actions on one side of a row. More are left out.
pub const SWIPE_ACTIONS: usize = 4;

/// Height of a button, and the least width of one, in points.
const BUTTON: f32 = 50.0;
/// Room around the buttons.
const GAP: f32 = 10.0;
/// From the center of a button to that of its caption.
const CAPTION: f32 = 36.0;
/// Corner radius of a row that is swiped.
const CARD: f32 = 28.0;
/// How far past the open position the first action takes over. One that
/// deletes needs a longer pull.
const COMMIT: f32 = 44.0;
const COMMIT_DELETE: f32 = 150.0;
/// A button grows over the last points in which the row uncovers its place.
const UNCOVER: f32 = 40.0;
/// From the inner end of a stretched button to its icon.
const ICON_END: f32 = 27.0;
/// How much is left of the other buttons while the first one stretches.
const ASIDE: f32 = 0.42;

/// The row on its way to rest, fitted to the footage within half a percent.
const ROW: Tuning = Tuning::new(0.50, 1.0);
const SIZE: Tuning = Tuning::new(0.44, 0.9);
const SHADE: Tuning = Tuning::new(0.53, 1.0);
/// Rows below a deleted one move up.
const CLOSE: Tuning = Tuning::new(0.30, 1.0);
/// The first button takes the place of the deleted row before that.
const FILL: Tuning = Tuning::new(0.20, 1.0);

/// One action behind a row, for [`SwipeActions`].
#[derive(Clone, Copy, Debug)]
pub struct SwipeAction<'a> {
    icon: Icon,
    label: &'a str,
    color: Option<Color>,
    destructive: bool,
}

impl<'a> SwipeAction<'a> {
    /// Creates a gray action with a caption below its button.
    pub fn new(icon: Icon, label: &'a str) -> Self {
        Self { icon, label, color: None, destructive: false }
    }
    /// Sets the color of the button.
    pub fn tint(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }
    /// Makes the action delete the row: it is red, a full swipe takes a longer
    /// pull, and the rows below move up once the app leaves the row out.
    pub fn destructive(mut self) -> Self {
        self.destructive = true;
        self
    }
}

/// The action picked on a [`SwipeActions`] row in this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SwipeResponse {
    /// Index of the leading action that was picked.
    pub leading: Option<usize>,
    /// Index of the trailing action that was picked.
    pub trailing: Option<usize>,
}

/// A row with actions behind it, as in Mail. Dragging the row sideways, or
/// scrolling sideways on a touchpad, uncovers them. A long drag picks the
/// first action, the one at the edge.
///
/// ```
/// use rust_glass::prelude::*;
///
/// fn messages(ui: &mut Ui, messages: &mut Vec<String>) {
///     let trailing = [SwipeAction::new(Icon::Trash, "Trash").destructive()];
///     let mut deleted = None;
///     for (i, message) in messages.iter().enumerate() {
///         let row = SwipeActions::new(message).trailing(&trailing);
///         let picked = row.show(ui, |ui, _| {
///             ui.label(message);
///         });
///         if picked.trailing == Some(0) {
///             deleted = Some(i);
///         }
///     }
///     if let Some(i) = deleted {
///         messages.remove(i);
///     }
/// }
/// ```
pub struct SwipeActions<'a, K> {
    key: K,
    leading: &'a [SwipeAction<'a>],
    trailing: &'a [SwipeAction<'a>],
    full_swipe: bool,
}

#[derive(Clone, Copy, Default)]
struct State {
    offset: Spring,
    /// The gray card behind the content.
    lift: Spring,
    /// How far the first action has taken over.
    commit: Spring,
    buttons: [Button; SWIPE_ACTIONS],
    /// 1 while the leading actions show, -1 for the trailing ones.
    side: f32,
    /// Offset of the row minus that of the pointer, while it is dragged.
    grab: Option<f32>,
    speed: f32,
    /// When a touchpad moved the row last.
    wheel: Option<f64>,
    open: bool,
    committed: bool,
}

#[derive(Clone, Copy, Default)]
struct Button {
    size: Spring,
    ink: Spring,
}

/// A button as it is drawn.
#[derive(Clone, Copy)]
struct Shown {
    rect: Rect,
    icon: Icon,
    icon_at: Vec2,
    color: Color,
    scale: f32,
    ink: f32,
}

impl Shown {
    fn paint(&self, p: &mut Painter) {
        let ink = self.ink.clamp(0.0, 1.0);
        p.fill(self.rect, Corner::Capsule, self.color.fade(ink));
        p.icon(self.icon_at, 24.0 * self.scale, self.icon, Color::white(0.96).fade(ink));
    }
    fn moved(mut self, by: Vec2) -> Self {
        self.rect = self.rect.translate(by);
        self.icon_at += by;
        self
    }
}

/// How far the row below this one is lifted.
#[derive(Clone, Copy, Default)]
struct Below(f32);

/// The place of a deleted row, which closes above the row that follows it.
#[derive(Clone, Copy)]
struct Closing {
    row: Id,
    /// Its top, from the top of the list.
    top: f32,
    height: Spring,
    frame: u64,
    side: f32,
    /// How far the first button still has to stretch, and its full way.
    fill: Spring,
    way: f32,
    /// The buttons as they were, from the top left of the row.
    left: [Option<Shown>; SWIPE_ACTIONS],
}

impl<'a, K: Hash> SwipeActions<'a, K> {
    /// Creates a row. `key` tells it from the other rows and has to stay with
    /// the item when others are added or removed.
    pub fn new(key: K) -> Self {
        Self { key, leading: &[], trailing: &[], full_swipe: true }
    }
    /// Sets the actions at the start of the row, the first one at the edge.
    pub fn leading(mut self, actions: &'a [SwipeAction<'a>]) -> Self {
        self.leading = actions;
        self
    }
    /// Sets the actions at the end of the row, the first one at the edge.
    pub fn trailing(mut self, actions: &'a [SwipeAction<'a>]) -> Self {
        self.trailing = actions;
        self
    }
    /// Sets whether a long drag picks the first action. On by default.
    pub fn full_swipe(mut self, on: bool) -> Self {
        self.full_swipe = on;
        self
    }

    /// Shows the row with the content drawn by `f`, and returns the action
    /// picked in this frame. `f` also gets how far this row or the one below
    /// is lifted, from 0 to 1, to fade the separator between them.
    pub fn show(self, ui: &mut Ui, f: impl FnOnce(&mut Ui, f32)) -> SwipeResponse {
        let id = ui.make_id(("swipe", &self.key));
        close_gap(ui, id);
        // The row above hides its separator too.
        let last = ui.id.with("last swipe row");
        let above = ui.ctx.take::<Option<(Id, f32)>>(last).filter(|a| a.1 < ui.cursor.y).map(|a| a.0);
        ui.ctx.set(last, Some((id, ui.cursor.y)));
        let below = ui.ctx.take::<Below>(id).0;
        let mut out = SwipeResponse::default();
        let width = ui.available_width();
        let origin = ui.next_pos();
        let height: f32 = ui.ctx.get(id);
        let rect = Rect::from_min_size(origin, vec2(width, height));
        let key = id.with("state");
        let state = ui.ctx.try_get::<State>(key);
        let mut s = state.unwrap_or_default();
        let layer = ui.layer;
        let enabled = ui.live() && !(self.leading.is_empty() && self.trailing.is_empty());
        let started = enabled && s.grab.is_none() && ui.ctx.take_drag(id, rect, layer, 0);
        let r = ui.interact(id, rect, Sense::Click);
        let wheel = if enabled { self.wheel(ui, id, rect) } else { 0.0 };
        if state.is_none() && !started && wheel == 0.0 {
            let size = content(ui, id, origin, width, |ui| f(ui, below));
            if (size.y - height).abs() > 0.1 {
                ui.ctx.set(id, size.y);
            }
            return out;
        }
        if state.is_none() {
            (s.offset, s.lift, s.commit) = (Spring::new(0.0), Spring::new(0.0), Spring::new(0.0));
        }

        // ----- where the row is -----
        let shared = Id::new("open swipe row");
        let (time, dt) = (ui.ctx.time, ui.ctx.dt);
        let pointer = ui.ctx.input.pointer.map_or(0.0, |p| p.x);
        if started {
            s.grab = Some(s.offset.value - pointer);
            s.speed = 0.0;
        }
        if started || wheel != 0.0 {
            ui.ctx.set(shared, Some(id));
        }
        let before = s.offset.value;
        let mut raw = before;
        if let Some(grab) = s.grab {
            raw = grab + pointer;
        } else if wheel != 0.0 {
            raw += wheel;
            s.wheel = Some(time);
        }
        let side = if raw == 0.0 { s.side } else { raw.signum() };
        if side != s.side {
            s.side = side;
            s.buttons = [Button { size: Spring::new(0.0), ink: Spring::new(0.0) }; SWIPE_ACTIONS];
        }
        let actions = if side > 0.0 { self.leading } else { self.trailing };
        let actions = &actions[..actions.len().min(SWIPE_ACTIONS)];
        let style = TextStyle::new(13.0).weight(Weight::Medium);
        let labels: Vec<Rc<TextLayout>> = actions.iter().map(|a| ui.layout_text(a.label, &style)).collect();
        // All buttons of a side are as wide as the longest caption.
        let cell = labels.iter().fold(BUTTON, |w, l| w.max(l.size.x.ceil()));
        let open_at = GAP + actions.len() as f32 * (cell + GAP);
        let deletes = actions.first().is_some_and(|a| a.destructive);
        let commit_at =
            (open_at + if deletes { COMMIT_DELETE } else { COMMIT }).min(width - BUTTON).max(open_at);
        let can_commit = self.full_swipe && !actions.is_empty();

        let mut dragging = s.grab.is_some();
        if dragging || wheel != 0.0 {
            let limit = match (actions.is_empty(), dragging && can_commit) {
                (true, _) => 0.0,
                (false, true) => width,
                (false, false) => open_at,
            };
            let past = (raw.abs() - limit).max(0.0);
            let give = if dragging { rubber_band(past, 60.0) } else { 0.0 };
            let at = side * (raw.abs().min(limit) + give);
            s.speed = finger_speed(s.speed, at - before, dt);
            s.offset.set(at);
        }
        let pulled = s.offset.value.abs();
        if dragging {
            // A little way back is needed to undo it.
            let at = if s.committed { commit_at - 6.0 } else { commit_at };
            s.committed = can_commit && pulled >= at;
        }
        let mut picked = None;
        let scrolled = s.wheel.is_some_and(|t| time - t > 0.12);
        if (dragging && !r.held) || (scrolled && !dragging) {
            dragging = false;
            let ahead = s.offset.value + s.speed * 0.12;
            s.open = !actions.is_empty() && ahead * side > open_at * 0.5;
            if s.committed {
                s.open = false;
                // A press the system took away picks nothing.
                picked = r.released.then_some(0);
                s.committed = r.released;
            }
            // The speed of the finger goes on in the spring.
            s.offset.velocity = s.speed;
            (s.grab, s.wheel) = (None, None);
        }
        if s.open && !dragging && s.wheel.is_none() {
            let other = ui.ctx.get::<Option<Id>>(shared) != Some(id);
            let turned = ui.ctx.input.scroll.y.abs() > 1.0;
            s.open &= enabled && !other && !turned && !ui.ctx.pressed_outside(rect);
        }
        let goal = if s.open { side * open_at } else { 0.0 };
        let mut moving = dragging || s.wheel.is_some();
        if !moving {
            moving = s.offset.step(goal, ui.ctx.tuning(ROW), dt);
        }
        let up = dragging || s.open || s.wheel.is_some();
        moving |= s.lift.step(up as u32 as f32, ui.ctx.tuning(SHADE), dt);
        moving |= s.commit.step(s.committed as u32 as f32, ui.ctx.tuning(SIZE), dt);

        // ----- the buttons -----
        let x = s.offset.value;
        let pulled = (x * side).max(0.0);
        let stretch = (pulled - open_at).max(0.0);
        let commit = s.commit.value.clamp(0.0, 1.0);
        let has_captions = height >= 72.0;
        let cy = rect.center().y - if has_captions { 9.3 } else { 0.0 };
        let tall = BUTTON.min((height - 8.0).max(0.0));
        let lift = s.lift.value.clamp(0.0, 1.0);
        let card = rect.translate(vec2(x, 0.0));
        let radius = (CARD * lift).min(height * 0.5);
        let mut shown = [None; SWIPE_ACTIONS];
        let clip = ui.clip;
        for (i, a) in actions.iter().enumerate() {
            let end = GAP + (cell + GAP) * (i + 1) as f32;
            let gone = s.committed && !deletes && i > 0;
            let size = if gone || !up {
                0.0
            } else if dragging || s.wheel.is_some() {
                ((pulled - end + UNCOVER) / UNCOVER).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let aside = if i > 0 && stretch > 3.0 { ASIDE } else { 1.0 };
            let b = &mut s.buttons[i];
            moving |= b.size.step(size, ui.ctx.tuning(SIZE), dt);
            moving |= b.ink.step((size > 0.0) as u32 as f32 * aside, ui.ctx.tuning(ROW), dt);
            let scale = b.size.value.max(0.0);
            if scale < 0.01 || pulled < 0.5 {
                continue;
            }
            // The first one takes the room the others leave. One that deletes
            // pushes them on instead.
            let (from, to) = match i {
                0 if deletes => (GAP, GAP + cell + stretch),
                0 => (GAP, GAP + lerp(cell + stretch, (pulled - GAP * 2.0).max(cell), commit)),
                _ => (end - cell - GAP + stretch, end - GAP + stretch),
            };
            let edge = if side > 0.0 { rect.min.x } else { rect.max.x };
            let center = vec2(edge + side * (from + to) * 0.5, cy);
            let place = Rect::from_center_size(center, vec2(to - from, tall) * scale);
            let slide = if i == 0 && deletes { commit } else { 0.0 };
            let inner = edge + side * (to - ICON_END);
            let id = id.with(("action", side > 0.0, i));
            let press = ui.interact(id, place, Sense::Click);
            if up && let Some(n) = ui.access(id, Role::Button, place) {
                n.label(a.label);
            }
            if press.clicked && up && !dragging {
                picked = Some(i);
            }
            let fallback = if a.destructive { Color::RED } else { gray(ui) };
            let held = if press.held && !dragging { 0.7 } else { 1.0 };
            let one = Shown {
                rect: place,
                icon: a.icon,
                icon_at: vec2(lerp(center.x, inner, slide), cy),
                color: a.color.unwrap_or(fallback).fade(held),
                scale,
                ink: b.ink.value,
            };
            shown[i] = Some(one);
            let ink = ui.surface.secondary_color().fade((one.ink * (1.0 - slide)).clamp(0.0, 1.0));
            let mut p = ui.painter();
            // The card covers what it has not uncovered.
            p.clip = if side > 0.0 {
                clip.intersect(Rect { max: vec2(card.min.x + radius, rect.max.y), ..rect })
            } else {
                clip.intersect(Rect { min: vec2(card.max.x - radius, rect.min.y), ..rect })
            };
            one.paint(&mut p);
            if has_captions {
                let l = &labels[i];
                let at = Rect::from_center_size(center + vec2(0.0, CAPTION * scale), l.size);
                p.text_centered(at, l, ink, scale);
            }
        }

        // ----- the row -----
        if lift > 0.002 {
            if let Some(above) = above {
                ui.ctx.set(above, Below(lift));
            }
            let color = if ui.ctx.theme.dark { Color::hex(0x272729) } else { Color::hex(0xE1E0E6) };
            ui.painter().fill(card, radius, color.fade(lift));
        }
        let size = content(ui, id, origin + vec2(x, 0.0), width, |ui| f(ui, lift.max(below)));
        if (size.y - height).abs() > 0.1 {
            ui.ctx.set(id, size.y);
        }
        if up || pulled > 0.5 {
            // A click on the row only closes it.
            let cover = ui.interact(id.with("cover"), card.intersect(rect), Sense::Click);
            if cover.clicked && !dragging {
                s.open = false;
                moving = true;
            }
        }

        if let Some(i) = picked {
            s.open = false;
            moving = true;
            if side > 0.0 {
                out.leading = Some(i);
            } else {
                out.trailing = Some(i);
            }
            if actions[i].destructive {
                let left = shown.map(|b| b.map(|b| b.moved(rect.min * -1.0)));
                let top = rect.min.y - ui.max_rect.min.y;
                let gap = Closing {
                    row: id,
                    top,
                    height: Spring::new(height + ui.spacing),
                    frame: ui.ctx.frame,
                    side,
                    fill: Spring::new((width - pulled).max(0.0)),
                    way: (width - pulled).max(0.0),
                    left,
                };
                ui.ctx.set(ui.id.with("closing row"), Some(gap));
            }
        }
        if moving {
            ui.ctx.request_repaint();
            ui.ctx.set(key, s);
        } else if up {
            ui.ctx.set(key, s);
        } else {
            ui.ctx.forget::<State>(key);
        }
        out
    }

    /// Sideways movement of a touchpad over the row, on the sides with
    /// actions. Mostly vertical movement scrolls the list.
    fn wheel(&self, ui: &mut Ui, id: Id, rect: Rect) -> f32 {
        let by = ui.scroll_wheel(id.with("wheel"), rect, true, false).x;
        let steady = by.abs() > 2.0 * ui.ctx.input.scroll.y.abs();
        if steady { by } else { 0.0 }
    }
}

fn gray(ui: &Ui) -> Color {
    if ui.ctx.theme.dark { Color::hex(0x7E7E82) } else { Color::hex(0xBEBDC5) }
}

/// Lays out the content of a row at `at` while the row keeps its place.
fn content(ui: &mut Ui, id: Id, at: Vec2, width: f32, f: impl FnOnce(&mut Ui)) -> Vec2 {
    let room = Rect { min: at, max: vec2(at.x + width, at.y + 1.0e5) };
    let ((), size, least) = ui.in_rect_measured(id, room, f);
    ui.allocate_min(vec2(width, size.y), vec2(least.x, size.y));
    size
}

/// Makes room above this row for a row before it that was deleted, less in
/// each frame, so the rows move up.
fn close_gap(ui: &mut Ui, id: Id) {
    let key = ui.id.with("closing row");
    let Some(Some(mut gap)) = ui.ctx.try_get::<Option<Closing>>(key) else { return };
    let frame = ui.ctx.frame;
    let top = ui.cursor.y - ui.max_rect.min.y;
    // The app kept the row, or no row follows it.
    if gap.row == id || gap.frame + 1 < frame {
        if gap.frame < frame {
            ui.ctx.set(key, None::<Closing>);
        }
        return;
    }
    if gap.frame == frame || top < gap.top - 0.5 {
        return;
    }
    gap.frame = frame;
    let (tuning, dt) = (ui.ctx.tuning(CLOSE), ui.ctx.dt);
    let moving = gap.height.step(0.0, tuning, dt);
    gap.fill.step(0.0, ui.ctx.tuning(FILL), dt);
    let height = gap.height.value.max(0.0);
    let place = Rect::from_min_size(ui.next_pos(), vec2(ui.available_width(), height));
    let clip = ui.clip.intersect(place);
    let mut p = ui.painter();
    p.clip = clip;
    let by = gap.side * (gap.way - gap.fill.value).max(0.0);
    let done = if gap.way > 1.0 { by.abs() / gap.way } else { 1.0 };
    for (i, b) in gap.left.into_iter().enumerate() {
        let Some(mut b) = b.map(|b| b.moved(place.min)) else { continue };
        if i == 0 {
            // It grows inwards and its icon goes along to that end.
            if by > 0.0 {
                b.rect.max.x += by;
            } else {
                b.rect.min.x += by;
            }
            let end = if gap.side > 0.0 { b.rect.max.x } else { b.rect.min.x };
            b.icon_at.x = lerp(b.icon_at.x, end - gap.side * ICON_END, done);
        } else {
            b = b.moved(vec2(by, 0.0));
            b.ink = b.ink.min(lerp(1.0, ASIDE, done));
        }
        b.paint(&mut p);
    }
    ui.space(height);
    ui.ctx.request_repaint();
    ui.ctx.set(key, moving.then_some(gap));
}
