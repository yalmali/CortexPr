//! Color picker.

use crate::accessibility::Role;
use crate::animation::Tuning;
use crate::color::Color;
use crate::context::{Cursor, Response, Sense};
use crate::geometry::{Rect, Vec2, vec2};
use crate::input::Key;
use crate::material::{Corner, Glass};
use crate::ui::{Ui, Widget};
use crate::widgets::popup::{PopupFrom, popup_from, popup_shown};
use crate::widgets::press::PressEffect;
use crate::widgets::thumb::{FOLLOW, TRAVEL, drag_target, load_thumb, store_thumb};

/// A color swatch that opens a picker when clicked.
pub struct ColorPicker<'a> {
    color: &'a mut Color,
}

impl<'a> ColorPicker<'a> {
    /// Creates a picker that edits `color`.
    pub fn new(color: &'a mut Color) -> Self {
        Self { color }
    }
}

impl Widget for ColorPicker<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let mut r = ui.allocate_response_min(vec2(46.0, 30.0), vec2(46.0, 30.0), Sense::Click);
        ui.focusable(r.id);
        if let Some(n) = ui.access(r.id, Role::ColorWell, r.rect) {
            n.label("Color").value(format!("#{:06X}", self.color.to_hex()));
        }
        if r.hovered {
            ui.ctx.cursor = Cursor::Pointer;
        }
        let gel = PressEffect::update(ui.ctx, &r, 1.0);
        if r.clicked {
            ui.ctx.toggle_popup(r.id);
        }
        let mut m = ui.ctx.theme.regular;
        m.tint = Some(self.color.alpha(0.95));
        m.tint_follow = 0.4;
        let mut g = Glass::new(gel.rect, Corner::Capsule, m);
        gel.apply(&mut g);
        // The swatch turns into the picker: while the picker is shown it
        // draws this glass, starting with the color of the swatch.
        if !popup_shown(ui.ctx, r.id) {
            ui.painter().glass(&g);
        }
        let from = PopupFrom::Glass {
            rect: gel.rect,
            corner: Corner::Capsule,
            material: g.material,
            darkness: ui.ctx.theme.dark as u32 as f32,
            glow: g.glow,
        };

        #[derive(Clone, Copy, Default)]
        struct Hsv {
            h: f32,
            s: f32,
            v: f32,
            hex: u32,
        }
        let mut hs: Hsv = ui.ctx.get(r.id);
        if hs.hex != self.color.to_hex() {
            let (h, s, v) = self.color.to_hsv();
            // Gray has no hue and black no saturation: keep the last ones.
            if s > 0.01 {
                hs.h = h;
            }
            if v > 0.01 {
                hs.s = s;
            }
            hs.v = v;
        }
        let before = self.color.to_hex();
        let color = &mut *self.color;
        popup_from(ui.ctx, r.id, from, 244.0, |ui| {
            let old = (hs.h, hs.s, hs.v);
            let pad = ui.allocate_response_min(vec2(212.0, 140.0), vec2(212.0, 140.0), Sense::Drag);
            ui.focusable(pad.id);
            if pad.held
                && let Some(p) = pad.pointer
            {
                hs.s = ((p.x - pad.rect.min.x) / pad.rect.width()).clamp(0.0, 1.0);
                hs.v = 1.0 - ((p.y - pad.rect.min.y) / pad.rect.height()).clamp(0.0, 1.0);
            }
            if pad.focused {
                // The arrow keys move the dot, in steps as large as those of
                // a slider.
                let input = &mut ui.ctx.input;
                let mut step = |more, less| input.take_key(more) as i32 - input.take_key(less) as i32;
                let (x, y) = (step(Key::Right, Key::Left), step(Key::Up, Key::Down));
                hs.s = (hs.s + x as f32 / 40.0).clamp(0.0, 1.0);
                hs.v = (hs.v + y as f32 / 40.0).clamp(0.0, 1.0);
            }
            if let Some(v) = ui.ctx.take_access_number(pad.id) {
                hs.s = (v as f32 / 100.0).clamp(0.0, 1.0);
            }
            if let Some(n) = ui.access(pad.id, Role::Slider, pad.rect) {
                let (s, v) = (hs.s * 100.0, hs.v * 100.0);
                n.label("Saturation and brightness").value(format!("{s:.0}%, {v:.0}%"));
                n.numeric(s as f64, 0.0, 100.0, Some(2.5));
            }
            let base = Color::from_hsv(hs.h, 1.0, 1.0);
            let dot = pad.rect.min + vec2(hs.s * pad.rect.width(), (1.0 - hs.v) * pad.rect.height());
            let lift = ui.ctx.animate_bool(pad.id, pad.held, Tuning::PRESS);
            let lens = ui.ctx.theme.lens;
            let mut p = ui.painter();
            p.fill(pad.rect, 14.0, base);
            p.gradient(pad.rect, 14.0, Color::WHITE, Color::white(0.0), vec2(1.0, 0.0));
            p.gradient(pad.rect, 14.0, Color::black(0.0), Color::BLACK, vec2(0.0, 1.0));
            let d = Rect::from_center_size(dot, Vec2::splat(20.0 + 14.0 * lift));
            p.stroke(d, Corner::Capsule, 2.0, Color::white(0.95));
            p.glass(&Glass::new(d, Corner::Capsule, lens));
            ui.focus_ring(pad.id, pad.rect, 17.5);

            // The hue is a slider: the same thumb, drag and keys.
            let bar = ui.allocate_response_min(vec2(212.0, 22.0), vec2(212.0, 22.0), Sense::Drag);
            ui.focusable(bar.id);
            let ox = bar.rect.min.x;
            let (lo, hi) = (8.0, bar.rect.width() - 8.0);
            let mut thumb = load_thumb(ui.ctx, bar.id, (lo, hi), 0);
            let drag = drag_target(ui.ctx, bar.id, &bar, ox, thumb.pos.value, lo, hi, 5.0);
            if let Some(x) = drag.target {
                hs.h = ((x - lo) / (hi - lo)).clamp(0.0, 0.999);
            }
            if bar.focused {
                let input = &mut ui.ctx.input;
                let by = input.take_key(Key::Right) as i32 - input.take_key(Key::Left) as i32;
                hs.h = (hs.h + by as f32 / 40.0).clamp(0.0, 0.999);
            }
            if let Some(v) = ui.ctx.take_access_number(bar.id) {
                hs.h = (v as f32 / 360.0).clamp(0.0, 0.999);
            }
            if let Some(n) = ui.access(bar.id, Role::Slider, bar.rect) {
                n.label("Hue").numeric((hs.h * 360.0) as f64, 0.0, 360.0, Some(9.0));
            }
            let target = drag.target.unwrap_or(lo + hs.h * (hi - lo));
            let follow = if bar.held && !bar.pressed { FOLLOW } else { TRAVEL };
            let (rest, lifted) = (vec2(26.0, 20.0), vec2(34.0, 28.0));
            let shape = thumb.step(ui.ctx, target, follow, bar.held, rest, lifted);
            store_thumb(ui.ctx, bar.id, thumb);
            let at = vec2(ox + thumb.pos.value, bar.rect.center().y);
            // Clear glass at rest too, so it sits exactly on the track.
            let knob = Rect::from_center_size(at, shape.size);
            let mut p = ui.painter();
            let track = bar.rect.shrink2(vec2(0.0, 6.0));
            let n = 6;
            let tm = p.add_mask(track, Corner::Capsule, false, Default::default());
            p.with_mask(tm, |p| {
                for i in 0..n {
                    let w = track.width() / n as f32;
                    let seg = Rect::from_min_size(
                        track.min + vec2(w * i as f32, 0.0),
                        vec2(w + 0.5, track.height()),
                    );
                    let a = Color::from_hsv(i as f32 / n as f32, 0.95, 1.0);
                    let b = Color::from_hsv((i + 1) as f32 / n as f32, 0.95, 1.0);
                    p.gradient(seg, 0.0, a, b, vec2(1.0, 0.0));
                }
            });
            p.glass(&Glass::new(knob, Corner::Capsule, lens));
            ui.focus_ring(bar.id, knob, Corner::Capsule);
            if (hs.h, hs.s, hs.v) != old {
                *color = Color::from_hsv(hs.h, hs.s, hs.v);
            }
            let hex = format!("#{:06X}", color.to_hex());
            ui.caption(&hex);
        });
        hs.hex = self.color.to_hex();
        ui.ctx.set(r.id, hs);
        r.changed = before != self.color.to_hex();
        r
    }
}

impl Ui<'_> {
    /// Adds a color swatch that opens a picker.
    pub fn color_picker(&mut self, color: &mut Color) -> Response {
        self.add(ColorPicker::new(color))
    }
}
