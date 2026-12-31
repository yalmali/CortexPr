//! Floating tab bar.

use crate::accessibility::{Action, Role};
use crate::animation::{Spring, Tuning};
use crate::color::Color;
use crate::context::{Context, Cursor, Id, Order, Sense};
use crate::geometry::{Rect, Vec2, lerp, smoothstep, vec2, within};
use crate::icon::Icon;
use crate::input::Key;
use crate::material::{Corner, Glass, GlassPart, GlassShape, GlassShapes, Material};
use crate::paint::Feather;
use crate::text::{TextStyle, Weight};
use crate::theme::Surface;
use crate::widgets::bars::{glyph, lerp_rect, search_edit};
use crate::widgets::merge::Merge;
use crate::widgets::press::{PressEffect, glow_tuning};
use crate::widgets::thumb::{ThumbFlex, drag_target, load_thumb, store_thumb, thumb_rect};

/// A floating glass tab bar. While the selection is dragged it lifts into a
/// clear blob that stands out from the bar.
///
/// As on iOS 27 it can keep an accessory above it, such as a mini player,
/// and minimize while content scrolls down: the bar shrinks into a round
/// button with the icon of the current tab, a search tab splits off into a
/// round button at the other end, and the accessory drops into the row
/// between them.
pub struct TabBar<'a> {
    selected: &'a mut usize,
    tabs: &'a [(Icon, &'a str)],
    max_width: f32,
    search: bool,
    minimized: bool,
    scroll: Option<f32>,
    accessory: Option<f32>,
    query: Option<(&'a mut String, &'a str)>,
}

/// What a [`TabBar`] did this frame.
#[derive(Clone, Copy, Debug)]
pub struct TabBarResponse {
    /// The selection changed.
    pub changed: bool,
    /// Where to draw the accessory this frame, with [`TabBar::accessory`].
    pub accessory: Option<Rect>,
    /// How far the bar is minimized, from 0 to 1. Draw a compact form of the
    /// accessory once it is past one half.
    pub minimized: f32,
    /// The search of [`TabBar::search`] is open: show results in place of the
    /// content.
    pub searching: bool,
}

/// The search circle beside a bar, the least room between them, and how wide
/// the two are together. Its open field and close button are lower.
/// Measured on iOS 27 Photos at 60 fps, the least room on Phone.
const CIRCLE: f32 = 62.0;
const CIRCLE_GAP: f32 = 7.5;
const ROW: f32 = 352.0;
const FIELD: f32 = 48.0;
const FIELD_GAP: f32 = 8.0;
/// The two round buttons swell more than others when held, by this part of
/// their size on each side.
const SWELL: f32 = 0.09;
/// The near end of the field runs out over the tabs, and the far end lets
/// the close button go more slowly.
const OPEN: Tuning = Tuning::new(0.22, 0.8);
const PART: Tuning = Tuning::new(0.5, 1.0);
const CLOSE: Tuning = Tuning::new(0.22, 0.9);

/// The search circle of a tab bar, kept from frame to frame.
#[derive(Clone, Copy)]
struct SearchState {
    open: bool,
    /// The field takes the keyboard in the next frame.
    focus: bool,
    near: Spring,
    far: Spring,
    /// Between the field and its close button.
    merge: Merge,
    /// Between the bar and the circle.
    beside: Merge,
}

/// The search circle while it is drawn as one surface with the bar beside it.
struct Mate {
    rect: Rect,
    glow: Option<(Vec2, f32)>,
    merge: Merge,
    /// Set once the bar has drawn it.
    surface: Option<Surface>,
}

/// A held bar swells towards the search circle. Closer than this they flow
/// together, over a blend this wide. On iOS 27 Phone the two are one drop with
/// a thin neck while the bar is held, and part when it is let go.
const MATE_REACH: f32 = 4.0;
const MATE_FUSE: f32 = 8.0;

/// Width of the blend between glass that parts from a bar, in points. The
/// close button of iOS 27 Photos leaves its field with a tight crease and
/// lets go as soon as there is a gap.
const CREASE: f32 = 3.0;

/// Size of the icons, and in the button of a minimized bar. The symbols of
/// iOS 27 Phone and App Store are 24 to 26 points wide, about four fifths of
/// this. Their lines are 2.1 points wide.
const ICON: f32 = 31.0;
const ICON_MINIMIZED: f32 = 23.0;
/// Shade of the resting selection on light and on dark glass.
const PILL: (f32, f32) = (0.083, 0.50);

/// Where a bar and its tabs are.
struct Place {
    pitch: f32,
    pill: Vec2,
    bar: Rect,
    /// The bar with the search circle beside it.
    row: Rect,
}

/// Measured on iOS 27 Music at 240 fps. Expanded, the bar is 60 points tall
/// and its accessory sits 9 points above it. Minimized, the bar and the
/// search tab are 48 point circles 6 points in from the ends of the bar, and
/// the accessory sits between them with 14 points on each side, centered on
/// the bar.
const ACCESSORY_GAP: f32 = 9.0;
const MINIMIZED: f32 = 48.0;
const MINIMIZED_INSET: f32 = 6.0;
const MINIMIZED_GAP: f32 = 14.0;
/// The bar shrinks into its button on 0.20 seconds without overshoot, the
/// accessory narrows on 0.30 and drops into the row on 0.38.
const SHRINK: Tuning = Tuning::new(0.20, 1.0);
const NARROW: Tuning = Tuning::new(0.30, 1.0);
const DROP: Tuning = Tuning::new(0.38, 1.0);
/// Expanding runs the other way round: the accessory rises and widens first,
/// in about 5 frames, and the bar grows back once it is half way up, in
/// about 2 frames, with its labels coming in last.
const RISE: Tuning = Tuning::new(0.14, 1.0);
const GROW: Tuning = Tuning::new(0.12, 1.0);
/// How far content scrolls in one direction before the bar minimizes or
/// expands. In the recording the bar starts to minimize after 79 points of
/// scrolling down; one sample.
const SCROLL_TO_MINIMIZE: f32 = 75.0;

/// The minimizing of a tab bar, kept from frame to frame.
#[derive(Clone, Copy, Default)]
struct Minimize {
    bar: Spring,
    width: Spring,
    drop: Spring,
    /// The tab shown on the minimized button: the selected one, or the last
    /// one selected before the search tab.
    shown: usize,
    /// Scrolling: the offset in the last frame, where the current direction
    /// began, the direction, and whether scrolling minimized the bar.
    last: f32,
    anchor: f32,
    down: bool,
    by_scroll: bool,
    seen: bool,
    /// A press expanded the minimized bar; it stays open until it is
    /// minimized again.
    held_open: bool,
    /// Between the button and the search button, which part as one drop.
    merge: Merge,
}

impl<'a> TabBar<'a> {
    /// Creates a tab bar with an icon and a label per tab.
    pub fn new(selected: &'a mut usize, tabs: &'a [(Icon, &'a str)]) -> Self {
        Self {
            selected,
            tabs,
            max_width: f32::INFINITY,
            search: false,
            minimized: false,
            scroll: None,
            accessory: None,
            query: None,
        }
    }

    /// Makes the last tab a search tab: when the bar minimizes it splits off
    /// into a round button at the end.
    pub fn search_tab(mut self) -> Self {
        self.search = true;
        self
    }

    /// Puts a round search button beside the bar, as in iOS 27 Photos. A click
    /// stretches it into a field over the tabs that edits `query`, and a
    /// close button parts from its end like a drop. The close button or
    /// Escape closes the search and clears `query`.
    /// [`TabBarResponse::searching`] tells you to show results.
    pub fn search(mut self, query: &'a mut String, hint: &'a str) -> Self {
        self.query = Some((query, hint));
        self
    }

    /// Minimizes the bar while `on`. A press on the minimized bar expands it
    /// until it is minimized again.
    pub fn minimized(mut self, on: bool) -> Self {
        self.minimized = on;
        self
    }

    /// Minimizes the bar while content scrolls down and expands it when it
    /// scrolls back up or reaches the top, as with the scroll down behavior
    /// of iOS 27. `offset` is the scroll offset of the content in points,
    /// such as the `y` of [`scroll_offset`](crate::widgets::scroll::scroll_offset).
    pub fn minimize_on_scroll(mut self, offset: f32) -> Self {
        self.scroll = Some(offset);
        self
    }

    /// Keeps room for an accessory `height` points tall, such as a mini
    /// player: above the bar, and between its round buttons when minimized.
    /// [`TabBarResponse::accessory`] says where to draw it.
    pub fn accessory(mut self, height: f32) -> Self {
        self.accessory = Some(height);
        self
    }

    /// Keeps the bar at most `width` points wide: the tabs move closer
    /// together when there is less room than the bar takes on a phone.
    pub fn max_width(mut self, width: f32) -> Self {
        self.max_width = width;
        self
    }

    /// Shows the bar centered on `center`, above the content. Returns `true`
    /// when the selection changed.
    pub fn show_at(self, ctx: &mut Context, id: Id, center: Vec2) -> bool {
        self.show(ctx, id, center).changed
    }

    /// Shows the bar centered on `center`, above the content, and says where
    /// its accessory goes.
    pub fn show(mut self, ctx: &mut Context, id: Id, center: Vec2) -> TabBarResponse {
        if self.tabs.is_empty() {
            return TabBarResponse { changed: false, accessory: None, minimized: 0.0, searching: false };
        }
        let Some((query, hint)) = self.query.take() else {
            let place = self.place(ctx, center, 0.0);
            return self.show_bar(ctx, id, place, false, 0.0, &mut None);
        };
        let place = self.place(ctx, center, CIRCLE + CIRCLE_GAP);
        let row = place.row;
        let key = id.with("search field");
        let mut s: SearchState = ctx.try_get(key).unwrap_or(SearchState {
            open: false,
            focus: false,
            near: Spring::new(0.0),
            far: Spring::new(0.0),
            merge: Merge::new(0.0),
            beside: Merge::new(MATE_FUSE),
        });
        let was = s.open;
        if s.open && ctx.input.take_key(Key::Escape) {
            s.open = false;
        }
        let near = s.near.value;
        self.minimized |= s.open;
        // The tabs shrink towards their button and are gone once the field
        // is over them.
        let layer = ctx.layer(id, Order::Bar);
        let cy = row.center().y;
        let from_right = |inset: f32, size: f32| {
            Rect::from_center_size(vec2(row.max.x - inset - size * 0.5, cy), Vec2::splat(size))
        };
        let (button, end) = (id.with("search button"), id.with("search close"));
        let motion = if ctx.theme.reduce_motion { 0.0 } else { SWELL };
        let swollen = |press: &PressEffect| press.rect.expand(CIRCLE * motion * press.amount.max(0.0));
        // With the bar in reach the closed circle is part of its glass.
        let rest = from_right(0.0, CIRCLE);
        let gap = rest.min.x - place.bar.max.x;
        let early = (!s.open && !self.minimized && near.abs() < 0.002 && gap < 2.0 * MATE_FUSE).then(|| {
            let r = ctx.interact(button, rest, Rect::EVERYTHING, layer, Sense::Click);
            (r, PressEffect::update(ctx, &r, 1.0))
        });
        let mut mate = early.as_ref().filter(|(r, _)| !r.clicked).map(|(_, press)| Mate {
            rect: swollen(press),
            glow: press.glow,
            merge: s.beside,
            surface: None,
        });
        let mut out = self.show_bar(ctx, id, place, true, smoothstep(0.1, 0.5, near), &mut mate);
        let shown = mate.and_then(|m| {
            s.beside = m.merge;
            m.surface
        });
        if shown.is_none() {
            s.beside = Merge::new(gap);
        }

        let small = from_right(MINIMIZED_INSET, MINIMIZED);
        let circle = lerp_rect(from_right(0.0, CIRCLE), small, out.minimized * (1.0 - near.clamp(0.0, 1.0)));
        let close = from_right(0.0, FIELD);
        let field = Rect {
            min: vec2(row.min.x, cy - FIELD * 0.5),
            max: vec2(close.min.x - FIELD_GAP, cy + FIELD * 0.5),
        };
        // At rest the circle is a button, and open its end is the close
        // button. The one in use lies on top.
        let mut hit = |id: Id, rect: Rect, on: bool| {
            let sense = if on { Sense::Click } else { Sense::Hover };
            ctx.interact(id, rect, Rect::EVERYTHING, layer, sense)
        };
        let (r, r_end) = if s.open {
            let r = hit(button, circle, false);
            (r, hit(end, close, true))
        } else {
            let r_end = hit(end, close, false);
            (early.as_ref().map_or_else(|| hit(button, circle, true), |e| e.0), r_end)
        };
        let press = early.map_or_else(|| PressEffect::update(ctx, &r, 1.0), |e| e.1);
        let press_end = PressEffect::update(ctx, &r_end, 1.0);
        let (now, name, hit) =
            if s.open { (end, Icon::Close.name(), close) } else { (button, Icon::Search.name(), circle) };
        ctx.focusable(now);
        if let Some(n) = ctx.access_node(now, Role::Button, hit, layer) {
            n.label(name);
        }
        if (r.hovered && !s.open) || (r_end.hovered && s.open) {
            ctx.cursor = Cursor::Pointer;
        }
        if r.clicked && !s.open {
            (s.open, s.focus) = (true, true);
        } else if r_end.clicked && s.open {
            s.open = false;
        }
        if was && !s.open {
            query.clear();
            ctx.set_focus(None);
        }

        let to = s.open as u32 as f32;
        let (tune_near, tune_far) = if s.open { (OPEN, PART) } else { (CLOSE, CLOSE) };
        let dt = ctx.dt;
        let moving = s.near.step(to, ctx.tuning(tune_near), dt) | s.far.step(to, ctx.tuning(tune_far), dt);
        if moving || was != s.open {
            ctx.request_repaint();
        }
        let (near, far) = (s.near.value, s.far.value);
        let fade = ctx.animate_bool(id.with("search fade"), s.open, Tuning::new(0.12, 1.0)).clamp(0.0, 1.0);
        let start = swollen(&press);
        let closing = press_end.rect.expand(FIELD * motion * press_end.amount.max(0.0));
        let body = lerp_rect(start, field, near);
        let body = Rect { min: body.min, max: vec2(lerp(start.max.x, field.max.x, far), body.max.y) };
        let mut shapes = GlassShapes::new();
        shapes.push(GlassShape::new(body, Corner::Capsule));
        let drop =
            Rect::from_center_size(circle.center().lerp(closing.center(), near.min(1.0)), closing.size());
        if near > 0.002 {
            shapes.push(GlassShape::new(drop, Corner::Capsule));
        }
        let apart = body.distance(&drop);
        if s.merge.step(apart, apart, CREASE * 0.5, |t| ctx.tuning(t), dt) {
            ctx.request_repaint();
        }
        let mut glass = Glass::group(shapes, ctx.theme.regular).fuse(CREASE * s.merge.blend());
        let own = ctx.prepare_glass(button, &mut glass, true).surface();
        let surface = shown.unwrap_or(own);
        glass.glow = if s.open { press_end.glow.or(press.glow) } else { press.glow };
        let color = surface.text_color();
        // The symbols inside the field are gray, as its hint.
        let quiet = surface.secondary_color();
        let mut p = ctx.painter(layer, Rect::EVERYTHING);
        if shown.is_none() {
            p.glass(&glass);
        }
        let k = lerp(press.scale, 1.0, near.clamp(0.0, 1.0));
        let (size, stroke) = glyph(Icon::Search);
        let at = body.min.x + lerp(start.width() * 0.5, 23.0, near.clamp(0.0, 1.0));
        // The light of a press drowns the magnifier until the field opens.
        let seen =
            color.lerp(quiet, near.clamp(0.0, 1.0)).fade((1.0 - press.amount).max(near).clamp(0.0, 1.0));
        // Bar icons are drawn for glass 48 points tall.
        let size = lerp(size * 1.2, size, near.clamp(0.0, 1.0)) * k;
        p.icon_with_stroke(vec2(at, cy), size, Icon::Search, seen, stroke);
        if fade > 0.002 {
            let ink = color.fade(fade);
            let (size, stroke) = glyph(Icon::Mic);
            p.icon_with_stroke(vec2(body.max.x - 26.0, cy), size, Icon::Mic, quiet.fade(fade), stroke);
            let (size, stroke) = glyph(Icon::Close);
            p.icon_with_stroke(drop.center(), size * press_end.scale, Icon::Close, ink, stroke);
        }
        if ctx.shows_focus(now) {
            let ring = ctx.theme.accent.alpha(0.85);
            ctx.painter(layer, Rect::EVERYTHING).stroke(hit.expand(3.5), Corner::Capsule, 2.5, ring);
        }
        if s.open {
            search_edit(ctx, layer, id.with("search text"), body, surface, query, hint, &mut s.focus);
        }
        ctx.set(key, s);
        out.searching = s.open;
        out
    }

    /// Lays out the bar in the middle of a row, or at its start with `beside`
    /// points left for a search circle.
    fn place(&self, ctx: &Context, center: Vec2, beside: f32) -> Place {
        let n = self.tabs.len();
        // Neighbouring selections overlap, as the pill is wider than the
        // distance between tabs: 82 points for tabs 65 apart on iOS 27, where
        // the bar is 353 wide. Held, the selection grows to 104 by 70, with
        // the dark line around it.
        let pad = 4.0;
        let (widest, over) = (86.0, 17.0);
        let room = self.max_width - beside - pad * 2.0;
        let squeezed = ((room - widest) / (n - 1).max(1) as f32).max((room - over) / n as f32);
        let pitch = 77.0f32.min(squeezed.max(44.0));
        let pill = vec2((pitch + over).min(widest), 54.0);
        let size = vec2(pitch * (n - 1) as f32, 0.0) + pill + Vec2::splat(pad * 2.0);
        let width = if beside > 0.0 { (size.x + beside).max(ROW.min(self.max_width)) } else { size.x };
        let row = Rect::from_center_size(center, vec2(width, size.y));
        let bar = Rect::from_min_size(row.min, size).snap(ctx.pixels_per_point);
        Place { pitch, pill, bar, row }
    }

    /// Shows the bar itself. With a circle `beside` it the search is outside
    /// the bar, and `hidden` fades the bar while the search covers it.
    /// While the bar is open it draws the circle `mate` with its own glass.
    fn show_bar(
        self,
        ctx: &mut Context,
        id: Id,
        place: Place,
        beside: bool,
        hidden: f32,
        mate: &mut Option<Mate>,
    ) -> TabBarResponse {
        let n = self.tabs.len();
        let Place { pitch, pill, bar, row } = place;
        let row = if beside { row } else { bar };
        let pad = 4.0;
        let size = bar.size();
        let blob = pill + vec2(21.8, 16.1);
        let center = bar.center();
        let layer = ctx.layer(id, Order::Bar);

        // Minimizing: by scrolling, or as asked.
        let mut mn: Minimize = ctx.get(id.with("minimize"));
        if let Some(offset) = self.scroll {
            if !mn.seen {
                (mn.last, mn.anchor) = (offset, offset);
            }
            let delta = offset - mn.last;
            if delta.abs() > 0.01 {
                let down = delta > 0.0;
                if down != mn.down {
                    mn.anchor = mn.last;
                    mn.down = down;
                }
            }
            if offset <= 0.5 {
                mn.by_scroll = false;
            } else if mn.down && offset - mn.anchor >= SCROLL_TO_MINIMIZE {
                if !mn.by_scroll {
                    mn.held_open = false;
                }
                mn.by_scroll = true;
            } else if !mn.down && mn.anchor - offset >= SCROLL_TO_MINIMIZE {
                mn.by_scroll = false;
            }
            mn.last = offset;
        }
        mn.seen = true;
        let search = self.search && !beside && n > 1;
        if !search || *self.selected + 1 < n {
            mn.shown = (*self.selected).min(n - 1);
        }
        if !self.minimized && !mn.by_scroll {
            mn.held_open = false;
        }
        let want = (self.minimized || mn.by_scroll) && !mn.held_open;
        let dt = ctx.dt;
        let goal = want as u32 as f32;
        let (narrow, drop) = if want { (NARROW, DROP) } else { (RISE, RISE) };
        let mut moving = mn.width.step(goal, ctx.tuning(narrow), dt);
        moving |= mn.drop.step(goal, ctx.tuning(drop), dt);
        // Without an accessory the bar grows back at once.
        let waits = !want && self.accessory.is_some() && mn.drop.value > 0.5;
        let bar_goal = if waits { 1.0 } else { goal };
        moving |= mn.bar.step(bar_goal, ctx.tuning(if want { SHRINK } else { GROW }), dt) || waits;
        if moving {
            ctx.request_repaint();
        }
        let m = mn.bar.value.clamp(0.0, 1.2);
        let cy = center.y;
        let circle = |x: f32| Rect::from_min_size(vec2(x, cy - MINIMIZED * 0.5), Vec2::splat(MINIMIZED));
        let button = circle(bar.min.x + MINIMIZED_INSET);
        let search_button = circle(row.max.x - MINIMIZED_INSET - MINIMIZED);
        let accessory = self.accessory.map(|h| {
            let open =
                Rect::from_min_size(vec2(row.min.x, bar.min.y - ACCESSORY_GAP - h), vec2(row.width(), h));
            let right = if search || beside {
                search_button.min.x
            } else {
                bar.max.x - MINIMIZED_INSET + MINIMIZED_GAP
            };
            let row = Rect {
                min: vec2(button.max.x + MINIMIZED_GAP, cy - h * 0.5),
                max: vec2(right - MINIMIZED_GAP, cy + h * 0.5),
            };
            let (w, d) = (mn.width.value, mn.drop.value);
            let at = vec2(lerp(open.center().x, row.center().x, w), lerp(open.center().y, row.center().y, d));
            Rect::from_center_size(at, vec2(lerp(open.width(), row.width(), w), h))
        });
        if m > 0.002 {
            // A press on the minimized bar expands it, and one on the search
            // button selects the search tab.
            let before = *self.selected;
            let live = want && hidden <= 0.0;
            let mut hit = |key: &str, r: Rect, tab: usize| {
                let sense = if live { Sense::Click } else { Sense::Hover };
                let r = ctx.interact(id.with(key), r, Rect::EVERYTHING, layer, sense);
                if live {
                    if let Some(node) = ctx.access_node(r.id, Role::Button, r.rect, layer) {
                        node.label(self.tabs[tab].1);
                    }
                    ctx.focusable(r.id);
                    if r.hovered {
                        ctx.cursor = Cursor::Pointer;
                    }
                }
                (r.clicked && live, PressEffect::update(ctx, &r, 1.0))
            };
            let (expand, left) = hit("expand", button, mn.shown.min(n - 1));
            let (find, right) = if search { hit("search", search_button, n - 1) } else { (false, left) };
            if !want {
                // The bar that grows back keeps the keyboard.
                ctx.focusable(id);
            }
            if expand {
                if ctx.shows_focus(id.with("expand")) {
                    ctx.set_focus(Some(id));
                }
                mn.held_open = true;
                // Scrolling down again minimizes it again.
                mn.by_scroll = false;
                mn.anchor = mn.last;
                ctx.request_repaint();
            }
            if find {
                *self.selected = n - 1;
            }
            let pitch_at = |i: usize| bar.min.x + pad + pill.x * 0.5 + pitch * i as f32;
            self.draw_minimized(
                ctx,
                id,
                layer,
                bar,
                pill,
                m,
                &left,
                &right,
                &pitch_at,
                mn.shown,
                search,
                hidden,
                &mut mn.merge,
            );
            ctx.set(id.with("minimize"), mn);
            let minimized = mn.width.value.clamp(0.0, 1.0);
            let changed = before != *self.selected;
            return TabBarResponse { changed, accessory, minimized, searching: false };
        }
        mn.merge = Merge::default();
        ctx.set(id.with("minimize"), mn);
        let r = ctx.interact(id, bar, Rect::EVERYTHING, layer, Sense::Drag);
        ctx.focusable(id);
        if r.hovered {
            ctx.cursor = Cursor::Pointer;
        }
        let ox = bar.min.x;
        let at = |i: usize| pad + pill.x * 0.5 + pitch * i as f32;
        let before = *self.selected;
        *self.selected = before.min(n - 1);
        let mut d = load_thumb(ctx, id, (at(0), at(n - 1)), n);
        let drag = drag_target(ctx, id, &r, ox, d.pos.value, at(0), at(n - 1), 10.0);
        let nearest = |x: f32| (((x - at(0)) / pitch).round().max(0.0) as usize).min(n - 1);
        if r.released {
            let p = r.pointer.map_or(d.pos.value, |p| p.x - ox);
            *self.selected = if drag.moved { nearest(d.pos.value) } else { nearest(p) };
        }
        if r.focused {
            if ctx.input.take_key(Key::Right) {
                *self.selected = (*self.selected + 1).min(n - 1);
            }
            if ctx.input.take_key(Key::Left) {
                *self.selected = self.selected.saturating_sub(1);
            }
        }
        for (i, tab) in self.tabs.iter().enumerate() {
            let tid = id.with(("tab", i));
            if ctx.access_requested(tid, &Action::Click) {
                *self.selected = i;
            }
            let cell = Rect::from_center_size(vec2(ox + at(i), center.y), pill);
            if let Some(node) = ctx.access_node(tid, Role::Tab, cell, layer) {
                node.label(tab.1).selected(*self.selected == i);
            }
        }
        let changed = before != *self.selected;
        if changed && d.lift.value < 0.3 {
            d.lift.value = 0.31;
        }
        let target = drag.target.unwrap_or(at(*self.selected));
        let follow = if drag.target.is_some() && !r.pressed {
            Tuning::new(0.12, 0.94)
        } else {
            Tuning::new(0.30, 0.90)
        };
        let flex = ThumbFlex::BLOB.liquid(ctx.theme.blob.liquidity);
        let f = d.step_flex(ctx, target, follow, r.held, pill, blob, flex);
        store_thumb(ctx, id, d);
        let lift = f.lift.clamp(0.0, 1.0);

        // The whole bar swells under the finger, contents included.
        let press = ctx.animate_bool(id.with("press"), r.held, Tuning::new(0.30, 0.74)).max(0.0);
        let (sx, sy) = if ctx.theme.reduce_motion { (1.0, 1.0) } else { (1.040, 1.030) };
        // It rests on whole pixels both ways, so its outline stays a crisp line.
        let held = bar.scale_from_center(sx, sy).snap(ctx.pixels_per_point);
        let body = lerp_rect(bar, held, press);
        let to_x = |x: f32| body.min.x + x / size.x * body.width();
        let drop = thumb_rect(ctx, vec2(to_x(d.pos.value), center.y), &f);
        // Squeezed as a whole, so a tall blob keeps its flat top and bottom.
        let round = Corner::Stretched { base: f.base, power: lerp(2.18, 2.3, lift) };

        // Light under the finger, which stays where it was when let go and
        // fades there.
        let glow = ctx.animate(id.with("glow"), r.held as u32 as f32, glow_tuning(r.held));
        let glow = glow.max(0.0);
        let mut glow_at: Vec2 = ctx.get(id.with("glow at"));
        if r.held
            && let Some(p) = r.pointer
        {
            glow_at = vec2(within(p.x, body.min.x, body.max.x), within(p.y, body.min.y, body.max.y)) - center;
            ctx.set(id.with("glow at"), glow_at);
        }
        let glow_at = center + glow_at;

        let mut g = Glass::new(body, Corner::Capsule, ctx.theme.regular);
        if let Some(mate) = mate {
            // Reduced motion leaves out the flow between them.
            let reach = if ctx.theme.reduce_motion { 0.0 } else { MATE_REACH };
            let gap = mate.rect.min.x - body.max.x;
            if mate.merge.step(gap, gap, reach, |t| ctx.tuning(t), ctx.dt) {
                ctx.request_repaint();
            }
            g.shapes.push(GlassShape::new(mate.rect, Corner::Capsule));
            g = g.fuse(MATE_FUSE);
        }
        let a = ctx.prepare_glass(id, &mut g, true);
        g = g.glow(glow_at, glow * lerp(0.5, 0.2, a.darkness));
        g.brightness = 0.045 * press;
        let s = a.surface();
        if let Some(mate) = mate {
            let fuse = mate.merge.blend();
            let part =
                GlassPart { fuse, refraction: 1.0, shadow: 1.0, brightness: g.brightness, glow: g.glow };
            g.parts = vec![part, GlassPart { brightness: 0.0, glow: mate.glow, ..part }];
            mate.surface = Some(s);
        }
        let accent = ctx.theme.accent;
        let accent = if a.darkness > 0.5 { accent.lerp(Color::WHITE, 0.15) } else { accent };
        // Up to the middle of the setting the blob is pure glass. Towards tinted it gets
        // a milky body under the labels and bends less.
        let veil = ctx.theme.tab_blob_veil();
        let mut m = ctx.theme.blob;
        m.refraction *= 1.0 - 0.55 * veil;
        m.pinch *= 1.0 - 0.6 * veil;
        m.dispersion *= 1.0 - 0.7 * veil;
        m.inner_glow += 0.10 * veil;
        // The shade inside the blob goes over the labels, which would bend it.
        let shade = Material { inner_shadow: m.inner_shadow, edge_sides: 1.0, ..Material::blur(0.0) };
        m.inner_shadow = 0.0;
        let mut shade = Glass::new(drop, round, shade).presence(lift);
        shade.darkness = Some(a.darkness);
        // The press lights the bar, and the lens shows that light without adding
        // its own on light glass, where it would drown the shade inside it.
        let mut lens =
            Glass::new(drop, round, m).presence(lift).glow(glow_at, glow * lerp(0.0, 0.12, a.darkness));
        lens.light_bend = f.bend;
        lens.darkness = Some(a.darkness);
        // The labels bend on their own, and only over the bar: the caps that
        // stand proud of it belong to the lens.
        let mut m = ctx.theme.blob_labels;
        m.refraction *= 1.0 - 0.55 * veil;
        m.dispersion *= 1.0 - 0.7 * veil;
        let mut warp = Glass::new(drop, round, m).presence(lift);
        warp.light_bend = f.bend;
        warp.darkness = Some(a.darkness);
        let inside = body.expand(-3.5);
        let milk = Color::WHITE.lerp(Color::gray(0.30), a.darkness).alpha(0.85 * veil * lift);
        let small = TextStyle::new(10.5).weight(Weight::Semibold);
        let labels: Vec<_> = self.tabs.iter().map(|t| ctx.text.layout(t.1, &small)).collect();

        let mut p = ctx.painter(layer, Rect::EVERYTHING);
        p.glass(&g);
        // The selection at rest is a flat shade of the bar, as on iOS 27:
        // slightly darker on light glass, much darker on dark glass.
        let pill = Color::black(lerp(PILL.0, PILL.1, a.darkness));
        p.fill(drop, round, pill.fade((1.0 - lift * 1.5).max(0.0)));
        p.fill(drop, round, milk);
        let draw = |p: &mut crate::paint::Painter, c: Color, k: f32| {
            for (i, label) in labels.iter().enumerate() {
                let m = vec2(to_x(at(i)), center.y);
                p.icon(m + vec2(0.0, -7.5) * k, ICON * k, self.tabs[i].0, c);
                let lr = Rect::from_center_size(m + vec2(0.0, 14.5) * k, label.size);
                p.text_centered(lr, label, c, k);
            }
        };
        let out = p.add_mask(drop, round, true, Feather::default());
        p.with_mask(out, |p| draw(p, s.text_color(), 1.0));
        p.glass(&lens);
        let inm = p.add_mask(drop, round, false, Feather::default());
        p.with_mask(inm, |p| draw(p, accent, 1.0 + 0.18 * lift));
        let over = p.add_mask(
            inside,
            Corner::Capsule,
            false,
            Feather { left: 6.0, top: 6.0, right: 6.0, bottom: 6.0 },
        );
        p.with_mask(over, |p| p.glass(&warp));
        p.glass(&shade);
        if ctx.shows_focus(id) {
            let mut p = ctx.painter(layer, Rect::EVERYTHING);
            p.stroke(body.expand(3.5), Corner::Capsule, 2.5, accent);
        }
        TabBarResponse { changed, accessory, minimized: 0.0, searching: false }
    }

    /// Draws the bar while it minimizes or is minimized: one glass element
    /// whose body shrinks into `button` while the search tab splits off into
    /// `search_button`. At the start the search shape lies inside the bar, so
    /// the two are exactly the bar; as they part, the glass bridges them with
    /// a neck that snaps. Labels and the other icons fade at once; the icon of
    /// the shown tab and the search icon travel into their buttons.
    #[allow(clippy::too_many_arguments)]
    fn draw_minimized(
        &self,
        ctx: &mut Context,
        id: Id,
        layer: usize,
        bar: Rect,
        pill: Vec2,
        m: f32,
        button: &PressEffect,
        search_button: &PressEffect,
        at: &dyn Fn(usize) -> f32,
        shown: usize,
        search: bool,
        hidden: f32,
        merge: &mut Merge,
    ) {
        if hidden >= 1.0 {
            return;
        }
        let n = self.tabs.len();
        let cy = bar.center().y;
        let body = lerp_rect(bar, button.rect, m);
        let cell = Rect::from_center_size(vec2(at(n - 1), cy), pill);
        let mut shapes = vec![GlassShape::new(body, Corner::Capsule)];
        if search {
            let end = lerp_rect(cell, search_button.rect, m);
            shapes.push(GlassShape::new(end, Corner::Capsule));
            let dt = ctx.dt;
            let apart = body.distance(&end);
            if merge.step(apart, apart, CREASE * 0.5, |t| ctx.tuning(t), dt) {
                ctx.request_repaint();
            }
        }
        let mut g = Glass::group(shapes, ctx.theme.regular).fuse(CREASE * merge.blend());
        let a = ctx.prepare_glass(id, &mut g, true);
        // The light of a press goes as the bar grows back.
        let lit = if search_button.amount > button.amount { search_button.glow } else { button.glow };
        g.glow = lit.map(|(at, k)| (at, k * m.min(1.0)));
        let s = a.surface();
        let accent = ctx.theme.accent;
        let accent = if a.darkness > 0.5 { accent.lerp(Color::WHITE, 0.15) } else { accent };
        // The labels and the icons that do not stay fade in the first frames.
        let fade = 1.0 - smoothstep(0.0, 0.15, m);
        let small = TextStyle::new(10.5).weight(Weight::Semibold);
        let labels: Vec<_> = self.tabs.iter().map(|t| ctx.text.layout(t.1, &small)).collect();
        let mut p = ctx.painter(layer, Rect::EVERYTHING);
        p.opacity = 1.0 - hidden;
        p.glass(&g);
        let selected = *self.selected;
        // The selection shade goes with the labels.
        if fade > 0.002 {
            let shade = Color::black(lerp(PILL.0, PILL.1, a.darkness)).fade(fade);
            p.fill(Rect::from_center_size(vec2(at(selected), cy), pill), Corner::Capsule, shade);
        }
        let size = lerp(ICON, ICON_MINIMIZED, m);
        for (i, ((icon, _), label)) in self.tabs.iter().zip(&labels).enumerate() {
            let is_search = search && i + 1 == n;
            let color = if i == selected { accent } else { s.text_color() };
            let rest = vec2(at(i), cy - 7.5);
            if i == shown && !is_search {
                let c = rest.lerp(button.rect.center(), m);
                p.icon(c, size * lerp(1.0, button.scale, m), *icon, color);
            } else if is_search {
                let c = rest.lerp(search_button.rect.center(), m);
                p.icon(c, size * lerp(1.0, search_button.scale, m), *icon, color);
            } else if fade > 0.002 {
                p.icon(rest, ICON, *icon, color.fade(fade));
            }
            if fade > 0.002 {
                let lr = Rect::from_center_size(vec2(at(i), cy + 14.5), label.size);
                p.text_centered(lr, label, color.fade(fade), 1.0);
            }
        }
        for (key, press) in [("expand", button), ("search", search_button)] {
            if ctx.shows_focus(id.with(key)) {
                let mut p = ctx.painter(layer, Rect::EVERYTHING);
                p.stroke(press.rect.expand(3.5), Corner::Capsule, 2.5, accent.alpha(0.85));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Event;

    #[test]
    fn a_tab_picked_while_minimized_is_selected_in_place() {
        // iOS 27 Music: with Search picked on the minimized bar, the bar opens
        // with the selection on Search. It does not travel there.
        let tabs = [(Icon::Home, "Home"), (Icon::Music, "Library"), (Icon::Search, "Search")];
        let mut ctx = Context::new();
        let (id, center) = (Id::new("tabs"), vec2(400.0, 540.0));
        let (mut selected, mut t) = (0, 0.0);
        let mut frame = |ctx: &mut Context, minimized: bool, ev: &[Event]| {
            t += 1.0 / 60.0;
            ctx.begin_frame(vec2(800.0, 600.0), 1.0, t, ev);
            let bar = TabBar::new(&mut selected, &tabs).search_tab().minimized(minimized);
            let place = bar.place(ctx, center, 0.0);
            let out = bar.show(ctx, id, center);
            ctx.end_frame();
            (out, place, selected)
        };
        for _ in 0..60 {
            frame(&mut ctx, false, &[]);
        }
        let mut at = Rect::NOTHING;
        for _ in 0..60 {
            at = frame(&mut ctx, true, &[]).1.bar;
        }
        let search = vec2(at.max.x - MINIMIZED_INSET - MINIMIZED * 0.5, center.y);
        frame(&mut ctx, true, &[Event::PointerMoved(search)]);
        frame(&mut ctx, true, &[Event::PointerDown]);
        assert_eq!(frame(&mut ctx, true, &[Event::PointerUp]).2, 2);
        for _ in 0..30 {
            frame(&mut ctx, true, &[]);
        }
        let mut open = 0;
        for i in 0..90 {
            let (out, place, _) = frame(&mut ctx, false, &[]);
            if out.minimized > 0.0 || ctx.try_get::<Minimize>(id.with("minimize")).unwrap().bar.value > 0.002
            {
                continue;
            }
            open += 1;
            let first = 4.0 + place.pill.x * 0.5;
            let home = first + place.pitch * 2.0;
            let thumb = load_thumb(&mut ctx, id, (first, home), 3);
            assert!((thumb.pos.value - home).abs() < 0.01, "frame {i}: {} not {home}", thumb.pos.value);
            assert_eq!(thumb.lift.value, 0.0, "frame {i}");
        }
        assert!(open > 30);
    }

    #[test]
    fn a_held_bar_flows_into_its_search_circle_and_parts_when_let_go() {
        // iOS 27 Phone.
        let tabs = [(Icon::Home, "A"), (Icon::Music, "B"), (Icon::Clock, "C"), (Icon::Star, "D")];
        let (id, center) = (Id::new("tabs"), vec2(400.0, 540.0));
        let mut ctx = Context::new();
        let (mut selected, mut query) = (3, String::new());
        let mut last = 0.0;
        for i in 0..180 {
            let ev = match i {
                40 => vec![Event::PointerMoved(vec2(center.x + 50.0, center.y)), Event::PointerDown],
                100 => vec![Event::PointerUp],
                _ => vec![],
            };
            ctx.begin_frame(vec2(800.0, 600.0), 1.0, i as f64 / 60.0, &ev);
            let bar = TabBar::new(&mut selected, &tabs).max_width(353.0).search(&mut query, "Search");
            bar.show(&mut ctx, id, center);
            ctx.end_frame();
            let pair = ctx.paint.data.glasses.iter().find(|g| g.shape_count == 2).expect("one surface");
            let blend = ctx.paint.data.gshapes[pair.shape_start as usize].fuse;
            assert!((blend - last).abs() < 0.4, "frame {i}: {last} to {blend}");
            last = blend;
            match i {
                0..40 | 179 => assert_eq!(blend, 0.0, "frame {i}: at rest they keep their shapes"),
                99 => assert_eq!(blend, 1.0, "held they are one drop"),
                _ => {}
            }
        }
    }

    #[test]
    fn glass_beside_the_bar_keeps_its_shape_at_rest() {
        let tabs = [(Icon::Home, "Home"), (Icon::Music, "Library"), (Icon::Search, "Search")];
        let (id, center) = (Id::new("tabs"), vec2(400.0, 540.0));
        // The search field with its close button, and the minimized bar with
        // its search button: a drop splits in motion and nothing pulls after.
        for field in [true, false] {
            let mut ctx = Context::new();
            let (mut selected, mut query, mut blended) = (0, String::new(), false);
            for i in 0..240 {
                let t = i as f64 / 60.0;
                let mut ev = vec![];
                if field && i == 60 {
                    let x = center.x + ROW * 0.5 - CIRCLE * 0.5;
                    ev = vec![Event::PointerMoved(vec2(x, center.y)), Event::PointerDown];
                } else if field && i == 64 {
                    ev = vec![Event::PointerUp];
                }
                ctx.begin_frame(vec2(800.0, 600.0), 1.0, t, &ev);
                let bar = TabBar::new(&mut selected, &tabs);
                let bar = if field {
                    bar.search(&mut query, "Search")
                } else {
                    bar.search_tab().minimized(i >= 60)
                };
                bar.show(&mut ctx, id, center);
                ctx.end_frame();
                let pair = ctx.paint.data.glasses.iter().find(|g| g.shape_count == 2);
                blended |= pair.is_some_and(|g| g.fuse > 0.0);
                if i == 239 {
                    assert_eq!(pair.expect("two pieces").fuse, 0.0);
                }
            }
            assert!(blended, "they part as one drop");
        }
    }
}
