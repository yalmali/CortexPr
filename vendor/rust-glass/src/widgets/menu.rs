//! Menus, menu buttons, combo boxes and context menus.

use crate::accessibility::Role;
use crate::animation::Tuning;
use crate::color::Color;
use crate::context::{Context, Cursor, Order, Response, Sense};
use crate::geometry::{Rect, Vec2, lerp, vec2, within};
use crate::icon::Icon;
use crate::input::Key;
use crate::material::{Corner, Glass};
use crate::paint::{Feather, Painter};
use crate::text::{TextStyle, Weight};
use crate::ui::{Ui, Widget};
use crate::widgets::popup::{
    PopupFrom, popup_cover, popup_from, popup_presence, popup_progress, popup_shown,
};
use crate::widgets::press::PressEffect;
use crate::widgets::submenu::{self, MenuHost};

/// Row inside a menu.
pub struct MenuItem<'a> {
    label: &'a str,
    icon: Option<Icon>,
    shortcut: &'a str,
    checked: Option<bool>,
    destructive: bool,
    chevron: bool,
    /// How far the submenu of the row is open, for the row at its top.
    turn: Option<f32>,
}

impl<'a> MenuItem<'a> {
    /// Creates a menu item.
    pub fn new(label: &'a str) -> Self {
        Self {
            label,
            icon: None,
            shortcut: "",
            checked: None,
            destructive: false,
            chevron: false,
            turn: None,
        }
    }
    /// Shows a chevron at the end, for an item that leads to more choices,
    /// as Add To and Adjust Info do in the menus of iOS 27 Photos.
    pub fn chevron(mut self) -> Self {
        self.chevron = true;
        self
    }
    /// Shows `icon` before the label.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
    /// Shows a keyboard shortcut at the end, such as `Ctrl N`. It is only a label.
    pub fn shortcut(mut self, shortcut: &'a str) -> Self {
        self.shortcut = shortcut;
        self
    }
    /// Shows a check mark at the start of the row when `checked`. All rows of
    /// a menu leave room for it once one of them can have it.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }
    /// Shows the item in red, for actions that delete something.
    pub fn destructive(mut self) -> Self {
        self.destructive = true;
        self
    }
    /// Shows the row, which opens a submenu with the items drawn by `f`. The
    /// row lifts into a panel of its own, and the menu steps back behind it.
    /// A click on its header, on the menu behind it, or Escape goes back.
    ///
    /// ```
    /// # use rust_glass::prelude::*;
    /// # fn items(ui: &mut Ui) {
    /// MenuItem::new("Move to").icon(Icon::Folder).submenu(ui, |ui| {
    ///     ui.add(MenuItem::new("Archive"));
    ///     ui.add(MenuItem::new("Drafts"));
    /// });
    /// # }
    /// ```
    pub fn submenu(self, ui: &mut Ui, f: impl FnOnce(&mut Ui)) -> Response {
        submenu::show(self.chevron(), ui, f)
    }
    /// The same row for the top of its submenu.
    pub(crate) fn header(&self) -> Self {
        Self { turn: Some(0.0), chevron: true, ..*self }
    }
    pub(crate) fn turned(self, turn: f32) -> Self {
        Self { turn: Some(turn), ..self }
    }
}

impl Widget for MenuItem<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let w = ui.available_width();
        // The label, its shortcut and the room around them.
        let st = TextStyle::new(ui.ctx.theme.body_size).weight(Weight::Medium);
        let label = ui.text_min_width(self.label, &st);
        let shortcut = ui.text_min_width(self.shortcut, &TextStyle::new(ui.ctx.theme.caption_size));
        let least = vec2(label + shortcut + 64.0, 36.0);
        let mut r = ui.allocate_response_min(vec2(w, 36.0), least, Sense::Click);
        let column = match self.turn {
            Some(_) => 0.0,
            None => MenuHost::check_column(ui, self.checked.is_some()),
        };
        let checked = self.checked == Some(true);
        ui.menu_row(r.id, r.rect, self.label, checked);
        if let Some(n) = ui.access(r.id, Role::MenuItem, r.rect) {
            n.label(self.label);
            if checked {
                n.selected(true);
            }
        }
        // Press on the menu button, slide, release on an item.
        if ui.live()
            && !MenuHost::covered(ui.ctx, ui.layer)
            && r.rect.contains(ui.ctx.pointer_or(vec2(-1.0, -1.0)))
            && ui.ctx.input.released
            && ui.ctx.input.press_origin != ui.ctx.pointer_or(Vec2::ZERO)
            && ui.opacity > 0.6
            && (ui.ctx.input.press_origin - ui.ctx.pointer_or(Vec2::ZERO)).length() > 12.0
        {
            r.clicked = true;
        }
        let h = ui.ctx.animate_bool(r.id, r.hovered, Tuning::SNAP);
        // While its submenu is open, the row shows at the top of that.
        if self.chevron && self.turn.is_none() && submenu::lifted(ui.ctx, r.id) {
            return r;
        }
        let s = ui.layout_text(self.shortcut, &TextStyle::new(ui.ctx.theme.caption_size));
        // The label ends where what follows it begins.
        let lead = if self.icon.is_some() { 42.0 } else { 12.0 } + column;
        let marks = if self.chevron { 22.0 } else { 0.0 };
        let gap = if s.size.x > 0.0 { 12.0 } else { 0.0 };
        let st = st.truncate(r.rect.width() - lead - marks - s.size.x - gap - 12.0);
        let l = ui.layout_text(self.label, &st);
        let turn = self.turn.unwrap_or(0.0).clamp(0.0, 1.0);
        let bold = (turn > 0.0).then(|| ui.layout_text(self.label, &st.weight(Weight::Bold)));
        let c = if self.destructive { Color::RED } else { ui.surface.text_color() };
        let (fill, sec) = (ui.surface.fill_color(), ui.surface.secondary_color());
        if r.hovered {
            ui.ctx.cursor = Cursor::Pointer;
        }
        let mut p = ui.painter();
        p.fill(r.rect, 14.0, fill.fade(h));
        let cy = r.rect.center().y;
        if checked {
            p.icon_with_stroke(vec2(r.rect.min.x + 10.0, cy), 14.0, Icon::Check, c, MARKS);
        }
        let mut x = r.rect.min.x + 12.0 + column;
        if let Some(i) = self.icon {
            p.icon(vec2(x + 9.0, cy), 18.0, i, c);
            x += 30.0;
        }
        // The label turns bold as its submenu opens.
        let heavy = crate::geometry::smoothstep(0.30, 0.42, turn);
        p.text(vec2(x, cy - l.size.y * 0.5), &l, c.fade(1.0 - heavy));
        if let Some(b) = bold {
            p.text(vec2(x, cy - b.size.y * 0.5), &b, c.fade(heavy));
        }
        let mut rx = r.rect.max.x - 12.0;
        if self.chevron {
            chevron(&mut p, vec2(rx - 6.0, cy), 14.0, turn, c);
            rx -= 22.0;
        }
        p.text(vec2(rx - s.size.x, cy - s.size.y * 0.5), &s, sec);
        ui.focus_ring(r.id, r.rect, 14.0);
        r
    }
}

/// Width of the lines of check marks and chevrons, which are bolder than the
/// icons of the rows.
const MARKS: f32 = 2.1;

/// The chevron of a row, `turn` of the way from right to down.
fn chevron(p: &mut Painter, center: Vec2, size: f32, turn: f32, color: Color) {
    match turn {
        t if t <= 0.0 => p.icon_with_stroke(center, size, Icon::ChevronRight, color, MARKS),
        t if t >= 1.0 => p.icon_with_stroke(center, size, Icon::ChevronDown, color, MARKS),
        _ => {
            let unit = size / 24.0;
            let (sin, cos) = (turn * std::f32::consts::FRAC_PI_2).sin_cos();
            let at = |x: f32, y: f32| center + vec2(x * cos - y * sin, x * sin + y * cos) * unit;
            let (a, tip, b) = (at(-3.5, -7.0), at(3.5, 0.0), at(-3.5, 7.0));
            p.line(a, tip, MARKS * unit, color);
            p.line(tip, b, MARKS * unit, color);
        }
    }
}

/// A button that opens a menu. Its glass grows into the menu, and the menu
/// flows back into the button when it closes.
pub struct MenuButton<'a> {
    label: &'a str,
    icon: Option<Icon>,
    chevron: bool,
    width: f32,
    min_width: f32,
}

impl<'a> MenuButton<'a> {
    /// Creates a menu button. Leave `label` empty for an icon only button.
    pub fn new(label: &'a str) -> Self {
        Self { label, icon: None, chevron: false, width: 230.0, min_width: 0.0 }
    }
    /// Shows `icon` before the label.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
    /// Shows an up and down chevron at the end, as on a combo box.
    pub fn chevron(mut self) -> Self {
        self.chevron = true;
        self
    }
    /// Sets the width of the menu. The default is 230.
    pub fn menu_width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }
    /// Makes the button at least `width` points wide. Its label then starts
    /// at the left.
    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }

    /// Shows the button, and the menu items drawn by `f` while it is open.
    /// Close the menu with [`Context::set_popup`](crate::Context::set_popup)
    /// on the returned id when an item is clicked.
    pub fn show(self, ui: &mut Ui, f: impl FnOnce(&mut Ui)) -> Response {
        let st = TextStyle::new(ui.ctx.theme.body_size).weight(Weight::Semibold);
        let l = ui.layout_text(self.label, &st);
        let h = ui.ctx.theme.control_height;
        let has_text = !self.label.is_empty();
        let iw = if self.icon.is_some() { 17.0 } else { 0.0 };
        let gap = if has_text && self.icon.is_some() { 7.0 } else { 0.0 };
        let cw = if self.chevron { 18.0 } else { 0.0 };
        let w = if has_text { (l.size.x + iw + gap + cw + 30.0).max(self.min_width) } else { h };
        let r = ui.allocate_response(vec2(w, h), Sense::Click);
        // Given less than it asked for, the label ends in an ellipsis.
        let l = match r.rect.width() - (w - l.size.x) {
            room if has_text && r.rect.width() + 1.0 < w => ui.layout_text(self.label, &st.truncate(room)),
            _ => l,
        };
        ui.focusable(r.id);
        if r.hovered {
            ui.ctx.cursor = Cursor::Pointer;
        }
        // The arrow keys open it too, as on a pop-up button of macOS.
        let arrow = r.focused && {
            let input = &mut ui.ctx.input;
            input.take_key(Key::Down) | input.take_key(Key::Up)
        };
        if (r.clicked || arrow) && !ui.ctx.popup_open(r.id) {
            ui.ctx.set_popup(r.id, true);
        }
        let open = ui.ctx.popup_open(r.id);
        let role = if self.chevron { Role::ComboBox } else { Role::Button };
        if let Some(n) = ui.access(r.id, role, r.rect) {
            n.label(if has_text { self.label } else { self.icon.map_or("Menu", Icon::name) }).expanded(open);
        }
        let t = popup_progress(ui.ctx, r.id);
        let shown = popup_shown(ui.ctx, r.id);
        let gel = PressEffect::update(ui.ctx, &r, 1.0);
        let fade = 1.0 - popup_presence(t);
        let mut s = ui.surface;
        // The glass of the button becomes the menu: while the menu is shown
        // the popup draws it, starting from the shape and look of the button.
        // A button drawn as a fill on glass is lifted into the glass of the
        // menu as it sets off, and comes back as the menu lands.
        let from = if ui.surface.is_glass() {
            let c = s.fill_color();
            let lifted = 1.0 - popup_cover(ui.ctx, r.id);
            ui.painter().fill(gel.rect, Corner::Capsule, c.fade(lifted * (1.0 + 0.5 * gel.hover)));
            PopupFrom::Fill { rect: gel.rect, corner: Corner::Capsule }
        } else {
            let mut g = Glass::new(gel.rect, Corner::Capsule, ui.ctx.theme.regular);
            let a = ui.ctx.prepare_glass(r.id, &mut g, true);
            s = a.surface();
            gel.apply(&mut g);
            if !shown {
                ui.painter().glass(&g);
            }
            PopupFrom::Glass {
                rect: gel.rect,
                corner: Corner::Capsule,
                material: g.material,
                darkness: a.darkness,
                glow: g.glow,
            }
        };
        ui.focus_ring(r.id, gel.rect, Corner::Capsule);
        let width = self.width.max(gel.rect.width());
        // A menu from a control draws its content once a frame.
        let mut f = Some(f);
        popup_from(ui.ctx, r.id, from, width, |ui| {
            if let Some(f) = f.take() {
                f(ui);
            }
        });

        // The label sits on the glass. While the menu has the glass, the
        // label is drawn on top of it, so it stays sharp as the menu flows
        // back into the button, as on iOS.
        let c = s.text_color().fade(fade);
        let content = l.size.x + iw + gap + cw;
        let k = gel.scale;
        let mut x = if self.min_width > 0.0 && has_text {
            gel.rect.min.x + 15.0
        } else {
            gel.rect.center().x - content * k * 0.5
        };
        let cy = gel.rect.center().y;
        let sec = s.secondary_color().fade(fade);
        let mut p = if shown {
            let (clip, mask, opacity) = (ui.clip, ui.mask, ui.opacity);
            let layer = ui.ctx.layer(r.id.with("popup"), Order::Popup);
            let mut p = ui.ctx.painter(layer, clip);
            p.mask = mask;
            p.opacity = opacity;
            p
        } else {
            ui.painter()
        };
        if let Some(i) = self.icon {
            p.icon(vec2(x + iw * k * 0.5, cy), 17.0 * k, i, c);
            x += (iw + gap) * k;
        }
        if has_text {
            p.text_centered(Rect::from_center_size(vec2(x + l.size.x * k * 0.5, cy), l.size), &l, c, k);
        }
        if self.chevron {
            p.icon(vec2(gel.rect.max.x - 18.0, cy), 15.0, Icon::ChevronsUpDown, sec);
        }
        r
    }
}

/// A button that shows the selected option and opens a menu of all options.
pub struct ComboBox<'a> {
    selected: &'a mut usize,
    options: &'a [&'a str],
    width: f32,
}

impl<'a> ComboBox<'a> {
    /// Creates a combo box that sets `selected` to the index of the chosen
    /// option.
    pub fn new(selected: &'a mut usize, options: &'a [&'a str]) -> Self {
        Self { selected, options, width: 180.0 }
    }
    /// Sets the width of the button and its menu. The default is 180.
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// Shows the combo box. Returns `true` when the selection changed.
    pub fn show(self, ui: &mut Ui) -> bool {
        let now = (*self.selected).min(self.options.len().saturating_sub(1));
        let label = self.options.get(now).copied().unwrap_or("");
        let mut pick = None;
        let r =
            MenuButton::new(label).chevron().min_width(self.width).menu_width(self.width).show(ui, |ui| {
                for (i, o) in self.options.iter().enumerate() {
                    if ui.add(MenuItem::new(o).checked(i == now)).clicked {
                        pick = Some(i);
                    }
                }
            });
        if let Some(i) = pick {
            ui.ctx.set_popup(r.id, false);
            *self.selected = i;
            return i != now;
        }
        false
    }
}

/// Menu on secondary click. It grows out of a small drop at the pointer and
/// shrinks back into it when it closes. A secondary click elsewhere on the
/// target while it is open closes it there and opens a new one at the new
/// place, so `f` may run twice in a frame while the old one leaves.
pub fn context_menu(ctx: &mut Context, target: &Response, width: f32, f: impl FnMut(&mut Ui)) {
    let id = target.id.with("ctx");
    if target.secondary_clicked {
        let p = ctx.pointer_or(target.rect.center());
        ctx.set(id, p);
        ctx.set_popup(id, true);
    }
    let at: Vec2 = ctx.get(id);
    popup_from(ctx, id, PopupFrom::Point(at), width, f);
}

/// How a context menu with a preview moves, measured on the Favorites album
/// of iOS 27 Photos at 120 fps: the preview reaches its place in about 9
/// frames, overshoots by under 2 percent at about 0.2 seconds and settles by
/// 0.37, which is a spring of 0.245 seconds at 0.79 damping.
const PREVIEW_SPRING: Tuning = Tuning::new(0.245, 0.79);
/// On the way back the preview drops into its place without overshoot.
const PREVIEW_BACK: Tuning = Tuning::new(0.24, 1.0);
/// Space between the preview and its menu, and around the two in the window.
const PREVIEW_GAP: f32 = 17.0;
const PREVIEW_MARGIN: f32 = 16.0;
/// Corners of the preview.
const PREVIEW_CORNER: f32 = 23.0;
/// How much the window behind is dimmed in the light and in the dark
/// appearance, in Photos and in Safari alike. It stays sharp.
const DIM: (f32, f32) = (0.23, 0.52);
/// The menu grows out of the corner of the preview it hangs from, from this
/// part of its size, as it fades in.
const MENU_FROM: f32 = 0.4;
/// A lifted control, measured on the address bar of iOS 27 Safari at 60 fps:
/// how much larger it gets, and how much its content blurs halfway.
const LIFT: f32 = 1.12;
const LIFT_BLUR: f32 = 3.0;
/// Its menu starts this much of its height tall, inside the control by this
/// many points.
const LIFT_MENU: f32 = 0.07;
const LIFT_INSIDE: f32 = 28.0;

/// Draws the preview of a [`ContextMenu`] into the rectangle it has.
type DrawPreview<'a> = Box<dyn FnMut(&mut Painter, Rect) + 'a>;

/// A context menu with a preview of what it acts on, as iOS 27 shows for a
/// long press on a photo: the target lifts out of the page into a larger
/// preview, the window behind dims, and the menu grows in below it
/// from its corner. When the menu closes, the preview drops back into the
/// target.
///
/// With [`ContextMenu::lift`] the target itself rises out of the page
/// instead, as the address bar of iOS 27 Safari does, and the menu grows out
/// of it.
///
/// The target leaves itself out while [`ContextMenu::shown`] is `true`, since
/// the preview takes its place.
///
/// ```
/// # use rust_glass::prelude::*;
/// # fn f(ui: &mut Ui, photo: ImageId) {
/// let r = ui.allocate_response(vec2(120.0, 120.0), Sense::Click);
/// if !ContextMenu::shown(ui.ctx, &r) {
///     ui.painter().image(r.rect, 0.0, photo, rect(0.0, 0.0, 1.0, 1.0), Color::WHITE);
/// }
/// ContextMenu::new(&r)
///     .preview(vec2(180.0, 390.0), |p, at| p.image(at, 23.0, photo, rect(0.0, 0.0, 1.0, 1.0), Color::WHITE))
///     .show(ui.ctx, |ui| {
///         ui.add(MenuItem::new("Share").icon(Icon::Share));
///     });
/// # }
/// ```
pub struct ContextMenu<'a> {
    target: &'a Response,
    width: f32,
    preview: Option<(Stage, DrawPreview<'a>)>,
}

/// How a context menu shows its target while it is open.
#[derive(Clone, Copy)]
enum Stage {
    /// As a preview of this size.
    Preview(Vec2),
    /// As it is, a little larger.
    Lift,
}

/// A context menu with a preview, kept from frame to frame.
#[derive(Clone, Copy, Default)]
struct PreviewState {
    live: bool,
    born: u64,
    /// The last frame that drew it, and whether it was open there.
    seen: (u64, bool),
    center: crate::animation::Spring2d,
    width: crate::animation::Spring,
    height: crate::animation::Spring,
    /// The size of the menu, measured in the frame before.
    menu: Vec2,
}

impl<'a> ContextMenu<'a> {
    /// A context menu for the widget that returned `target`, 250 points wide.
    pub fn new(target: &'a Response) -> Self {
        Self { target, width: 250.0, preview: None }
    }

    /// Sets the width of the menu. The default is 250.
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// Shows a preview `size` points large above the menu, drawn by `draw`
    /// into the rectangle it has in each frame. It grows out of the target
    /// and shrinks to fit the window.
    pub fn preview(mut self, size: Vec2, draw: impl FnMut(&mut Painter, Rect) + 'a) -> Self {
        self.preview = Some((Stage::Preview(size), Box::new(draw)));
        self
    }

    /// Lifts the target itself above the dimmed window, a little larger, with
    /// the menu centered below it, or above it where there is no room below.
    /// `draw` draws the target at the rectangle it is given, glass included,
    /// and the menu scales it.
    ///
    /// ```
    /// # use rust_glass::prelude::*;
    /// # fn f(ui: &mut Ui) {
    /// let r = ui.allocate_response(vec2(220.0, 48.0), Sense::Click);
    /// let glass = Glass::new(r.rect, Corner::Capsule, ui.ctx.theme.regular);
    /// if !ContextMenu::shown(ui.ctx, &r) {
    ///     ui.painter().glass(&glass);
    /// }
    /// ContextMenu::new(&r).lift(|p, _| p.glass(&glass)).show(ui.ctx, |ui| {
    ///     ui.add(MenuItem::new("Copy").icon(Icon::Copy));
    /// });
    /// # }
    /// ```
    pub fn lift(mut self, draw: impl FnMut(&mut Painter, Rect) + 'a) -> Self {
        self.preview = Some((Stage::Lift, Box::new(draw)));
        self
    }

    /// Returns `true` while the preview of the menu for `target` is shown,
    /// on its way out or back included. Leave the target out meanwhile.
    pub fn shown(ctx: &mut Context, target: &Response) -> bool {
        ctx.try_get::<PreviewState>(target.id.with("ctx preview"))
            .is_some_and(|s| s.live && s.seen.0 + 1 >= ctx.frame)
    }

    /// Closes the menu for `target`, as when one of its items was chosen.
    pub fn close(ctx: &mut Context, target: &Response) {
        ctx.set_popup(target.id.with("ctx preview"), false);
        ctx.set_popup(target.id.with("ctx"), false);
    }

    /// Opens the menu on a secondary click or a long press of the target, and
    /// draws it with the items of `f` while it is open or on its way.
    pub fn show(self, ctx: &mut Context, f: impl FnMut(&mut Ui)) {
        let Some((stage, draw)) = self.preview else {
            context_menu(ctx, self.target, self.width, f);
            return;
        };
        preview_menu(ctx, self.target, self.width, stage, draw, f);
    }
}

/// Where the preview and its menu go: the preview fitted into the window
/// with room for the menu below it, next to the target where they fit, and
/// the menu under the preview on the same side as the target.
fn preview_layout(screen: Rect, target: Rect, size: Vec2, menu: Vec2) -> (Rect, Rect) {
    let room = screen.shrink(PREVIEW_MARGIN);
    let fit = (room.width() / size.x.max(1.0))
        .min((room.height() - PREVIEW_GAP - menu.y).max(40.0) / size.y.max(1.0))
        .min(1.0);
    let preview = size * fit;
    let total = preview.y + PREVIEW_GAP + menu.y;
    let top = (target.center().y - preview.y * 0.5).min(room.max.y - total).max(room.min.y);
    let left_side = target.center().x <= screen.center().x;
    let (px, mx) = if left_side {
        let x = within(target.min.x, room.min.x, room.max.x - preview.x.max(menu.x));
        (x, x)
    } else {
        let right = within(target.max.x, room.min.x + preview.x.max(menu.x), room.max.x);
        (right - preview.x, right - menu.x)
    };
    let p = Rect::from_min_size(vec2(px, top), preview);
    let m = Rect::from_min_size(vec2(mx, p.max.y + PREVIEW_GAP), menu);
    (p, m)
}

/// Where a lifted target and its menu go: the target a little larger where it
/// is, inside the margin of the window, and the menu centered below it, or
/// above it where only that has room.
fn lift_layout(screen: Rect, target: Rect, menu: Vec2) -> (Rect, Rect) {
    let room = screen.shrink(PREVIEW_MARGIN);
    let size = target.size() * LIFT;
    let y = within(target.center().y, room.min.y + size.y * 0.5, room.max.y - size.y * 0.5);
    let mut lifted = Rect::from_center_size(vec2(target.center().x, y), size);
    let need = PREVIEW_GAP + menu.y;
    let (over, under) = (lifted.min.y - room.min.y, room.max.y - lifted.max.y);
    let above = under < need && over > under;
    // Where neither side has room, the target gives way.
    let missing = (need - if above { over } else { under }).max(0.0);
    lifted = lifted.translate(vec2(0.0, if above { missing } else { -missing }));
    let x = within(target.center().x - menu.x * 0.5, room.min.x, room.max.x - menu.x);
    let y = if above { lifted.min.y - need } else { lifted.max.y + PREVIEW_GAP };
    (lifted, Rect::from_min_size(vec2(x, y), menu))
}

fn preview_menu(
    ctx: &mut Context,
    target: &Response,
    width: f32,
    stage: Stage,
    mut draw: DrawPreview<'_>,
    mut f: impl FnMut(&mut Ui),
) {
    let id = target.id.with("ctx preview");
    let mut s: PreviewState = ctx.get(id);
    if s.live && ctx.popup_left(id, s.seen) {
        s = PreviewState { menu: s.menu, ..PreviewState::default() };
        ctx.set(id, s);
    }
    if target.secondary_clicked && !s.live {
        let r = target.rect;
        s = PreviewState {
            live: true,
            born: ctx.frame,
            seen: (ctx.frame, true),
            center: crate::animation::Spring2d::new(r.center()),
            width: crate::animation::Spring::new(r.width()),
            height: crate::animation::Spring::new(r.height()),
            menu: if s.menu == Vec2::ZERO { vec2(width, 200.0) } else { s.menu },
        };
        ctx.set_popup(id, true);
    }
    if !s.live {
        return;
    }
    let open = ctx.popup_open(id);
    s.seen = (ctx.frame, open);
    let screen = ctx.screen;
    let lift = matches!(stage, Stage::Lift);
    let (place, menu_rest) = match stage {
        Stage::Preview(size) => preview_layout(screen, target.rect, size, s.menu),
        Stage::Lift => lift_layout(screen, target.rect, s.menu),
    };
    // In the frame it opens the menu only measures its items.
    let measuring = ctx.frame == s.born;
    let goal = if open { place } else { target.rect };
    let tune = ctx.tuning(if open { PREVIEW_SPRING } else { PREVIEW_BACK });
    let dt = ctx.dt;
    let mut moving = measuring;
    if !measuring {
        moving |= s.center.step(goal.center(), tune, dt);
        moving |= s.width.step(goal.width(), tune, dt);
        moving |= s.height.step(goal.height(), tune, dt);
    }
    let shape =
        Rect::from_center_size(s.center.value(), vec2(s.width.value, s.height.value).max(Vec2::splat(1.0)));
    let k = ((shape.width() - target.rect.width()) / (place.width() - target.rect.width()).max(1.0))
        .clamp(0.0, 1.2);
    let home = (shape.min - target.rect.min).abs().max((shape.max - target.rect.max).abs());
    if !open && (home.x.max(home.y) < 0.5 || !moving) {
        // Back in place: the target draws itself again from the next frame.
        // It left itself out of this one, so the preview stands in for it.
        let layer = ctx.layer(id, Order::Popup);
        draw(&mut ctx.painter(layer, Rect::EVERYTHING), target.rect);
        s.live = false;
        ctx.set(id, s);
        ctx.request_repaint();
        return;
    }
    if moving {
        ctx.request_repaint();
    }
    let layer = ctx.layer(id, Order::Popup);
    let t = k.min(1.0);
    // Nothing behind the menu takes input while it is shown.
    ctx.interact(id.with("block"), screen, Rect::EVERYTHING, layer, Sense::Hover);
    if open {
        ctx.hold_focus(layer);
    }

    // The window behind dims.
    let dim = if ctx.theme.dark { DIM.1 } else { DIM.0 };
    ctx.painter(layer, Rect::EVERYTHING).fill(screen.expand(64.0), 0.0, Color::black(dim * t));
    if !measuring && !lift {
        let mut p = ctx.painter(layer, Rect::EVERYTHING);
        // The preview, rounded as it lifts.
        let corner = Corner::Radius(PREVIEW_CORNER * t);
        let mask = p.add_mask(shape, corner, false, Feather::default());
        p.with_mask(mask, |p| draw(p, shape));
    }
    if lift {
        let (rest, grown) = (target.rect, shape.width() / target.rect.width().max(1.0));
        ctx.paint_scaled(layer, rest.center(), shape.center(), grown, |ctx| {
            draw(&mut ctx.painter(layer, Rect::EVERYTHING), rest);
        });
        // Its content softens on the way, inside the edge of its glass.
        let soft = LIFT_BLUR * 4.0 * t * (1.0 - t);
        ctx.painter(layer, Rect::EVERYTHING).blur(shape.shrink(3.0), Corner::Capsule, soft);
    }

    // The menu of a preview hangs from its corner on the side of the target,
    // that of a lifted target from the middle of the edge it is next to. It
    // grows from there as it fades in.
    let scale = lerp(MENU_FROM, 1.0, if lift { k } else { t });
    let above = menu_rest.max.y < place.min.y;
    let (anchor, hang) = if lift {
        // It starts inside the target and leaves it early on.
        let gap = PREVIEW_GAP - (PREVIEW_GAP + LIFT_INSIDE) * (1.0 - t).powi(3);
        let x = lerp(target.rect.center().x, menu_rest.center().x, t);
        if above {
            (vec2(menu_rest.center().x, menu_rest.max.y), vec2(x, shape.min.y - gap))
        } else {
            (vec2(menu_rest.center().x, menu_rest.min.y), vec2(x, shape.max.y + gap))
        }
    } else if menu_rest.min.x <= place.min.x + 0.5 {
        (menu_rest.min, vec2(shape.min.x, shape.max.y + PREVIEW_GAP * t))
    } else {
        (vec2(menu_rest.max.x, menu_rest.min.y), vec2(shape.max.x, shape.max.y + PREVIEW_GAP * t))
    };
    // The glass over a lifted target is short at first and shows the top of
    // the menu, which moves up as it gets taller.
    let mut pane = menu_rest;
    if lift && !measuring {
        let tall = menu_rest.height() * (lerp(LIFT_MENU, 1.0, k) / scale).min(1.0);
        if above {
            pane.min.y = pane.max.y - tall;
        } else {
            pane.max.y = pane.min.y + tall;
        }
    }
    let show = crate::geometry::smoothstep(0.0, 0.4, t);
    let settled = open && t > 0.98;
    let mut used = s.menu;
    // It steps back behind a submenu towards what it hangs from.
    let pivot = vec2(menu_rest.center().x, if above { menu_rest.max.y } else { menu_rest.min.y });
    let host = MenuHost::begin(ctx, layer, menu_rest, pivot, open);
    let mut reach = None;
    ctx.paint_scaled(layer, anchor, hang, scale, |ctx| {
        let mut g = Glass::new(pane, Corner::Radius(25.0), ctx.theme.thick).presence(if measuring {
            0.0
        } else {
            show
        });
        let a = ctx.prepare_glass(id.with("menu"), &mut g, false);
        ctx.painter(layer, Rect::EVERYTHING).glass(&g);
        let inner = Rect { min: pane.min + vec2(8.0, 8.0), max: menu_rest.max - vec2(8.0, 8.0) };
        let mut ui = Ui::new(ctx, layer, id.with("items"), inner);
        if pane != menu_rest {
            ui.clip = pane;
        }
        ui.max_rect.max.y = 1.0e5;
        ui.surface = a.surface();
        ui.spacing = 2.0;
        // The rows come in more slowly than the glass.
        ui.opacity = if measuring { 0.0 } else { t * t };
        ui.still = !settled;
        MenuHost::prepare(&mut ui);
        f(&mut ui);
        used = vec2(width, ui.used().height() + 16.0);
        reach = MenuHost::end(ctx, layer, host);
    });
    let menu_area = reach.map_or(menu_rest, |r| r.union(menu_rest));
    if (used - s.menu).length() > 0.5 {
        s.menu = used;
        ctx.request_repaint();
    }
    // A press outside the menu, or Escape, closes it; so does an item that
    // asks to, with `ctx.set_popup`.
    if open && settled && (ctx.pressed_outside(menu_area) || ctx.input.take_key(Key::Escape)) {
        ctx.set_popup(id, false);
    }
    ctx.set(id, s);
}

/// A row of icon buttons with captions at the top of a menu, for the actions
/// used most, as the menus of iOS 27 Photos show Copy, Duplicate and Hide.
/// Measured there: 66 points tall below the padding of the menu, the icon 18
/// points from the top and the caption 31 points below it.
pub struct MenuPalette<'a> {
    items: &'a [(Icon, &'a str)],
}

impl<'a> MenuPalette<'a> {
    /// Creates a row of `items`, each an icon and its caption.
    pub fn new(items: &'a [(Icon, &'a str)]) -> Self {
        Self { items }
    }

    /// Shows the row across the menu and returns the index of the item
    /// clicked this frame.
    pub fn show(self, ui: &mut Ui) -> Option<usize> {
        let n = self.items.len().max(1);
        let width = ui.available_width();
        let row = ui.allocate(vec2(width, 66.0));
        let cell = row.width() / n as f32;
        let mut picked = None;
        let st = TextStyle::new(ui.ctx.theme.caption_size).weight(Weight::Semibold);
        for (i, (icon, caption)) in self.items.iter().enumerate() {
            let r =
                Rect::from_min_size(vec2(row.min.x + cell * i as f32, row.min.y), vec2(cell, row.height()));
            let id = ui.make_id(("palette", i));
            let resp = ui.interact(id, r, Sense::Click);
            ui.menu_row(id, r, caption, false);
            if let Some(n) = ui.access(id, Role::MenuItem, r) {
                n.label(*caption);
            }
            if resp.hovered() {
                ui.ctx.cursor = Cursor::Pointer;
            }
            if resp.clicked() {
                picked = Some(i);
            }
            let h = ui.ctx.animate_bool(id, resp.hovered() || resp.held, Tuning::SNAP);
            let (fill, color) = (ui.surface.fill_color(), ui.surface.text_color());
            let label = ui.layout_text(caption, &st.truncate(cell - 6.0));
            let mut p = ui.painter();
            p.fill(r.shrink(2.0), 14.0, fill.fade(h));
            p.icon(vec2(r.center().x, r.min.y + 18.0), 22.0, *icon, color);
            p.text_centered(
                Rect::from_center_size(vec2(r.center().x, r.min.y + 49.0), label.size),
                &label,
                color,
                1.0,
            );
            ui.focus_ring(id, r.shrink(2.0), 14.0);
        }
        picked
    }
}
