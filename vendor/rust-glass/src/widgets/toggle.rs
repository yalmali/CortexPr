//! Switch.

use crate::accessibility::{Action, Role};
use crate::color::Color;
use crate::context::{Cursor, Response, Sense};
use crate::geometry::{Rect, vec2};
use crate::input::Key;
use crate::material::Corner;
use crate::text::TextStyle;
use crate::ui::{Ui, Widget};
use crate::widgets::thumb::{FOLLOW, TRAVEL, drag_target, load_thumb, store_thumb, thumb_glass, thumb_rect};

/// On and off.
pub struct Toggle<'a> {
    on: &'a mut bool,
    label: &'a str,
    tint: Color,
    scale: f32,
}

impl<'a> Toggle<'a> {
    /// Creates a switch for `on`.
    pub fn new(on: &'a mut bool) -> Self {
        Self { on, label: "", tint: Color::GREEN, scale: 1.0 }
    }
    /// Shows `label` before the switch. In a vertical layout the row then
    /// takes the full width, with the switch at the end.
    pub fn label(mut self, label: &'a str) -> Self {
        self.label = label;
        self
    }
    /// Sets the color when on. The default is green.
    pub fn tint(mut self, color: Color) -> Self {
        self.tint = color;
        self
    }
    /// Scales the switch.
    pub fn scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }
}

impl Widget for Toggle<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let k = self.scale;
        let size = vec2(60.0, 27.0) * k;
        let rest = vec2(36.0, 23.0) * k;
        let lifted = vec2(50.8, 33.8) * k;
        let st = TextStyle::new(ui.ctx.theme.body_size);
        let text = (!self.label.is_empty()).then(|| ui.layout_text(self.label, &st));
        let fill_row = text.is_some() && !ui.is_horizontal();
        let tw = text.as_ref().map_or(0.0, |t| t.size.x + 12.0);
        let total = if fill_row { ui.available_width() } else { size.x + tw };
        let rect = ui.allocate_min(vec2(total, size.y + 4.0), vec2(size.x + tw, size.y + 4.0));
        let id = ui.next_id();
        // Given less than it asked for, the label ends in an ellipsis.
        let room = rect.width() - size.x - 12.0;
        let text = text
            .map(|t| if t.size.x > room + 1.0 { ui.layout_text(self.label, &st.truncate(room)) } else { t });
        let track = Rect::from_min_size(vec2(rect.max.x - size.x, rect.center().y - size.y * 0.5), size)
            .snap(ui.ctx.pixels_per_point);
        let mut r = ui.interact(id, rect, Sense::Drag);
        ui.focusable(id);
        if r.hovered {
            ui.ctx.cursor = Cursor::Pointer;
        }
        let pad = 2.0 * k;
        let ox = track.min.x;
        let x0 = pad + rest.x * 0.5;
        let x1 = track.width() - pad - rest.x * 0.5;
        let mut d = load_thumb(ui.ctx, id, (x0, x1), 2);
        let before = *self.on;
        let drag = drag_target(ui.ctx, id, &r, ox, d.pos.value, x0, x1, 5.0 * k);
        let mid = (x0 + x1) * 0.5;
        if r.released {
            *self.on = if drag.moved { d.pos.value > mid } else { !before };
        }
        if (r.focused && (ui.ctx.input.take_key(Key::Space) || ui.ctx.input.take_key(Key::Enter)))
            || ui.ctx.access_requested(id, &Action::Click)
        {
            *self.on = !*self.on;
        }
        if let Some(n) = ui.access(id, Role::Switch, rect) {
            n.label(self.label).toggled(*self.on);
        }
        r.changed = before != *self.on;
        let home = if *self.on { x1 } else { x0 };
        // Without a drag a press only lifts the thumb where it is.
        let dragged = drag.target.filter(|_| drag.moved);
        let target = dragged.unwrap_or(home);
        if r.changed && d.lift.value < 0.3 {
            d.lift.value = 0.31;
        }
        let follow = if dragged.is_some() { FOLLOW } else { TRAVEL };
        let f = d.step(ui.ctx, target, follow, r.held, rest, lifted);
        store_thumb(ui.ctx, id, d);

        let t = ((d.pos.value - x0) / (x1 - x0)).clamp(0.0, 1.0);
        let off = ui.surface.switch_off_color();
        let knob = ui.surface.thumb_color();
        let thumb = thumb_rect(ui.ctx, vec2(ox + d.pos.value, track.center().y), &f);
        let mut glass = thumb_glass(ui.ctx, thumb, &f, knob, k);
        // The thumb of a switch lies flat in its track and casts a shadow only
        // while it is lifted.
        glass.material.shadow *= f.lift.clamp(0.0, 1.0);
        let tc = ui.surface.text_color();
        let on_c = self.tint;
        let mut p = ui.painter();
        if let Some(l) = &text {
            p.text(vec2(rect.min.x, rect.center().y - l.size.y * 0.5), l, tc);
        }
        p.fill(track, Corner::Capsule, off);
        p.fill(track, Corner::Capsule, on_c.fade(t));
        p.glass(&glass);
        ui.focus_ring(id, track, Corner::Capsule);
        r
    }
}

impl Ui<'_> {
    /// Adds a switch with a label.
    pub fn toggle(&mut self, on: &mut bool, label: &str) -> Response {
        self.add(Toggle::new(on).label(label))
    }
}
