//! What all pages share: colors, and the few parts that the kit does not have.

use std::sync::atomic::{AtomicBool, Ordering};

use rust_glass::accessibility::Role;
use rust_glass::prelude::*;

use crate::words::t;

pub const VIOLET: Color = Color::hex(0x8b5cf6);
pub const RED: Color = Color::hex(0xfb7185);
pub const AMBER: Color = Color::hex(0xfbbf24);
pub const GREEN: Color = Color::hex(0x34d399);
pub const SKY: Color = Color::hex(0x38bdf8);
pub const GRAY: Color = Color::hex(0x94a3b8);

/// Colors that stay apart with every kind of color blindness, for those that
/// do not: with weak green, red and green come close, violet and blue as well.
const SAFE: [(Color, u32); 11] = [
    (VIOLET, 0x9a5fb0),
    (RED, 0xff5722),
    (AMBER, 0xffee58),
    (GREEN, 0x5eead4),
    (SKY, 0x3b82f7),
    (Color::hex(0xf472b6), 0xccff99),
    (Color::hex(0x22d3ee), 0x66ffff),
    (Color::hex(0x3b82f6), 0xcc6600),
    (Color::hex(0xf59e0b), 0xffcc00),
    (Color::hex(0xf43f5e), 0xff00ff),
    (Color::hex(0x10b981), 0x669966),
];
static HAS_SAFE: AtomicBool = AtomicBool::new(false);

pub fn has_safe_colors() -> bool {
    HAS_SAFE.load(Ordering::Relaxed)
}

pub fn use_safe_colors(on: bool) {
    HAS_SAFE.store(on, Ordering::Relaxed);
}

/// The color as it is drawn, after what the user chose in the settings.
pub fn seen(color: Color) -> Color {
    if !has_safe_colors() {
        return color;
    }
    safe(color)
}

fn safe(color: Color) -> Color {
    let known = SAFE
        .iter()
        .find(|(from, _)| from.to_hex() == color.to_hex());
    known.map_or(color, |(_, to)| Color::hex(*to).alpha(color.a))
}

const NIGHT: Color = Color::hex(0x0b1020);

/// Widest column that is still easy to read.
pub const COLUMN: f32 = 860.0;

pub fn theme(ctx: &mut Context) {
    ctx.theme.dark = true;
    ctx.theme.accent = VIOLET;
    ctx.clear_color = NIGHT;
}

/// Something quiet for the glass to bend.
pub fn backdrop(ctx: &mut Context) {
    let screen = ctx.screen.expand(64.0);
    let size = screen.size();
    let mut p = ctx.background();
    p.gradient(
        screen,
        0.0,
        Color::hex(0x131a33),
        Color::hex(0x080b17),
        vec2(0.3, 1.0),
    );
    for (x, y, share, color) in [
        (0.05, 0.1, 0.55, Color::hex(0x4c2a9c)),
        (0.95, 0.9, 0.5, Color::hex(0x0e4f6e)),
    ] {
        let at = screen.min + vec2(size.x * x, size.y * y);
        let blob = Rect::from_center_size(at, Vec2::splat(8.0));
        p.shadow(blob, 4.0, size.x * share, color.alpha(0.5));
    }
}

pub fn note(ui: &mut Ui, text: &str) -> Response {
    ui.secondary(text)
}

pub fn small(ui: &mut Ui, text: &str) -> Response {
    ui.caption(text)
}

pub fn wrong(ui: &mut Ui, text: &str) {
    let style = TextStyle::new(ui.ctx.theme.body_size);
    ui.styled_text(text, style, seen(RED));
}

pub fn strong(ui: &mut Ui, text: &str) {
    ui.strong(text);
}

pub fn small_button(ui: &mut Ui, text: &str) -> bool {
    ui.add(Button::new(text).small()).clicked()
}

pub fn main_button(ui: &mut Ui, text: &str) -> bool {
    ui.add(Button::new(text).small().prominent()).clicked()
}

pub fn danger_button(ui: &mut Ui, text: &str) -> bool {
    ui.add(Button::new(text).small().tinted(seen(RED).alpha(0.35)))
        .clicked()
}

/// On or off, as one switch would be, but it says what a press does.
pub fn turn_button(ui: &mut Ui, on: bool) -> bool {
    if on {
        small_button(ui, t("turnOff"))
    } else {
        main_button(ui, t("turnOn"))
    }
}

/// Text at the left and buttons at the right end, or below it when the window
/// is too narrow for both.
pub fn line(ui: &mut Ui, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    const GAP: f32 = 12.0;
    const TEXT: f32 = 180.0;
    let id = ui.next_id();
    let width = ui.available_width();
    // Sizes of both parts in the frame before.
    let (before, taken): (Vec2, Vec2) = ui.ctx.get(id);
    let beside = width - taken.x - GAP;
    let is_beside = taken.x < 1.0 || beside >= TEXT;
    let start = ui.next_pos();
    let height = if is_beside {
        before.y.max(taken.y)
    } else {
        before.y + ui.spacing + taken.y
    };
    let (at_left, at_right, left_width) = if is_beside {
        let middle = |size: Vec2| start.y + (height - size.y) * 0.5;
        let right = vec2(start.x + width - taken.x, middle(taken));
        (vec2(start.x, middle(before)), right, beside)
    } else {
        let below = vec2(start.x, start.y + height - taken.y);
        (start, below, width)
    };
    let space = |at: Vec2, width: f32| Rect::from_min_size(at, vec2(width, 1.0e4));
    let spacing = std::mem::replace(&mut ui.spacing, 3.0);
    let ((), used_left) = ui.in_rect_sized((id, "left"), space(at_left, left_width), |ui| {
        ui.spacing = 3.0;
        left(ui);
    });
    // As wide as the whole line, so that its first size is its real one.
    let ((), used_right) = ui.in_rect_sized((id, "right"), space(at_right, width), |ui| {
        ui.spacing = 8.0;
        ui.horizontal(right);
    });
    ui.spacing = spacing;
    if (used_left - before).length() > 0.5 || (used_right - taken).length() > 0.5 {
        ui.ctx.set(id, (used_left, used_right));
        ui.ctx.request_relayout();
    }
    ui.allocate(vec2(width, height));
}

/// A line to click on, with the text at its left end.
pub fn row(ui: &mut Ui, icon: Icon, text: &str, selected: bool) -> bool {
    const HEIGHT: f32 = 32.0;
    let size = vec2(ui.available_width(), HEIGHT);
    let answer = ui.allocate_response_min(size, vec2(80.0, HEIGHT), Sense::Click);
    ui.focusable(answer.id);
    if let Some(node) = ui.access(answer.id, Role::Button, answer.rect) {
        node.label(text).selected(selected);
    }
    let fill = if selected {
        ui.surface.strong_fill_color()
    } else {
        ui.surface
            .fill_color()
            .fade(if answer.hovered { 0.7 } else { 0.0 })
    };
    if answer.hovered {
        ui.ctx.cursor = rust_glass::context::Cursor::Pointer;
    }
    let weight = if selected {
        Weight::Semibold
    } else {
        Weight::Medium
    };
    let style = TextStyle::new(ui.ctx.theme.body_size).weight(weight);
    let laid = ui.layout_text(text, &style.truncate(answer.rect.width() - 42.0));
    let color = ui.surface.text_color();
    let left = answer.rect.min.x;
    let middle = answer.rect.center().y;
    let mut p = ui.painter();
    p.fill(answer.rect, 10.0, fill);
    p.icon(vec2(left + 16.0, middle), 16.0, icon, color.fade(0.8));
    p.text(vec2(left + 32.0, middle - laid.size.y * 0.5), &laid, color);
    ui.focus_ring(answer.id, answer.rect, 10.0);
    answer.clicked
}

/// Content on a surface of its own.
fn shaded(ui: &mut Ui, corner: f32, color: Color, padding: Vec2, f: impl FnOnce(&mut Ui)) {
    let id = ui.next_id();
    // As high as in the frame before.
    let height: f32 = ui.ctx.get(id);
    let gap = ui.next_pos();
    let shade = Rect::from_min_size(gap, vec2(ui.available_width(), height));
    ui.painter().fill(shade, corner, color);
    let ((), used) = ui.scope(|ui| ui.padded(padding, f));
    if (used.height() - height).abs() > 0.5 {
        ui.ctx.set(id, used.height());
        ui.ctx.request_relayout();
    }
}

pub fn panel(ui: &mut Ui, f: impl FnOnce(&mut Ui)) {
    let color = Color::hex(0x1a2140).alpha(0.82);
    shaded(ui, 18.0, color, vec2(18.0, 16.0), |ui| {
        ui.spacing = 10.0;
        f(ui);
    });
}

pub fn section(ui: &mut Ui, title: &str, f: impl FnOnce(&mut Ui)) {
    panel(ui, |ui| {
        title_text(ui, title);
        f(ui);
    });
}

/// A card with a title and something at its right end.
pub fn card(ui: &mut Ui, title: &str, right: impl FnOnce(&mut Ui), f: impl FnOnce(&mut Ui)) {
    panel(ui, |ui| {
        line(ui, |ui| title_text(ui, title), right);
        f(ui);
    });
}

/// How much of something is done or used.
pub fn bar(ui: &mut Ui, share: f64, color: Color) {
    const HEIGHT: f32 = 7.0;
    let rect = ui.allocate(vec2(ui.available_width(), HEIGHT));
    let mut full = rect;
    full.max.x = rect.min.x + (rect.width() * share.clamp(0.0, 1.0) as f32).max(HEIGHT);
    let mut p = ui.painter();
    p.fill(rect, HEIGHT / 2.0, Color::white(0.1));
    p.fill(full, HEIGHT / 2.0, seen(color));
}

pub fn title_text(ui: &mut Ui, title: &str) {
    let style = TextStyle::new(ui.ctx.theme.body_size + 2.0).weight(Weight::Semibold);
    let color = ui.surface.text_color();
    ui.styled_text(title, style, color);
}

fn mono() -> TextStyle {
    TextStyle::new(12.5).mono()
}

/// Text as a program wrote it. A long one scrolls and only its lines in view
/// are laid out.
pub fn pre(ui: &mut Ui, id: &'static str, text: &str) {
    colored(ui, id, text, |_| None);
}

/// Lines that begin with `-` go away, those with `+` come.
pub fn difference(ui: &mut Ui, id: &'static str, text: &str) {
    colored(ui, id, text, |line| match line.as_bytes().first() {
        Some(b'+') => Some(GREEN),
        Some(b'-') => Some(RED),
        _ => None,
    });
}

pub fn colored(ui: &mut Ui, id: &'static str, text: &str, color: impl Fn(&str) -> Option<Color>) {
    const SHORT: usize = 16;
    const LINE: f32 = 18.0;
    let plain = ui.surface.text_color().fade(0.9);
    let lines: Vec<&str> = text.trim_end().lines().collect();
    let longest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    let draw = |ui: &mut Ui| {
        if lines.len() <= SHORT && longest < 400 {
            for line in &lines {
                let line = line.replace('\t', "    ");
                let shown = if line.is_empty() { " " } else { &line };
                ui.styled_text(shown, mono(), color(&line).map_or(plain, seen));
            }
            return;
        }
        let area = ScrollArea::both().id(id).height(SHORT as f32 * LINE);
        let width = (longest as f32 * 7.6).max(ui.available_width());
        area.content_width(width)
            .show_rows(ui, LINE, lines.len(), |ui, seen| {
                for line in &lines[seen] {
                    let row = ui.allocate(vec2(ui.available_width(), LINE));
                    // One line of a file can be as long as the file.
                    let shown: String = line.replace('\t', "    ").chars().take(4000).collect();
                    let laid = ui.layout_text(&shown, &mono());
                    ui.painter()
                        .text(row.min, &laid, color(line).map_or(plain, self::seen));
                }
            });
    };
    shaded(ui, 12.0, Color::black(0.32), vec2(12.0, 10.0), |ui| {
        ui.spacing = 0.0;
        draw(ui);
    });
}

/// A command or an address to take along.
pub fn copy_box(ui: &mut Ui, text: &str) {
    line(
        ui,
        |ui| {
            let color = ui.surface.text_color();
            ui.styled_text(text, mono(), color);
        },
        |ui| {
            if small_button(ui, t("copy")) {
                ui.ctx.copy_text(text);
                ui.ctx.toast(Some(Icon::Check), t("copied"));
            }
        },
    );
}

/// A field keeps what is typed and the cursor when something appears above it,
/// so its identity is its title and not its place.
fn kept<R>(ui: &mut Ui, title: &str, f: impl FnOnce(&mut Ui) -> R) -> R {
    let (id, spacing) = (ui.make_id(("field", title)), ui.spacing);
    let field = |ui: &mut Ui| {
        ui.spacing = spacing;
        f(ui)
    };
    ui.scope_id(id, field).0
}

pub fn field(ui: &mut Ui, title: &str, text: &mut String, hint: &str) -> bool {
    kept(ui, title, |ui| {
        small(ui, title);
        let answer = ui.add(TextEdit::new(text).hint(hint));
        name(ui, &answer, title);
        answer.changed()
    })
}

/// A key: it is never drawn.
pub fn key_field(ui: &mut Ui, title: &str, text: &mut String) {
    kept(ui, title, |ui| {
        small(ui, title);
        let answer = ui.add(TextEdit::new(text).password());
        name(ui, &answer, title);
    })
}

pub fn area(ui: &mut Ui, title: &str, text: &mut String, rows: usize) {
    kept(ui, title, |ui| {
        small(ui, title);
        let width = ui.available_width();
        let answer = ui.add(TextEdit::new(text).rows(rows).width(width));
        name(ui, &answer, title);
    })
}

fn name(ui: &mut Ui, answer: &Response, title: &str) {
    ui.ctx.access_label(answer.id, title);
}

/// A list to choose from; tells when something else was chosen.
pub fn choose(ui: &mut Ui, title: &str, chosen: &mut usize, options: &[&str]) -> bool {
    if !title.is_empty() {
        small(ui, title);
    }
    ComboBox::new(chosen, options).show(ui)
}

pub fn measure(ui: &mut Ui, title: &str, share: f64, text: &str) {
    line(
        ui,
        |ui| {
            ui.label(title);
        },
        |ui| {
            small(ui, text);
        },
    );
    bar(ui, share, if share >= 0.9 { RED } else { VIOLET });
}

/// A small round sign with the color of a state. The state also stands in
/// words next to it.
pub fn dot(ui: &mut Ui, color: Color) {
    let at = ui.allocate_fixed(vec2(10.0, 18.0));
    let dot = Rect::from_center_size(at.center(), Vec2::splat(9.0));
    ui.painter().fill(dot, 4.5, seen(color));
}

pub fn waits(ui: &mut Ui) {
    panel(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spinner();
            note(ui, t("loading"));
        });
    });
}

/// A card whose content is folded away until somebody opens it; tells
/// whether it is open.
pub fn folded(ui: &mut Ui, title: &str, f: impl FnOnce(&mut Ui)) -> bool {
    let mut seen = false;
    panel(ui, |ui| {
        ui.collapsing(title, |ui| {
            seen = true;
            f(ui);
        });
    });
    seen
}

/// One of a few: next to each other when there is room, else as a list.
pub fn tabs(ui: &mut Ui, chosen: &mut usize, names: &[&str]) -> bool {
    const LETTER: f32 = 7.6;
    const AROUND: f32 = 28.0;
    let widest = names.iter().map(|n| n.chars().count()).max().unwrap_or(0);
    let needed = (widest as f32 * LETTER + AROUND) * names.len() as f32;
    let width = ui.available_width();
    if needed <= width {
        ui.add(Segmented::new(chosen, names).width(needed))
            .changed()
    } else {
        ComboBox::new(chosen, names).width(width).show(ui)
    }
}

pub fn search(ui: &mut Ui, hint: &str, text: &mut String) -> bool {
    let width = ui.available_width();
    let answer = ui.add(TextEdit::new(text).search().hint(hint).width(width));
    name(ui, &answer, hint);
    answer.changed()
}

/// Something that was found: a colored sign, its name, a line about it and
/// what there is to say.
pub fn fact(ui: &mut Ui, color: Color, title: &str, about: &str, text: &str) {
    const SIGN: f32 = 20.0;
    ui.scope(|ui| {
        ui.spacing = 1.0;
        let start = ui.next_pos();
        ui.padded(vec2(SIGN, 0.0), |ui| {
            ui.spacing = 1.0;
            ui.label(title);
            if !about.is_empty() {
                small(ui, about);
            }
            if !text.is_empty() {
                small(ui, text);
            }
        });
        let sign = Rect::from_center_size(start + vec2(5.0, 10.0), Vec2::splat(9.0));
        ui.painter().fill(sign, 4.5, seen(color));
    });
}

/// The same as something to press.
pub fn entry(ui: &mut Ui, color: Color, title: &str, about: &str, text: &str) -> bool {
    let id = ui.next_id().with(title);
    let (_, rect) = ui.scope(|ui| fact(ui, color, title, about, text));
    let rect = Rect {
        min: rect.min,
        max: vec2(rect.min.x + ui.available_width(), rect.max.y),
    };
    let answer = ui.interact(id, rect.expand(4.0), Sense::Click);
    ui.focusable(id);
    if let Some(node) = ui.access(id, Role::Button, rect) {
        node.label(title);
    }
    if answer.hovered || ui.ctx.shows_focus(id) {
        ui.painter().fill(rect.expand(4.0), 9.0, Color::white(0.06));
    }
    answer.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::here::REGIONS;

    /// How strong red-weak, green-weak and blue-weak eyes see a color
    /// (Machado, Oliveira and Fernandes 2009, severity 1), after eyes that
    /// see all.
    const EYES: [[[f32; 3]; 3]; 4] = [
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        [
            [0.152286, 1.052583, -0.204868],
            [0.114503, 0.786281, 0.099216],
            [-0.003882, -0.048116, 1.051998],
        ],
        [
            [0.367322, 0.860646, -0.227968],
            [0.280085, 0.672501, 0.047413],
            [-0.011820, 0.042940, 0.968881],
        ],
        [
            [1.255528, -0.076749, -0.178779],
            [-0.078411, 0.930809, 0.147602],
            [0.004733, 0.691367, 0.303900],
        ],
    ];

    fn linear(hex: u32) -> [f32; 3] {
        [16, 8, 0].map(|shift| {
            let value = (hex >> shift & 255) as f32 / 255.0;
            match value {
                ..=0.04045 => value / 12.92,
                _ => ((value + 0.055) / 1.055).powf(2.4),
            }
        })
    }

    /// CIE Lab, where distance is how different two colors look.
    fn lab(rgb: [f32; 3]) -> [f32; 3] {
        let [r, g, b] = rgb.map(|v| v.clamp(0.0, 1.0));
        let f = |t: f32| match t {
            0.008856.. => t.cbrt(),
            _ => 7.787 * t + 16.0 / 116.0,
        };
        let x = f((0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047);
        let y = f(0.2126 * r + 0.7152 * g + 0.0722 * b);
        let z = f((0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883);
        [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
    }

    /// The two colors that come closest for any of the eyes.
    fn closest(colors: &[u32]) -> f32 {
        let mut least = f32::MAX;
        for eye in EYES {
            let through = |hex: &u32| {
                let color = linear(*hex);
                lab(eye.map(|row| row.iter().zip(color).map(|(a, b)| a * b).sum()))
            };
            let seen: Vec<[f32; 3]> = colors.iter().map(through).collect();
            for (at, a) in seen.iter().enumerate() {
                for b in &seen[at + 1..] {
                    let apart = a.iter().zip(b).map(|(a, b)| (a - b).powi(2));
                    least = least.min(apart.sum::<f32>().sqrt());
                }
            }
        }
        least
    }

    #[test]
    fn safe_colors_stay_apart_for_every_eye() {
        let states = [VIOLET, RED, AMBER, GREEN, SKY, Color::hex(0x94a3b8)];
        let regions = REGIONS.map(|(_, color)| color);
        for colors in [&states[..], &regions[..]] {
            let plain: Vec<u32> = colors.iter().map(|c| c.to_hex()).collect();
            let safe: Vec<u32> = colors.iter().map(|c| safe(*c).to_hex()).collect();
            assert!(closest(&plain) < 10.0, "{}", closest(&plain));
            assert!(closest(&safe) > 18.0, "{}", closest(&safe));
            // Going through twice changes nothing.
            assert!(colors.iter().all(|c| safe_twice(*c)));
        }
    }

    fn safe_twice(color: Color) -> bool {
        safe(safe(color)).to_hex() == safe(color).to_hex()
    }
}
