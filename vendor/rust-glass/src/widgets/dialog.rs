//! Alerts, modal panels and confirmations.

use crate::accessibility::Role;
use crate::animation::{Spring, Tuning};
use crate::color::Color;
use crate::context::{Context, Cursor, Id, Order, Response, Sense};
use crate::geometry::{Rect, lerp, smoothstep, vec2};
use crate::input::Key;
use crate::material::{Corner, Glass};
use crate::text::{TextStyle, Weight};
use crate::ui::{Ui, Widget};
use crate::widgets::button::{Button, ButtonKind};
use crate::widgets::popup::{BLUR_WHILE_FORMING, PopupFrom, forming_blur, popup_from};
pub use crate::widgets::sheet::sheet;

/// Alert in the middle of the window. Returns the index of the clicked button.
///
/// List the buttons from the cancel button to the primary one. The alert lays
/// them out in the [`Theme::button_order`](crate::Theme::button_order) of the
/// platform, and the index always points into `buttons`. Enter presses the
/// primary button while no other has the keyboard focus, and Escape closes
/// the alert without an answer.
pub fn alert(
    ctx: &mut Context,
    id: Id,
    open: &mut bool,
    title: &str,
    message: &str,
    buttons: &[&str],
) -> Option<usize> {
    let mut out = None;
    let w = 300.0;
    modal(ctx, id, open, w, |ui| {
        ui.align = crate::ui::Align::Center;
        ui.subheading(title);
        let c = ui.surface.secondary_color();
        let st = TextStyle::new(ui.ctx.theme.body_size).align(crate::text::TextAlign::Center);
        ui.styled_text(message, st, c);
        ui.space(8.0);
        let n = buttons.len().max(1);
        let gap = 10.0;
        let bw = (ui.available_width() - gap * (n as f32 - 1.0)) / n as f32;
        ui.spacing = gap;
        ui.horizontal(|ui| {
            for i in ui.ctx.theme.button_order.layout(buttons.len()) {
                let kind = if i + 1 == n { ButtonKind::Prominent } else { ButtonKind::Glass };
                if ui.add(Button::new(buttons[i]).kind(kind).width(bw)).clicked {
                    out = Some(i);
                }
            }
        });
        let layer = ui.layer;
        if out.is_none()
            && !buttons.is_empty()
            && ui.ctx.holds_focus(layer)
            && !ui.ctx.has_focus()
            && ui.ctx.input.key_once(Key::Enter)
        {
            out = Some(buttons.len() - 1);
        }
    });
    if out.is_some() {
        *open = false;
    }
    out
}

/// Centered glass panel over a dimmed window.
pub fn modal(ctx: &mut Context, id: Id, open: &mut bool, width: f32, f: impl FnOnce(&mut Ui)) {
    #[derive(Clone, Copy, Default)]
    struct St {
        t: Spring,
        h: f32,
        init: bool,
    }
    let mut s: St = ctx.get(id);
    if !s.init {
        s.t = Spring::new(0.0);
        s.init = true;
    }
    let tune = if *open { Tuning::APPEAR } else { Tuning::LEAVE };
    if s.t.step(*open as u32 as f32, ctx.tuning(tune), ctx.dt) {
        ctx.request_repaint();
    }
    let t = s.t.value;
    if t < 0.004 && !*open {
        ctx.set(id, s);
        return;
    }
    let k = t.clamp(0.0, 1.0);
    let layer = ctx.layer(id, Order::Modal);
    let screen = ctx.screen;
    ctx.interact(id.with("dim"), screen, Rect::EVERYTHING, layer, Sense::Click);
    if *open {
        ctx.hold_focus(layer);
    }
    let h = s.h.max(80.0);
    let scale = lerp(1.16, 1.0, t);
    let r = Rect::from_center_size(screen.center(), vec2(width, h) * scale);
    let mut g = Glass::new(r, Corner::Radius(30.0), ctx.theme.thick).presence(k);
    g.material.blur *= 1.4;
    let a = ctx.prepare_glass(id, &mut g, false);
    let mut p = ctx.painter(layer, screen.expand(64.0));
    p.fill(screen.expand(64.0), 0.0, Color::black(0.28 * k));
    p.glass(&g);
    let inner = Rect::from_center_size(screen.center(), vec2(width, h)).shrink(20.0);
    let mut ui = Ui::new(ctx, layer, id, inner);
    ui.max_rect.max.y = 1.0e5;
    ui.opacity = smoothstep(0.35, 1.0, k);
    ui.surface = a.surface();
    ui.enabled = *open;
    f(&mut ui);
    let used = ui.used().height() + 40.0;
    // The content comes into focus as the panel forms, and the blur fades
    // out with the panel when it closes.
    let blur = BLUR_WHILE_FORMING * (1.0 - smoothstep(0.35, 1.0, k));
    forming_blur(&mut ctx.painter(layer, screen), r.shrink(2.0), Corner::Radius(28.0), blur, k);
    if (used - s.h).abs() > 0.5 {
        s.h = used;
        ctx.request_relayout();
    }
    ctx.set(id, s);
    if *open && ctx.input.take_key(Key::Escape) {
        *open = false;
    }
}

/// An action of a [`confirmation`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Action<'a> {
    /// The label of its button.
    pub label: &'a str,
    /// The action deletes or discards something; its label is red.
    pub destructive: bool,
}

impl<'a> Action<'a> {
    /// An action with `label`.
    pub const fn new(label: &'a str) -> Self {
        Self { label, destructive: false }
    }
    /// An action that deletes or discards something, with a red label.
    pub const fn destructive(label: &'a str) -> Self {
        Self { label, destructive: true }
    }
}

/// Width of a [`confirmation`], measured on the delete confirmation of iOS
/// 27 Photos.
const CONFIRMATION_WIDTH: f32 = 234.0;

/// Asks to confirm an action in a glass panel that grows out of the control
/// that asked for it, as the delete button of iOS 27 Photos does: the glass
/// of the control pinches into a drop that swells into the panel, with
/// `message` above a button for each of `actions`, and it flows back into
/// the control when it closes. Open it with
/// [`Context::set_popup`](crate::Context::set_popup) on `id`, and call it
/// every frame. Returns the index of the chosen action; a press outside or
/// Escape closes it without one.
///
/// ```
/// # use rust_glass::prelude::*;
/// # fn f(ctx: &mut Context, screen: Rect) {
/// let items = [BarItem::Icon(Icon::Share), BarItem::Icon(Icon::Trash)];
/// let bar = Toolbar::new("photo", &items).show(ctx, screen);
/// let id = Id::new("delete photo");
/// if bar.clicked == Some(1) {
///     ctx.set_popup(id, true);
/// }
/// if let Some(trash) = bar.source(1) {
///     let message = "This photo will be deleted from the library.";
///     if confirmation(ctx, id, trash, message, &[Action::destructive("Delete Photo")]) == Some(0) {
///         // Delete it.
///     }
/// }
/// # }
/// ```
pub fn confirmation(
    ctx: &mut Context,
    id: Id,
    from: impl Into<PopupFrom>,
    message: &str,
    actions: &[Action],
) -> Option<usize> {
    let mut out = None;
    popup_from(ctx, id, from.into(), CONFIRMATION_WIDTH, |ui| {
        ui.spacing = 8.0;
        let color = ui.surface.text_color();
        let style = TextStyle::new(ui.ctx.theme.body_size);
        ui.padded(vec2(14.0, 8.0), |ui| {
            ui.styled_text(message, style, color);
        });
        for (i, action) in actions.iter().enumerate() {
            if ui.add(ActionButton(action)).clicked() {
                out = Some(i);
            }
        }
    });
    if out.is_some() {
        ctx.set_popup(id, false);
    }
    out
}

/// One action of a [`confirmation`]: a capsule as wide as the panel with
/// its label in the middle, 45 points tall.
struct ActionButton<'a, 'b>(&'a Action<'b>);

impl Widget for ActionButton<'_, '_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let action = self.0;
        let width = ui.available_width();
        let st = TextStyle::new(ui.ctx.theme.body_size).weight(Weight::Semibold);
        let least = vec2(ui.text_min_width(action.label, &st) + 32.0, 45.0);
        let r = ui.allocate_response_min(vec2(width, 45.0), least, Sense::Click);
        ui.menu_row(r.id, r.rect, action.label, false);
        if let Some(n) = ui.access(r.id, Role::Button, r.rect) {
            n.label(action.label);
        }
        if r.hovered {
            ui.ctx.cursor = Cursor::Pointer;
        }
        let pressed = ui.ctx.animate_bool(r.id, r.held, Tuning::SNAP);
        let surface = ui.surface;
        let color = if action.destructive { Color::RED } else { surface.text_color() };
        let fill = surface.fill_color().lerp(surface.strong_fill_color(), pressed);
        let label = ui.layout_text(action.label, &st.truncate(r.rect.width() - 24.0));
        let mut p = ui.painter();
        p.fill(r.rect, Corner::Capsule, fill);
        p.text_centered(r.rect, &label, color, 1.0);
        ui.focus_ring(r.id, r.rect, Corner::Capsule);
        r
    }
}
