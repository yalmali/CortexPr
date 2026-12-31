//! Sheets: panels at the bottom of the window that rise from its edge, or
//! grow out of the control that opened them and flow back into it.

use crate::animation::{Spring, Spring2d, Tuning};
use crate::color::Color;
use crate::context::{Context, Id, Order, Sense};
use crate::geometry::{Rect, Vec2, lerp, smoothstep, vec2};
use crate::input::Key;
use crate::material::{Corner, Glass};
use crate::theme::Surface;
use crate::ui::Ui;
use crate::widgets::popup::{BLUR_WHILE_FORMING, GlassSource, forming_blur};
use crate::widgets::press::rubber_band;

/// How a sheet that grows out of a control moves, measured on iOS 27 Mail
/// at 60 fps, where the New Message sheet grows out of the compose button.
/// Its top edge follows a spring of about 0.30 seconds at 0.85 damping and
/// overshoots by under a percent, the width leads and the height follows,
/// so the card is squarer than its path at first.
const GROW_CENTER: Tuning = Tuning::new(0.30, 0.85);
const GROW_WIDTH: Tuning = Tuning::new(0.26, 0.85);
const GROW_HEIGHT: Tuning = Tuning::new(0.36, 0.85);
/// On the way back the sheet lands in about 8 frames, the width ahead of the
/// height, so it turns taller than wide as it drops into the button.
const BACK_CENTER: Tuning = Tuning::new(0.22, 0.9);
const BACK_WIDTH: Tuning = Tuning::new(0.19, 0.9);
const BACK_HEIGHT: Tuning = Tuning::new(0.24, 0.9);

/// A size at which a [`Sheet`] stops, see [`Sheet::detents`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Detent {
    /// A sheet this many points high, such as a bar that shows only a search
    /// field.
    Height(f32),
    /// A little under half of the area.
    Medium,
    /// Nearly the whole area. The sheet attaches to its edges and turns
    /// solid, and the content behind is dimmed.
    Large,
}

/// How a sheet with stops moves and changes with its height, measured on the
/// sheet of iOS 27 Maps at 60 fps. The first four numbers are the space
/// between the top of the sheet and the bottom of the area.
const MEDIUM: f32 = 0.441;
const LARGE: f32 = 0.931;
/// The space on the sides and below: at 90 points and less, at the medium
/// size, and none at the large size, in a straight line in between.
const SMALLEST: f32 = 90.0;
const GAP_SMALL: f32 = 28.0;
const GAP_MEDIUM: f32 = 8.0;
/// A release faster than this, in points per second, goes on to the next
/// stop in its direction.
const FLICK: f32 = 300.0;
const STOP: Tuning = Tuning::new(0.40, 0.84);

impl Detent {
    /// Returns the space between the top of the sheet and the bottom of an
    /// area of `height`.
    fn reach(self, height: f32) -> f32 {
        let large = height * LARGE;
        match self {
            Detent::Medium => height * MEDIUM,
            Detent::Large => large,
            Detent::Height(h) => {
                let h = h.max(44.0).min(large);
                // The space below the sheet depends on where its top is.
                let mut reach = h;
                for _ in 0..8 {
                    reach = h + sheet_gap(reach, height);
                }
                reach.min(large)
            }
        }
    }
}

/// How far a sheet that reaches `reach` points up is on its way from the
/// medium to the large size.
fn sheet_progress(reach: f32, height: f32) -> f32 {
    ((reach / height.max(1.0) - MEDIUM) / (LARGE - MEDIUM)).clamp(0.0, 1.0)
}

/// Space at the sides of and below a sheet that reaches `reach` points up.
fn sheet_gap(reach: f32, height: f32) -> f32 {
    let medium = height * MEDIUM;
    if reach >= medium {
        return GAP_MEDIUM * (1.0 - sheet_progress(reach, height));
    }
    let t = (reach - SMALLEST) / (medium - SMALLEST).max(1.0);
    lerp(GAP_SMALL, GAP_MEDIUM, t.clamp(0.0, 1.0))
}

/// Panel that rises from the bottom edge and can be flicked away, or grows
/// out of the control that opened it with [`Sheet::from`].
///
/// ```
/// # use rust_glass::prelude::*;
/// # fn f(ctx: &mut Context, screen: Rect, open: &mut bool) {
/// let items = [BarItem::Icon(Icon::Filter), BarItem::Search("Search"), BarItem::Icon(Icon::Compose)];
/// let bar = Toolbar::new("tools", &items).show(ctx, screen);
/// if bar.clicked == Some(2) {
///     *open = true;
/// }
/// let mut sheet = Sheet::new("compose").size(380.0, 520.0);
/// if let Some(source) = bar.source(2) {
///     sheet = sheet.from(source);
/// }
/// sheet.show(ctx, open, |ui| {
///     ui.heading("New Message");
/// });
/// # }
/// ```
pub struct Sheet<'a> {
    id: Id,
    size: Vec2,
    area: Option<Rect>,
    gap: f32,
    corner: f32,
    from: Option<GlassSource>,
    opaque: bool,
    detents: &'a [Detent],
    detent: Option<&'a mut usize>,
    persistent: bool,
}

/// Color of an opaque sheet: white, or in the dark appearance the lifted
/// gray of iOS 27 Mail's New Message sheet.
fn opaque_color(dark: bool) -> Color {
    if dark { Color::rgb(26.0 / 255.0, 25.0 / 255.0, 27.0 / 255.0) } else { Color::WHITE }
}

#[derive(Clone, Copy, Default)]
struct State {
    /// How far a rising sheet is below its place, 0 to 1.
    y: Spring,
    /// How far the finger holds the sheet below its place, and how much of
    /// that it was pulled since the press.
    drag: f32,
    pull: f32,
    init: bool,
    /// The shape of a sheet that grows out of a control.
    center: Spring2d,
    width: Spring,
    height: Spring,
    /// It is shown, or on its way back into its control.
    live: bool,
    born: u64,
    /// How far a sheet with stops reaches up.
    reach: Spring,
    /// Where the sheet was when the drag began: how far it reached up, or for
    /// one without stops how far below its place it was.
    grab: f32,
}

/// `area` to dim: where it ends at the edge of the window it goes on past it,
/// so glass at that edge has dimmed content to bend. Everywhere else it ends
/// where it is.
fn past_window(area: Rect, window: Rect) -> Rect {
    let beyond = 64.0;
    let mut r = area;
    if area.min.x <= window.min.x {
        r.min.x -= beyond;
    }
    if area.min.y <= window.min.y {
        r.min.y -= beyond;
    }
    if area.max.x >= window.max.x {
        r.max.x += beyond;
    }
    if area.max.y >= window.max.y {
        r.max.y += beyond;
    }
    r
}

impl<'a> Sheet<'a> {
    /// Creates a sheet 480 by 360 points.
    pub fn new(id: impl std::hash::Hash) -> Self {
        Self::with_id(Id::new(id))
    }

    fn with_id(id: Id) -> Self {
        Self {
            id,
            size: vec2(480.0, 360.0),
            area: None,
            gap: 14.0,
            corner: 34.0,
            from: None,
            opaque: false,
            detents: &[],
            detent: None,
            persistent: false,
        }
    }

    /// Sets the size of the sheet. It stays inside its area.
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.size = vec2(width, height);
        self
    }

    /// Sets the area the sheet sits at the bottom of and dims, such as a
    /// phone sized screen inside the window. The default is the window.
    pub fn within(mut self, area: Rect) -> Self {
        self.area = Some(area);
        self
    }

    /// Sets the space between the sheet and the bottom of its area. The
    /// default is 14; 0 attaches it to the edge.
    pub fn gap(mut self, gap: f32) -> Self {
        self.gap = gap;
        self
    }

    /// Sets the corner radius. The default is 34.
    pub fn corner(mut self, radius: f32) -> Self {
        self.corner = radius;
        self
    }

    /// Fills the sheet with a solid color instead of glass, as iOS does for
    /// a sheet at full height: white, or a lifted gray in the dark
    /// appearance. A sheet that grows out of a control turns solid as it
    /// leaves the control.
    pub fn opaque(mut self) -> Self {
        self.opaque = true;
        self
    }

    /// Grows the sheet out of the glass of a control, as sheets grow out of
    /// toolbar buttons on iOS 27: the glass of the button swells into a card
    /// that shows the content of the sheet at a small scale and grows into
    /// the sheet, and it flows back into the button when it closes. The
    /// content takes input once the sheet is in place.
    pub fn from(mut self, source: GlassSource) -> Self {
        self.from = Some(source);
        self
    }

    /// Lets the sheet stop at several sizes. `current` is the index of the one
    /// it is at: dragging the sheet changes it, and setting it moves the
    /// sheet. The sheet takes its height from the stops and its width from
    /// [`size`](Self::size), and it changes with its height as on iOS 27:
    /// a small one floats, and one that reaches the large size attaches to
    /// the edges, turns solid and dims what is behind it. Below the large
    /// size the content behind takes input. A sheet with stops rises from the
    /// bottom edge.
    ///
    /// ```
    /// # use rust_glass::prelude::*;
    /// # fn f(ctx: &mut Context, open: &mut bool, stop: &mut usize) {
    /// const STOPS: [Detent; 3] = [Detent::Height(62.0), Detent::Medium, Detent::Large];
    /// Sheet::new("places").detents(&STOPS, stop).persistent().show(ctx, open, |ui| {
    ///     ui.heading("Places");
    /// });
    /// # }
    /// ```
    pub fn detents(mut self, detents: &'a [Detent], current: &'a mut usize) -> Self {
        self.detents = detents;
        self.detent = Some(current);
        self
    }

    /// Keeps a sheet with stops open: it goes no lower than its smallest size
    /// and Escape leaves it alone.
    pub fn persistent(mut self) -> Self {
        self.persistent = true;
        self
    }

    /// Shows the sheet while `open` is set, and while it leaves. `f` draws
    /// the content. A click outside, Escape, or flicking the sheet down
    /// clears `open`.
    pub fn show(mut self, ctx: &mut Context, open: &mut bool, f: impl FnOnce(&mut Ui)) {
        let area = self.area.unwrap_or(ctx.screen);
        if let Some(current) = self.detent.take()
            && !self.detents.is_empty()
        {
            return self.stops(ctx, open, area, current, f);
        }
        let size = self.size.min(area.size());
        let rest =
            Rect::from_min_size(vec2(area.center().x - size.x * 0.5, area.max.y - self.gap - size.y), size);
        match self.from {
            Some(source) => self.grow(ctx, open, area, rest, source, f),
            None => self.rise(ctx, open, area, rest, f),
        }
    }

    /// Reads the grip at the top of a sheet that moves down at `speed` points
    /// per second. Let go, a sheet goes on the way it is flicked, and one that
    /// is held still closes past a little over a quarter of its height. A sheet
    /// caught `below` its place, on its way up, stays under the finger.
    #[allow(clippy::too_many_arguments)]
    fn grip(
        &self,
        ctx: &mut Context,
        s: &mut State,
        open: &mut bool,
        layer: usize,
        rect: Rect,
        area: Rect,
        below: f32,
        speed: f32,
    ) {
        let id = self.id;
        let dim = ctx.interact(id.with("dim"), area, Rect::EVERYTHING, layer, Sense::Click);
        if *open {
            ctx.hold_focus(layer);
        }
        ctx.interact(id.with("block"), rect, Rect::EVERYTHING, layer, Sense::Hover);
        let grip = Rect::from_min_size(rect.min, vec2(rect.width(), 34.0));
        let gr = ctx.interact(id.with("grip"), grip, Rect::EVERYTHING, layer, Sense::Drag);
        if gr.pressed {
            s.grab = below.max(0.0);
        }
        if gr.held {
            s.pull = ctx.pointer_or(Vec2::ZERO).y - ctx.input.press_origin.y;
            let d = s.grab + s.pull;
            s.drag = if d < 0.0 { rubber_band(d, 24.0) } else { d };
        }
        let far = s.pull > rect.height() * 0.28;
        if gr.released && s.pull > 0.0 && (speed > FLICK || (far && speed > -FLICK)) {
            *open = false;
        }
        if !gr.held {
            (s.drag, s.pull) = (0.0, 0.0);
        }
        if dim.clicked {
            *open = false;
        }
    }

    /// The sheet that rises from the bottom edge.
    fn rise(self, ctx: &mut Context, open: &mut bool, area: Rect, rest: Rect, f: impl FnOnce(&mut Ui)) {
        let id = self.id;
        let mut s: State = ctx.get(id);
        if !s.init {
            s.y = Spring::new(1.0);
            s.init = true;
        }
        let travel = rest.height() + self.gap + 26.0;
        let layer = ctx.layer(id, Order::Modal);
        let target = if *open { s.drag / travel } else { 1.0 };
        let tune = if s.drag != 0.0 { Tuning::new(0.08, 1.0) } else { Tuning::new(0.42, 0.82) };
        if s.y.step(target, ctx.tuning(tune), ctx.dt) {
            ctx.request_repaint();
        }
        if s.y.value > 0.998 && !*open {
            s.drag = 0.0;
            ctx.set(id, s);
            return;
        }
        let k = (1.0 - s.y.value).clamp(0.0, 1.0);
        let r = rest.translate(vec2(0.0, s.y.value * travel));
        let (below, speed) = (s.y.value * travel, s.y.velocity * travel);
        self.grip(ctx, &mut s, open, layer, r, area, below, speed);
        // The sheet stretches a little when pulled up.
        let stretch = (-s.y.value * travel).max(0.0);
        let body = Rect { min: r.min, max: vec2(r.max.x, r.max.y + stretch) };
        let mut g = Glass::new(body, Corner::Radius(self.corner), ctx.theme.thick).presence(k.max(0.4));
        let a = ctx.prepare_glass(id, &mut g, false);
        let screen = ctx.screen;
        let mut p = ctx.painter(layer, area.expand(64.0));
        p.fill(past_window(area, screen), 0.0, Color::black(0.22 * k));
        p.glass(&g);
        let mut surface = a.surface();
        if self.opaque {
            let dark = ctx.theme.dark;
            let fill = opaque_color(dark).alpha(k.max(0.4));
            ctx.painter(layer, area.expand(64.0)).fill(body, Corner::Radius(self.corner), fill);
            surface = Surface::Content { dark };
        }
        grip_bar(ctx, layer, r, surface.tertiary_color());
        let inner = Rect { min: r.min + vec2(24.0, 34.0), max: r.max - vec2(24.0, 20.0) };
        let mut ui = Ui::new(ctx, layer, id, inner);
        ui.surface = surface;
        ui.clip = body;
        f(&mut ui);
        // The content comes into focus as the sheet arrives, but stays as it
        // is while the sheet is dragged: sharp, unless it was caught on its
        // way.
        let formed = if s.drag == 0.0 { k } else { 1.0 - (s.grab / travel).clamp(0.0, 1.0) };
        if formed < 1.0 {
            let blur = BLUR_WHILE_FORMING * (1.0 - smoothstep(0.5, 1.0, formed));
            let corner = Corner::Radius((self.corner - 2.0).max(0.0));
            forming_blur(&mut ctx.painter(layer, area), body.shrink(2.0), corner, blur, k);
        }
        ctx.set(id, s);
        if *open && ctx.input.take_key(Key::Escape) {
            *open = false;
        }
    }

    /// The sheet that stops at several sizes.
    fn stops(
        self,
        ctx: &mut Context,
        open: &mut bool,
        area: Rect,
        current: &mut usize,
        f: impl FnOnce(&mut Ui),
    ) {
        let id = self.id;
        let mut s: State = ctx.get(id);
        if !*open && !s.live {
            return;
        }
        if !s.live {
            s = State { live: true, reach: Spring::new(0.0), ..State::default() };
        }
        let tall = area.height();
        let last = self.detents.len() - 1;
        *current = (*current).min(last);
        let reaches = || self.detents.iter().map(|d| d.reach(tall));
        let lowest = reaches().fold(f32::INFINITY, f32::min);
        let highest = reaches().fold(0.0, f32::max);
        let layer = ctx.layer(id, Order::Modal);

        // Where the sheet is, from how far it reaches up. Below its lowest
        // stop it keeps its size and slides out of the area.
        let place = |reach: f32| {
            let gap = sheet_gap(reach, tall);
            let height = reach.max(lowest) - sheet_gap(reach.max(lowest), tall);
            let width = self.size.x.min(area.width() - 2.0 * gap).max(1.0);
            Rect::from_min_size(vec2(area.center().x - width * 0.5, area.max.y - reach), vec2(width, height))
        };
        let modal = sheet_progress(s.reach.value, tall);
        if modal > 0.5 && *open {
            // At the large size only the sheet takes input. A click beside it
            // brings it back down, or closes it when it has no lower stop.
            ctx.hold_focus(layer);
            if ctx.interact(id.with("dim"), area, Rect::EVERYTHING, layer, Sense::Click).clicked {
                let lower = |i: &usize| self.detents[*i].reach(tall) < highest - 1.0;
                match (0..=last)
                    .filter(lower)
                    .max_by(|a, b| self.detents[*a].reach(tall).total_cmp(&self.detents[*b].reach(tall)))
                {
                    Some(i) => *current = i,
                    None if !self.persistent => *open = false,
                    None => {}
                }
            }
        }
        // Any free spot of the sheet drags it.
        let drag = ctx.interact(id.with("grip"), place(s.reach.value), Rect::EVERYTHING, layer, Sense::Drag);
        if drag.pressed {
            s.grab = s.reach.value;
        }
        let up = ctx.input.press_origin.y - ctx.pointer_or(ctx.input.press_origin).y;
        let held = drag.held && up.abs() > 0.5;
        let mut target = if *open { self.detents[*current].reach(tall) } else { 0.0 };
        if held {
            target = s.grab + up;
            if target > highest {
                target = highest + rubber_band(target - highest, 24.0);
            } else if self.persistent && target < lowest {
                target = lowest + rubber_band(target - lowest, 24.0);
            }
        }
        if drag.released && *open {
            let at = s.reach.value;
            let speed = s.reach.velocity;
            let ahead = |r: f32| (r - at) * speed.signum() > 1.0;
            let near = |i: &usize| (self.detents[*i].reach(tall) - at).abs();
            let flick = speed.abs() > FLICK;
            let next = (0..=last)
                .filter(|i| !flick || ahead(self.detents[*i].reach(tall)))
                .min_by(|a, b| near(a).total_cmp(&near(b)));
            let below = at < lowest * if flick && speed < 0.0 { 1.0 } else { 0.5 };
            if below && !self.persistent {
                *open = false;
            } else if let Some(i) = next {
                *current = i;
            } else if speed < 0.0 && !self.persistent {
                *open = false;
            }
            target = if *open { self.detents[*current].reach(tall) } else { 0.0 };
        }
        let tune = if held { Tuning::new(0.05, 1.0) } else { STOP };
        if s.reach.step(target, ctx.tuning(tune), ctx.dt) {
            ctx.request_repaint();
        }
        if !*open && s.reach.value < 1.0 {
            ctx.set(id, State::default());
            ctx.request_repaint();
            return;
        }

        let reach = s.reach.value;
        let k = sheet_progress(reach, tall);
        let body = place(reach);
        let clip = area.expand(64.0);
        // The lower corners straighten out as the sheet meets the edge.
        let low = self.corner * (1.0 - k);
        let corner = Corner::Each([self.corner, self.corner, low, low]);
        let mut g = Glass::new(body, corner, ctx.theme.thick);
        let a = ctx.prepare_glass(id, &mut g, false);
        let screen = ctx.screen;
        let dark = ctx.theme.dark;
        let solid = if self.opaque { 1.0 } else { ((k - 0.2) / 0.8).clamp(0.0, 1.0) };
        let mut p = ctx.painter(layer, clip);
        if k > 0.0 {
            p.fill(past_window(area, screen), 0.0, Color::black(0.22 * k));
        }
        p.glass(&g);
        if solid > 0.0 {
            // A light gray, so white cards stand out on it.
            let fill = if dark || self.opaque { opaque_color(dark) } else { Color::hex(0xF0EFF5) };
            p.fill(body, corner, fill.alpha(solid));
        }
        let surface = if solid > 0.5 { Surface::Content { dark } } else { a.surface() };
        let at = Rect::from_center_size(vec2(body.center().x, body.min.y + 6.5), vec2(58.0, 4.0));
        let mark = Color::black(lerp(0.40, 0.25, solid)).lerp(Color::white(0.36), surface.darkness());
        p.fill(at, Corner::Capsule, mark);
        let inner = Rect { min: body.min + vec2(16.0, 16.0), max: body.max - vec2(16.0, 0.0) };
        let mut ui = Ui::new(ctx, layer, id, inner);
        ui.surface = surface;
        ui.clip = body;
        f(&mut ui);
        ctx.set(id, s);
        if *open && !self.persistent && ctx.input.take_key(Key::Escape) {
            *open = false;
        }
    }

    /// The sheet that grows out of the glass of `source`.
    fn grow(
        self,
        ctx: &mut Context,
        open: &mut bool,
        area: Rect,
        rest: Rect,
        source: GlassSource,
        f: impl FnOnce(&mut Ui),
    ) {
        let id = self.id;
        let mut s: State = ctx.get(id);
        if !*open && !s.live {
            return;
        }
        let from = source.rect;
        if *open && !s.live {
            s = State {
                center: Spring2d::new(from.center()),
                width: Spring::new(from.width()),
                height: Spring::new(from.height()),
                live: true,
                born: ctx.frame,
                ..State::default()
            };
        }
        // The control drew its glass already in the frame the sheet opens,
        // so the sheet takes over from the next frame on.
        if ctx.frame == s.born {
            ctx.take_glass(source.id);
            ctx.request_repaint();
            ctx.set(id, s);
            return;
        }
        let place = rest.translate(vec2(0.0, s.drag.max(0.0)));
        let target = if *open { place } else { from };
        let (center, width, height) = if *open {
            (GROW_CENTER, GROW_WIDTH, GROW_HEIGHT)
        } else {
            (BACK_CENTER, BACK_WIDTH, BACK_HEIGHT)
        };
        let dragging = s.drag != 0.0;
        let quick = Tuning::new(0.08, 1.0);
        let dt = ctx.dt;
        let mut moving =
            s.center.step(target.center(), ctx.tuning(if dragging { quick } else { center }), dt);
        moving |= s.width.step(target.width(), ctx.tuning(width), dt);
        moving |= s.height.step(target.height(), ctx.tuning(height), dt);
        if moving {
            ctx.request_repaint();
        }
        let shape = Rect::from_center_size(
            s.center.value(),
            vec2(s.width.value, s.height.value).max(Vec2::splat(1.0)),
        );
        // How far the sheet has grown out of the control, by its width.
        let k = ((shape.width() - from.width()) / (rest.width() - from.width()).max(1.0)).clamp(0.0, 1.0);
        let home = {
            let off = (shape.min - from.min).abs().max((shape.max - from.max).abs());
            off.x.max(off.y) < 1.0
        };
        let back = !*open && (home || !moving);
        // In the frame it lands the control has left its glass out already,
        // so the sheet draws it once more and hands it back for the next.
        if !back {
            ctx.take_glass(source.id);
        }
        let layer = ctx.layer(id, Order::Modal);
        if *open {
            let speed = s.center.y.velocity;
            self.grip(ctx, &mut s, open, layer, shape, area, 0.0, speed);
        }

        // The glass of the control turns into the sheet: its shape, corners,
        // material and press glow give way to those of the sheet.
        let corner = source.corner.blend(Corner::Radius(self.corner), smoothstep(0.0, 0.6, k), shape.size());
        let material = source.material.lerp(&ctx.theme.thick, k);
        let mut g = Glass::new(shape, corner, material);
        let mut a = ctx.prepare_glass(id, &mut g, false);
        a.darkness = lerp(source.darkness, a.darkness, k);
        g.darkness = Some(a.darkness);
        g.glow = source.glow.map(|(at, glow)| (at, glow * (1.0 - k)));
        let screen = ctx.screen;
        let mut p = ctx.painter(layer, area.expand(64.0));
        p.fill(past_window(area, screen), 0.0, Color::black(0.22 * k));
        p.glass(&g);
        let mut surface = a.surface();
        if self.opaque {
            // The glass of the button turns solid as soon as it has left
            // the button: in the second frame of the recording it is white.
            let solid = smoothstep(0.03, 0.25, k);
            let dark = ctx.theme.dark;
            ctx.painter(layer, area.expand(64.0)).fill(shape, corner, opaque_color(dark).alpha(solid));
            if solid > 0.5 {
                surface = Surface::Content { dark };
            }
        }

        // The content is laid out in place and shown at the scale of the
        // card, inside its rounded shape, coming into view as the card grows.
        let scale = shape.width() / rest.width().max(1.0);
        let (radius, power) = corner.resolve(shape.size());
        let inside = Corner::Exact { radius: (radius - Vec2::splat(1.0)).max(Vec2::ZERO), power };
        let mask = ctx.painter(layer, area).add_mask(shape.shrink(1.0), inside, false, Default::default());
        let show = smoothstep(0.02, 0.35, k);
        if show > 0.002 {
            let settled = *open && !moving && !dragging;
            ctx.paint_scaled(layer, rest.min, shape.min, scale, |ctx| {
                let mut p = ctx.painter(layer, rest);
                p.mask = mask;
                p.opacity = show;
                grip_bar_with(&mut p, rest, surface.tertiary_color());
                let inner = Rect { min: rest.min + vec2(24.0, 34.0), max: rest.max - vec2(24.0, 20.0) };
                let mut ui = Ui::new(ctx, layer, id, inner);
                ui.surface = surface;
                ui.clip = rest;
                ui.mask = mask;
                ui.opacity = show;
                ui.still = !(settled || (*open && k > 0.98));
                f(&mut ui);
            });
        }

        // The icon of the control grows with the card and fades as the
        // content takes its place, and comes back as the card lands.
        let fade = 1.0 - smoothstep(0.0, 0.3, k);
        if fade > 0.002 {
            let grow = (shape.width() / from.width().max(1.0)).min(2.2);
            let mut p = ctx.painter(layer, area);
            p.mask = mask;
            source.paint_icons(&mut p, shape, grow, surface.text_color().fade(fade));
        }
        // What is in the card is blurred while it forms and is sharp by half
        // way, as in the recording, and blurs again on the way back. Neither end is
        // blurred, so the icon is sharp in the first and last frame.
        let blur = BLUR_WHILE_FORMING * smoothstep(0.0, 0.12, k) * (1.0 - smoothstep(0.15, 0.5, k));
        forming_blur(&mut ctx.painter(layer, area), shape.shrink(1.0), inside, blur, 1.0);

        if back {
            // The control takes its glass back from the next frame on.
            s = State::default();
            ctx.request_repaint();
        }
        ctx.set(id, s);
        if *open && ctx.input.take_key(Key::Escape) {
            *open = false;
        }
    }
}

/// The small capsule at the top of a sheet that shows it can be dragged.
fn grip_bar(ctx: &mut Context, layer: usize, sheet: Rect, color: Color) {
    let mut p = ctx.painter(layer, sheet);
    grip_bar_with(&mut p, sheet, color);
}

fn grip_bar_with(p: &mut crate::paint::Painter, sheet: Rect, color: Color) {
    let at = Rect::from_center_size(vec2(sheet.center().x, sheet.min.y + 12.0), vec2(40.0, 5.0));
    p.fill(at, Corner::Capsule, color);
}

/// Panel that rises from the bottom edge and can be flicked away. A shorter
/// way to write a [`Sheet`] of `width` by `height`.
pub fn sheet(ctx: &mut Context, id: Id, open: &mut bool, width: f32, height: f32, f: impl FnOnce(&mut Ui)) {
    Sheet::with_id(id).size(width, height).show(ctx, open, f);
}
