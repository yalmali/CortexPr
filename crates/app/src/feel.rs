//! How the window feels: the size of its text, with everything around it, and
//! how fast pages scroll.

use rust_glass::prelude::*;

use crate::look;
use crate::shell::Shell;
use crate::words::t;

/// Sizes of the text, as parts of the usual one, and their names.
const TEXT: [(f32, &str); 5] = [
    (0.9, "settings.textSmall"),
    (1.0, "settings.usual"),
    (1.15, "settings.textBig"),
    (1.3, "settings.textBigger"),
    (1.5, "settings.textBiggest"),
];
/// How many points a page moves for each point of the touchpad or the wheel.
const SPEED: [(f32, &str); 4] = [
    (1.0, "settings.scrollSlow"),
    (2.0, "settings.usual"),
    (3.0, "settings.scrollFast"),
    (4.5, "settings.scrollFastest"),
];
const USUAL: usize = 1;

/// What the window kit makes of one step of a mouse wheel. A wheel that clicks
/// does not glide.
const WHEEL_STEP: f32 = 56.0;
/// A finger that left the touchpad sends nothing more. After this many seconds
/// the page goes on by itself.
const LIFTED: f64 = 0.04;
/// How fast a gliding page slows down, as the rate of its decay per second.
const DECAY: f32 = 3.2;
/// Points per second: below the first nothing begins to glide, below the
/// second it stands still.
const THROWN: f32 = 260.0;
const STILL: f32 = 12.0;

/// Scrolling with a touchpad: faster, and it glides on after a swipe. The kit
/// passes on only how far the fingers moved.
#[derive(Default)]
pub struct Scrolling {
    /// Points per second.
    speed: Vec2,
    moved_at: f64,
    glides: bool,
}

impl Scrolling {
    /// Before the page sees the input of this frame.
    pub fn apply(&mut self, ctx: &mut Context, factor: f32) {
        let moved = ctx.input.scroll;
        let since = ctx.time - self.moved_at;
        if moved != Vec2::ZERO {
            ctx.input.scroll = moved * factor;
            if is_wheel(moved) {
                self.speed = Vec2::ZERO;
            } else {
                let now = ctx.input.scroll / (since as f32).clamp(0.004, 0.05);
                // A single event says little about the speed.
                let turned = now.x * self.speed.x < 0.0 || now.y * self.speed.y < 0.0;
                let is_new = self.glides || turned || since > 0.1;
                let before = if is_new { Vec2::ZERO } else { self.speed };
                self.speed = before * 0.6 + now * 0.4;
            }
            self.glides = false;
            self.moved_at = ctx.time;
        } else if ctx.input.down || ctx.input.pressed || !ctx.input.keys.is_empty() {
            self.speed = Vec2::ZERO;
        } else if self.speed != Vec2::ZERO && since >= LIFTED {
            if !self.glides && self.speed.length() < THROWN || self.speed.length() < STILL {
                *self = Self::default();
                return;
            }
            self.glides = true;
            let dt = ctx.dt.min(0.05);
            ctx.input.scroll = self.speed * dt;
            self.speed = self.speed * (-DECAY * dt).exp();
        }
        if self.speed != Vec2::ZERO {
            ctx.request_repaint();
        }
    }
}

fn is_wheel(moved: Vec2) -> bool {
    let whole = |v: f32| (v / WHEEL_STEP).fract().abs() < 1.0e-3;
    whole(moved.x) && whole(moved.y)
}

fn chosen(shell: &Shell, name: &str, most: usize) -> usize {
    let kept = shell.kept(name).as_u64();
    kept.map_or(USUAL, |at| (at as usize).min(most - 1))
}

pub fn speed(shell: &Shell) -> f32 {
    SPEED[chosen(shell, "scrollSpeed", SPEED.len())].0
}

/// The next frame has the size that was chosen.
pub fn use_text_size(ctx: &mut Context, shell: &Shell) {
    let wanted = TEXT[chosen(shell, "textSize", TEXT.len())].0;
    if ctx.zoom != wanted {
        ctx.zoom = wanted;
        ctx.request_repaint();
    }
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    look::section(ui, t("settings.view"), |ui| {
        ui.label(t("settings.textSize"));
        let mut at = chosen(shell, "textSize", TEXT.len());
        if look::tabs(ui, &mut at, &TEXT.map(|(_, key)| t(key))) {
            shell.keep("textSize", at.into());
            ui.ctx.request_repaint();
        }
        ui.label(t("settings.scrollSpeed"));
        let mut at = chosen(shell, "scrollSpeed", SPEED.len());
        if look::tabs(ui, &mut at, &SPEED.map(|(_, key)| t(key))) {
            shell.keep("scrollSpeed", at.into());
        }
        look::small(ui, t("settings.scrollNote"));
    });
}
