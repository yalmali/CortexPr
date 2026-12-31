//! Dots that show which of several pages is open.
//!
//! Sizes, springs and light are measured on iOS 27 Weather at 60 fps.

use crate::accessibility::Role;
use crate::animation::{Spring, Tuning};
use crate::context::{Cursor, Response, Sense};
use crate::geometry::{Rect, lerp, vec2};
use crate::icon::Icon;
use crate::input::{Key, SLOP};
use crate::material::{Corner, Glass, Material};
use crate::ui::{Ui, Widget};
use crate::widgets::press::PressEffect;

const HEIGHT: f32 = 48.0;
const DOT: f32 = 8.0;
/// From one dot to the next.
const PITCH: f32 = 18.0;
/// From the end of the glass to the first dot.
const END: f32 = 25.0;
/// How much larger everything is while it is held.
const HELD: f32 = 0.16;
/// Strength of the dots of the other pages, 0.27 over dark and 0.57 over light
/// colors on the device.
const OTHERS: f32 = 0.42;

/// Page dots on glass, one for each page. A click before or after the current
/// dot goes one page back or on, and dragging runs through the pages.
///
/// ```
/// # use rust_glass::prelude::*;
/// # fn f(ui: &mut Ui, page: &mut usize) {
/// if ui.add(PageDots::new(page, 4).first_icon(Icon::Location)).changed {
///     println!("page {page}");
/// }
/// # }
/// ```
pub struct PageDots<'a> {
    page: &'a mut usize,
    count: usize,
    first: Option<Icon>,
    material: Option<Material>,
}

#[derive(Clone, Copy)]
struct State {
    size: Spring,
    /// The page follows the pointer.
    dragging: bool,
}

impl<'a> PageDots<'a> {
    /// Creates dots for `count` pages that show and edit the index `page`.
    pub fn new(page: &'a mut usize, count: usize) -> Self {
        Self { page, count, first: None, material: None }
    }
    /// Shows an icon for the first page in place of a dot, such as an arrow
    /// for the current location.
    pub fn first_icon(mut self, icon: Icon) -> Self {
        self.first = Some(icon);
        self
    }
    /// Sets the glass, such as clear glass over a photo.
    pub fn material(mut self, material: Material) -> Self {
        self.material = Some(material);
        self
    }
}

impl Widget for PageDots<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let gaps = self.count.saturating_sub(1) as f32;
        let size = vec2(END * 2.0 + PITCH * gaps, HEIGHT);
        // With too little room the dots move closer.
        let mut r =
            ui.allocate_response_min(size, vec2((END * 2.0 + gaps * 4.0).min(120.0), HEIGHT), Sense::Drag);
        if self.count == 0 {
            return r;
        }
        let rect = r.rect;
        ui.focusable(r.id);
        let last = self.count - 1;
        let before = (*self.page).min(last);
        let mut page = before;
        let mut s: State = ui.ctx.try_get(r.id).unwrap_or(State { size: Spring::new(0.0), dragging: false });
        let pitch = (rect.width() - END * 2.0) / gaps.max(1.0);
        let left = rect.center().x - pitch * gaps * 0.5;

        if let Some(p) = r.pointer {
            let moved = (p.x - ui.ctx.input.press_origin.x).abs() > SLOP;
            s.dragging = r.held && (s.dragging || moved);
            if s.dragging {
                page = (((p.x - left) / pitch.max(1.0)).round().max(0.0) as usize).min(last);
            } else if r.clicked && !moved {
                let here = left + pitch * before as f32;
                page = if p.x > here { (before + 1).min(last) } else { before.saturating_sub(1) };
            }
        }
        if r.focused {
            if ui.ctx.input.take_key(Key::Right) {
                page = (page + 1).min(last);
            }
            if ui.ctx.input.take_key(Key::Left) {
                page = page.saturating_sub(1);
            }
        }
        if let Some(v) = ui.ctx.take_access_number(r.id) {
            page = ((v - 1.0).max(0.0) as usize).min(last);
        }
        if let Some(n) = ui.access(r.id, Role::Slider, rect) {
            n.label("Page").numeric(page as f64 + 1.0, 1.0, self.count as f64, Some(1.0));
        }
        if r.hovered {
            ui.ctx.cursor = Cursor::Pointer;
        }
        r.changed = page != *self.page;
        *self.page = page;

        let press = PressEffect::update(ui.ctx, &r, if ui.enabled { 1.0 } else { 0.0 });
        let tuning = if r.held { Tuning::new(0.22, 0.7) } else { Tuning::new(0.40, 0.4) };
        let (tuning, dt) = (ui.ctx.tuning(tuning), ui.ctx.dt);
        if s.size.step(r.held as u32 as f32, tuning, dt) {
            ui.ctx.request_repaint();
        }
        ui.ctx.set(r.id, s);
        let motion = if ui.ctx.theme.reduce_motion || !ui.enabled { 0.0 } else { HELD };
        let grown = 1.0 + s.size.value * motion;
        let shape = Rect::from_center_size(rect.center(), rect.size() * grown);
        let mut glass = Glass::new(shape, Corner::Capsule, self.material.unwrap_or(ui.ctx.theme.regular));
        let surface = ui.ctx.prepare_glass(r.id, &mut glass, true).surface();
        glass.glow = press.glow;
        // The light of a press reaches the dots too.
        let lit = press.glow.map_or(0.0, |g| g.1) * 0.85;
        ui.painter().glass(&glass);
        let color = surface.text_color();
        for i in 0..self.count {
            let on = (i == page) as u32 as f32;
            let on = ui.ctx.animate(r.id.with(("dot", i)), on, Tuning::new(0.25, 1.0));
            let ink = color.fade(lerp(OTHERS, 1.0, on.max(lit).clamp(0.0, 1.0)));
            let x = rect.center().x + (left + pitch * i as f32 - rect.center().x) * grown;
            let at = vec2(x, rect.center().y);
            let mut p = ui.painter();
            match self.first {
                Some(icon) if i == 0 => p.icon(at, 14.0 * grown, icon, ink),
                _ => {
                    let d = DOT.min(pitch * 0.7) * grown;
                    p.fill(Rect::from_center_size(at, vec2(d, d)), Corner::Capsule, ink);
                }
            }
        }
        ui.focus_ring(r.id, shape, Corner::Capsule);
        r
    }
}
