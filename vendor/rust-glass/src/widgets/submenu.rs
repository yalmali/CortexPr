//! Submenus, and what the rows of one menu share.
//!
//! Every kind of menu calls [`MenuHost::begin`] before it paints and
//! [`MenuHost::end`] after, so a submenu works the same in all of them.
//! Measured on the address bar menu of iOS 27 Safari at 60 fps.

use crate::animation::{Spring, Tuning};
use crate::context::{Context, Id, Order, Response, Sense};
use crate::geometry::{Rect, Vec2, lerp, smoothstep, vec2};
use crate::input::Key;
use crate::material::{Corner, Glass};
use crate::paint::{Feather, PaintMark};
use crate::ui::Ui;
use crate::widgets::menu::MenuItem;

/// How far a menu shrinks behind its open submenu: 250 to 243 points.
const RECEDE: f32 = 0.028;
/// How much of the ink of its rows is left behind an open submenu.
const DIMMED: f32 = 0.54;
/// Least distance from the end of a menu to that of its submenu.
const INSET: f32 = 12.0;
/// The submenu lifts out of its row, and settles back into it. Both follow
/// the footage within half a pixel at 3 pixels per point.
const LIFT: Tuning = Tuning::new(0.38, 0.9);
const SETTLE: Tuning = Tuning::new(0.40, 1.0);
/// Corner radius of a row and of a menu.
const ROW: f32 = 14.0;
const MENU: f32 = 22.0;
/// Room between the edge of a menu and its rows.
const PAD: f32 = 8.0;

/// What the rows of one menu share, kept by layer.
#[derive(Clone, Copy, Default)]
pub(crate) struct MenuHost {
    frame: u64,
    /// The menu at its full size, and the point it shrinks towards.
    rect: Rect,
    pivot: Vec2,
    open: bool,
    /// The submenu: whether it is open, how far it is up, and the area it
    /// covers with its own submenus.
    sub_open: bool,
    sub: f32,
    reach: Option<Rect>,
    /// Whether rows can have a check mark, in this frame and the one before.
    checks: bool,
    checked_before: bool,
}

impl MenuHost {
    fn key(layer: usize) -> Id {
        Id::new("menu host").with(layer)
    }

    fn of(ctx: &mut Context, layer: usize) -> Self {
        let mut h: Self = ctx.get(Self::key(layer));
        if h.frame != ctx.frame {
            let next = h.frame + 1 == ctx.frame;
            h = Self {
                frame: ctx.frame,
                checked_before: next && h.checks,
                checks: false,
                ..if next { h } else { Self::default() }
            };
        }
        h
    }

    /// Starts a frame of the menu `rect` in `layer`. It shrinks towards
    /// `pivot` while one of its submenus is open.
    pub(crate) fn begin(ctx: &mut Context, layer: usize, rect: Rect, pivot: Vec2, open: bool) -> PaintMark {
        let mut h = Self::of(ctx, layer);
        (h.rect, h.pivot, h.open) = (rect, pivot, open);
        ctx.set(Self::key(layer), h);
        ctx.paint.mark(layer)
    }

    /// Dims the rows of a menu behind an open submenu.
    pub(crate) fn prepare(ui: &mut Ui) {
        let h = Self::of(ui.ctx, ui.layer);
        ui.opacity *= lerp(1.0, DIMMED, h.sub);
        ui.separator_inset = 12.0;
    }

    /// Whether the menu in `layer` leaves the input to one of its submenus.
    pub(crate) fn covered(ctx: &mut Context, layer: usize) -> bool {
        let h = Self::of(ctx, layer);
        h.sub_open || h.sub > 0.5
    }

    /// Ends the frame, and returns the area its open submenus cover.
    pub(crate) fn end(ctx: &mut Context, layer: usize, mark: PaintMark) -> Option<Rect> {
        let h = Self::of(ctx, layer);
        let scale = 1.0 - RECEDE * h.sub;
        if scale < 1.0 {
            let p = h.pivot * ctx.pixels_per_point;
            ctx.paint.transform_since(mark, p, p, scale);
        }
        h.reach
    }

    /// Room for the check marks at the start of the rows of a menu in which
    /// at least one row can have one.
    pub(crate) fn check_column(ui: &mut Ui, checkable: bool) -> f32 {
        let mut h = Self::of(ui.ctx, ui.layer);
        h.checks |= checkable;
        if h.checks && !h.checked_before {
            ui.ctx.request_repaint();
        }
        ui.ctx.set(Self::key(ui.layer), h);
        if h.checks || h.checked_before { 14.0 } else { 0.0 }
    }
}

#[derive(Clone, Copy, Default)]
struct Submenu {
    frame: u64,
    open: bool,
    /// The panel shows in place of the row.
    lifted: bool,
    t: Spring,
    height: f32,
}

/// Whether the submenu of the row `id` shows in place of the row.
pub(crate) fn lifted(ctx: &mut Context, id: Id) -> bool {
    let s: Submenu = ctx.get(id.with("submenu"));
    s.lifted && s.frame + 1 >= ctx.frame
}

/// Shows the row `item`, and its submenu while it is open.
pub(crate) fn show(item: MenuItem<'_>, ui: &mut Ui, f: impl FnOnce(&mut Ui)) -> Response {
    let header = item.header();
    let opacity = ui.opacity;
    let r = ui.add(item);
    let live = ui.live();
    let ctx = &mut *ui.ctx;
    let key = r.id.with("submenu");
    let mut s: Submenu = ctx.get(key);
    if s.frame + 1 < ctx.frame {
        s = Submenu::default();
    }
    s.frame = ctx.frame;
    let mut host = MenuHost::of(ctx, ui.layer);
    let mut start = false;
    if live && !s.open && (r.clicked || ((r.focused || r.hovered) && ctx.input.take_key(Key::Right))) {
        s.open = true;
        start = !s.lifted;
        if start {
            s.t = Spring::new(0.0);
        }
    }
    s.open &= host.open;
    if !s.open && !s.lifted {
        ctx.set(key, s);
        return r;
    }
    // In the frame it opens the submenu only measures its rows, and it stands
    // in for the row from the next one on.
    s.lifted = true;
    let mut moving = start;
    if !start {
        let (goal, tuning) = if s.open { (1.0, LIFT) } else { (0.0, SETTLE) };
        moving = s.t.step(goal, ctx.tuning(tuning), ctx.dt);
    }
    if moving {
        ctx.request_repaint();
    }
    let t = s.t.value.max(0.0);
    let back_in_row = !s.open && !moving;

    // Its header opens where the row is, moved up as far as its end needs to
    // stay inside that of the menu.
    let menu = host.rect;
    let height = s.height.max(r.rect.height());
    let top = (r.rect.min.y - PAD).min(menu.max.y - INSET - height).max(menu.min.y + INSET);
    let full = Rect::from_min_size(vec2(menu.min.x, top), vec2(menu.width(), height))
        .clamp_inside(ctx.screen.shrink(PAD));
    let shape =
        Rect { min: r.rect.min + (full.min - r.rect.min) * t, max: r.rect.max + (full.max - r.rect.max) * t };
    // What is left of the opacity of the menu itself, without the dimming.
    let shown = (opacity / lerp(1.0, DIMMED, host.sub)).min(1.0);

    let layer = ctx.layer(key, Order::Popup);
    if start {
        ctx.raise_layer(layer);
    }
    if s.open {
        ctx.interact(key.with("block"), menu.union(shape), Rect::EVERYTHING, layer, Sense::Hover);
        ctx.hold_focus(layer);
    }
    let mark = MenuHost::begin(ctx, layer, full, vec2(host.pivot.x, full.max.y), s.open);
    let corner = Corner::Radius(lerp(ROW, MENU, t));
    let presence = if start { 0.0 } else { smoothstep(0.0, 0.15, t) * shown };
    let mut g = Glass::new(shape, corner, ctx.theme.thick).presence(presence);
    let a = ctx.prepare_glass(key, &mut g, false);
    let mut p = ctx.painter(layer, Rect::EVERYTHING);
    p.glass(&g);
    let clip = shape.shrink(1.0);
    let mask = p.add_mask(clip, corner, false, Feather::default());
    // The rows hang from the top of the panel, which uncovers them.
    let lead = PAD * t.min(1.0);
    let inner =
        Rect { min: vec2(r.rect.min.x, shape.min.y + lead), max: vec2(r.rect.max.x, full.max.y - PAD) };
    let mut panel = Ui::new(ctx, layer, key, inner);
    panel.max_rect.max.y = 1.0e5;
    panel.clip = clip;
    panel.mask = mask;
    panel.surface = a.surface();
    panel.spacing = 2.0;
    panel.opacity = if start { 0.0 } else { shown };
    MenuHost::prepare(&mut panel);
    let back = panel.add(header.turned(t));
    // On the way back the rows fade before the panel reaches its row.
    panel.opacity *= smoothstep(0.0, 0.3, t);
    panel.separator();
    f(&mut panel);
    let used = panel.used().height() + PAD * 2.0;
    // On its way it takes no input.
    if !s.open || t < 0.5 {
        ctx.interact(key.with("cover"), shape, Rect::EVERYTHING, layer, Sense::Hover);
    }
    let nested = MenuHost::end(ctx, layer, mark);
    if (used - s.height).abs() > 0.5 {
        s.height = used;
        ctx.request_repaint();
    }

    let reach = nested.map_or(full, |n| n.union(full));
    if s.open && !start {
        // A press on the menu behind it closes the submenu. One outside of
        // both closes the menu, and the submenu with it.
        let behind = ctx.pressed_outside(reach) && !ctx.pressed_outside(menu);
        if back.clicked || behind || ctx.input.take_key(Key::Escape) || ctx.input.take_key(Key::Left) {
            s.open = false;
            ctx.request_repaint();
        }
    }
    if back_in_row {
        s.lifted = false;
        ctx.request_repaint();
    }
    host.sub_open = s.open;
    host.sub = if s.lifted { t.min(1.0) } else { 0.0 };
    host.reach = s.lifted.then_some(reach);
    // The rows since then may have noted their check marks.
    ctx.set(MenuHost::key(ui.layer), host);
    ctx.set(key, s);
    r
}
