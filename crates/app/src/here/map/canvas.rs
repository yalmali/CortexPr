//! The picture: turning, zooming and pointing, the names in it, and the
//! buttons below it.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use rust_glass::accessibility::Role;
use rust_glass::context::Cursor;
use rust_glass::input::Key;
use rust_glass::prelude::*;
use rust_glass::text::TextLayout;

use super::raster::{self, Camera, View};
use super::scene::{Item, Layer};
use super::world::{self, Spot};
use super::{State, Wish};
use crate::here::{REGIONS, counted};
use crate::look;
use crate::words::{self, t};

/// Size of a ball that holds the whole brain.
pub const WHOLE: f32 = 0.93;
pub const ZOOM: f32 = 1.25;
const NEAREST: f32 = 0.2;
const FARTHEST: f32 = 2.0;
const STEEPEST: f32 = 1.5;
const STEP: f32 = std::f32::consts::FRAC_PI_8;

/// The view, without the size of the picture.
#[derive(Clone, Copy, PartialEq)]
pub struct Look {
    pub turn: f32,
    pub tilt: f32,
    pub target: Spot,
    /// Size of the ball that is seen whole.
    pub radius: f32,
}

impl Default for Look {
    fn default() -> Self {
        let (turn, tilt) = VIEWS[0].1;
        Self {
            turn,
            tilt,
            target: world::CENTER,
            radius: WHOLE,
        }
    }
}

const VIEWS: [(&str, (f32, f32)); 5] = [
    ("brain.viewFit", (0.979, 0.132)),
    ("brain.viewLateralL", (-1.432, 0.079)),
    ("brain.viewLateralR", (1.432, 0.079)),
    ("brain.viewAnterior", (0.080, 0.197)),
    ("brain.viewSuperior", (0.0, 1.354)),
];

impl Look {
    fn camera(&self, size: Vec2) -> Camera {
        Camera {
            turn: self.turn,
            tilt: self.tilt,
            distance: raster::distance_for(self.radius, size.x, size.y),
            target: self.target,
        }
    }

    /// A step on the way to `goal`; None when it is reached.
    fn towards(&self, goal: &Self, share: f32) -> Option<Self> {
        const NEAR: f32 = 0.002;
        use std::f32::consts::{PI, TAU};
        let turn = (goal.turn - self.turn + PI).rem_euclid(TAU) - PI;
        let way = world::sub(goal.target, self.target);
        let left = turn.abs()
            + (goal.tilt - self.tilt).abs()
            + (goal.radius - self.radius).abs()
            + world::length(way);
        (left > NEAR).then(|| Self {
            turn: self.turn + turn * share,
            tilt: self.tilt + (goal.tilt - self.tilt) * share,
            target: world::add(self.target, world::scale(way, share)),
            radius: self.radius + (goal.radius - self.radius) * share,
        })
    }
}

/// What a picture was drawn from. The same again is not drawn again.
#[derive(Clone, PartialEq)]
struct Made {
    look: Look,
    size: (usize, usize),
    xray: bool,
    version: u64,
    pointed: Option<Item>,
    known: usize,
}

#[derive(Default)]
pub struct Picture {
    made: Option<Made>,
    image: Option<ImageId>,
}

impl State {
    pub fn view(&self) -> View {
        let size = self.rect.size();
        View::new(&self.look.camera(size), size.x, size.y)
    }

    pub fn zoom(&mut self, by: f32) {
        let mut goal = self.goal.unwrap_or(self.look);
        goal.radius = (goal.radius * by).clamp(NEAREST, FARTHEST);
        self.goal = Some(goal);
    }

    fn turn(&mut self, by: f32) {
        let mut goal = self.goal.unwrap_or(self.look);
        goal.turn += by;
        self.goal = Some(goal);
        self.rotates = false;
    }

    fn look_from(&mut self, (turn, tilt): (f32, f32)) {
        self.rotates = false;
        self.goal = Some(Look {
            turn,
            tilt,
            ..Look::default()
        });
    }

    /// Moves the look on; tells whether it moved.
    fn moves(&mut self, ctx: &mut Context) -> bool {
        const FRAME: Duration = Duration::from_millis(33);
        const A_SECOND: f32 = 0.22;
        if let Some(goal) = self.goal {
            let share = if ctx.theme.reduce_motion {
                1.0
            } else {
                1.0 - (-10.0 * ctx.dt).exp()
            };
            if let Some(next) = self.look.towards(&goal, share) {
                self.look = next;
                ctx.request_repaint();
                return true;
            }
            self.look = goal;
            self.goal = None;
        }
        if self.rotates {
            self.look.turn += ctx.dt * A_SECOND;
            ctx.request_repaint_after(FRAME);
        }
        self.rotates
    }
}

pub fn show(
    ctx: &mut Context,
    rect: Rect,
    mine: &mut State,
    picture: &mut Picture,
    wishes: &mut Vec<Wish>,
    needs_list_button: bool,
) {
    mine.rect = rect;
    let mut is_moving = mine.moves(ctx);
    region(ctx, "map picture", rect, |ui| {
        let id = ui.next_id();
        let answer = ui.interact(id, rect, Sense::Drag);
        is_moving |= hand(ui, &answer, mine);
        draw(ui, rect, mine, picture, is_moving);

        let view = mine.view();
        let place = |spot| view.place(spot);
        let at = answer.pointer.map(|p| p - rect.min).unwrap_or_default();
        let hit = (answer.hovered && !answer.held)
            .then(|| mine.scene.hit(place, [at.x, at.y]))
            .flatten();
        if !answer.held && mine.pointed != hit {
            mine.pointed = hit;
            ui.ctx.request_repaint();
        }
        if hit.is_some() {
            ui.ctx.cursor = Cursor::Pointer;
        }
        if answer.clicked() {
            wishes.push(match hit {
                Some(item) => Wish::Pick(item),
                None => Wish::Choose(None),
            });
        }
        names(ui, rect, mine, &view);
        ui.focusable(id);
        ui.focus_ring(id, rect, 20.0);
        let count = |key, n: usize| counted(key, n as u64);
        let shown = &mine.scene;
        let label = format!(
            "{}: {} {}, {} {}",
            t("brain.title"),
            shown.nodes.len(),
            t("brain.chip.nodes"),
            count("brain.codeFileDegree", shown.drawn_code_links()),
            t("brain.hint"),
        );
        if let Some(node) = ui.access(id, Role::Image, rect) {
            node.label(&label);
        }
    });
    dock(ctx, rect, mine, wishes, needs_list_button);
    if mine.scene.nodes.is_empty() {
        no_nodes(ctx, rect, mine, wishes);
    }
}

/// What the pointer, the wheel and the arrow keys do; tells whether it moved.
fn hand(ui: &mut Ui, answer: &Response, mine: &mut State) -> bool {
    const FAST: f32 = 0.0075;
    const PAUSE: Duration = Duration::from_millis(120);
    let mut is_moving = false;
    if answer.held && answer.delta != Vec2::ZERO {
        mine.goal = None;
        mine.rotates = false;
        mine.look.turn -= answer.delta.x * FAST;
        let tilt = mine.look.tilt + answer.delta.y * FAST;
        mine.look.tilt = tilt.clamp(-STEEPEST, STEEPEST);
        is_moving = true;
    }
    let wheel = ui.scroll_wheel(answer.id, answer.rect, false, true).y;
    if wheel != 0.0 {
        mine.goal = None;
        let radius = mine.look.radius * (-wheel * 0.0011).exp();
        mine.look.radius = radius.clamp(NEAREST, FARTHEST);
        is_moving = true;
    }
    if answer.focused {
        for (key, turn) in [(Key::Left, -STEP), (Key::Right, STEP)] {
            if ui.ctx.input.take_key(key) {
                mine.turn(turn);
                ui.ctx.request_repaint();
            }
        }
        for (key, tilt) in [(Key::Up, STEP), (Key::Down, -STEP)] {
            if ui.ctx.input.take_key(key) {
                let mut goal = mine.goal.unwrap_or(mine.look);
                goal.tilt = (goal.tilt + tilt).clamp(-STEEPEST, STEEPEST);
                mine.goal = Some(goal);
                ui.ctx.request_repaint();
            }
        }
    }
    if is_moving {
        // Once it rests, it is drawn sharp.
        ui.ctx.request_repaint_after(PAUSE);
    }
    is_moving
}

fn draw(ui: &mut Ui, rect: Rect, mine: &State, picture: &mut Picture, is_moving: bool) {
    // While it moves, half as sharp is not seen and four times as fast.
    let sharpness = if is_moving { 0.5 } else { 1.0 };
    let scale = ui.ctx.pixels_per_point * sharpness;
    let pixels = |points: f32| ((points * scale).round() as usize).max(1);
    let size = (pixels(rect.width()), pixels(rect.height()));
    let pointed = mine.pointed.or(mine.pointed_row);
    let made = Made {
        look: mine.look,
        size,
        xray: mine.xray,
        version: mine.version,
        pointed,
        known: mine.known.as_ref().map_or(0, |k| Arc::as_ptr(k) as usize),
    };
    if picture.made.as_ref() != Some(&made) {
        let drawing = mine.scene.draw(&mine.wanted, pointed);
        let camera = mine.look.camera(rect.size());
        let rgba = raster::draw(&drawing, &camera, size, scale, mine.xray);
        if let Some(old) = picture.image.take() {
            ui.ctx.remove_image(old);
        }
        let image = ui.ctx.add_image(size.0 as u32, size.1 as u32, rgba);
        picture.image = Some(image);
        picture.made = Some(made);
    }
    if let Some(image) = picture.image {
        let whole = Rect::from_min_size(Vec2::ZERO, Vec2::splat(1.0));
        ui.painter().image(rect, 20.0, image, whole, Color::WHITE);
    }
}

/// The names that have room, the most important ones first.
fn names(ui: &mut Ui, rect: Rect, mine: &State, view: &View) {
    const MOST: usize = 40;
    const MOST_FILES: usize = 24;
    /// From here on memories next to folders have room for their names.
    const NEAR: f32 = 0.6;
    let pointed = mine.pointed.or(mine.pointed_row);
    let chosen = mine.wanted.chosen;
    let mut taken: Vec<Rect> = Vec::new();
    let is_first = |item: Item| Some(item) == pointed || Some(item) == chosen;

    let mut nodes: Vec<_> = mine.scene.nodes.iter().collect();
    nodes.sort_by(|a, b| b.importance.total_cmp(&a.importance));
    let mut files = 0;
    let named = nodes.iter().filter(|node| {
        let is_wanted = match node.item {
            Item::Folder(_) => mine.labels,
            // The closer one looks, the more of the files in view get names.
            Item::File(_) => {
                let place = view.place(node.spot);
                let is_seen = place.is_some_and(|[x, y, _]| {
                    (0.0..rect.width()).contains(&x) && (0.0..rect.height()).contains(&y)
                });
                files += usize::from(is_seen);
                mine.labels && is_seen && files <= MOST_FILES
            }
            Item::Memory(_) => {
                let is_near = mine.look.radius < NEAR;
                mine.labels && (mine.wanted.layer != Layer::Both || is_near)
            }
        };
        is_wanted && !is_first(node.item)
    });
    let first = nodes.iter().filter(|node| is_first(node.item));
    let mut left = MOST;
    for node in first.chain(named) {
        if left == 0 {
            break;
        }
        let Some([x, y, _]) = view.place(node.spot) else {
            continue;
        };
        let is_first = is_first(node.item);
        let size = if is_first { 13.0 } else { 11.5 };
        let style = TextStyle::new(size).weight(Weight::Medium).truncate(210.0);
        let laid = ui.layout_text(&node.name, &style);
        let at = rect.min + vec2(x + 11.0, y - laid.size.y * 0.5);
        left -= usize::from(name(
            ui,
            rect,
            at,
            &laid,
            Color::WHITE,
            is_first,
            &mut taken,
        ));
    }
    if mine.labels && chosen.is_none() && mine.wanted.layer != Layer::Code {
        regions(ui, rect, mine, view, &mut taken);
    }
}

/// Writes one name when it covers no other; tells whether it did.
fn name(
    ui: &mut Ui,
    rect: Rect,
    at: Vec2,
    laid: &Rc<TextLayout>,
    color: Color,
    is_first: bool,
    taken: &mut Vec<Rect>,
) -> bool {
    let mut at = at;
    let edge = rect.max.x - 10.0 - laid.size.x;
    if is_first {
        at.x = at.x.min(edge);
    }
    let around = Rect::from_min_size(at, laid.size).expand(4.0);
    let fits = rect.contains(around.min) && rect.contains(around.max);
    let is_free = !taken.iter().any(|t| t.intersects(&around));
    if !fits || !(is_free || is_first) {
        return false;
    }
    let mut p = ui.painter();
    let shade = if is_first { 0.78 } else { 0.42 };
    p.fill(around, 7.0, Color::hex(0x060812).alpha(shade));
    let strong = if is_first { 1.0 } else { 0.86 };
    p.text(at, laid, color.fade(strong));
    taken.push(around);
    true
}

fn regions(ui: &mut Ui, rect: Rect, mine: &State, view: &View, taken: &mut Vec<Rect>) {
    let atlas = world::atlas();
    for (at, (region, color)) in REGIONS.iter().enumerate() {
        if mine.wanted.hidden_regions[at] {
            continue;
        }
        let (start, count) = atlas.parts[at];
        // The right half: a region lies on both sides.
        let own = atlas.spots[start..start + count].iter();
        let own: Vec<Spot> = own.filter(|s| s[0] > 0.0).copied().collect();
        let sum = own.iter().fold([0.0; 3], |a, b| world::add(a, *b));
        let middle = world::scale(sum, 1.0 / own.len().max(1) as f32);
        let Some([x, y, _]) = view.place(middle) else {
            continue;
        };
        let style = TextStyle::new(12.0).weight(Weight::Semibold);
        let laid = ui.layout_text(&words::named("region", region), &style);
        let at = rect.min + vec2(x, y) - laid.size * 0.5;
        name(ui, rect, at, &laid, look::seen(*color), false, taken);
    }
}

fn icon(ui: &mut Ui, icon: Icon, key: &str, is_on: bool) -> bool {
    let answer = ui.add(Button::icon_only(icon).small().selected(is_on));
    ui.ctx.access_label(answer.id, t(key));
    answer.on_hover_text(ui, t(key)).clicked()
}

fn dock(
    ctx: &mut Context,
    rect: Rect,
    mine: &mut State,
    wishes: &mut Vec<Wish>,
    needs_list_button: bool,
) {
    const HEIGHT: f32 = 46.0;
    let has_chosen = mine.wanted.chosen.is_some();
    let buttons = 9 + usize::from(has_chosen) + usize::from(needs_list_button);
    let wanted = buttons as f32 * 35.0 + 20.0;
    let width = wanted.min(rect.width() - 16.0);
    let at = vec2(rect.center().x - width / 2.0, rect.max.y - HEIGHT - 12.0);
    let place = Rect::from_min_size(at, vec2(width, HEIGHT));
    let panel = Panel::new("map buttons", place)
        .corner(HEIGHT / 2.0)
        .padding(8.0);
    panel.show(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.spacing = 6.0;
            if needs_list_button && icon(ui, Icon::Grid, "brain.navigatorTitle", mine.list_open) {
                mine.list_open = !mine.list_open;
            }
            if icon(ui, Icon::ChevronLeft, "brain.turnLeft", false) {
                mine.turn(-STEP);
            }
            if icon(ui, Icon::ChevronRight, "brain.turnRight", false) {
                mine.turn(STEP);
            }
            if icon(ui, Icon::Plus, "brain.zoomIn", false) {
                mine.zoom(1.0 / ZOOM);
            }
            if icon(ui, Icon::Minus, "brain.zoomOut", false) {
                mine.zoom(ZOOM);
            }
            views(ui, mine);
            if has_chosen && icon(ui, Icon::Location, "brain.dockFocus", false) {
                wishes.push(Wish::Frame);
            }
            if icon(ui, Icon::Play, "brain.dockRotate", mine.rotates) {
                mine.rotates = !mine.rotates;
            }
            if icon(ui, Icon::Eye, "brain.dockXray", mine.xray) {
                mine.xray = !mine.xray;
            }
            if icon(ui, Icon::Flag, "brain.dockLabels", mine.labels) {
                mine.labels = !mine.labels;
            }
            if icon(ui, Icon::Link, "brain.dockSemantic", mine.wanted.semantic) {
                mine.wanted.semantic = !mine.wanted.semantic;
                wishes.push(Wish::Changed);
            }
        });
    });
}

/// The fixed views.
fn views(ui: &mut Ui, mine: &mut State) {
    let mut chosen = None;
    let menu = MenuButton::new("").icon(Icon::Camera).menu_width(190.0);
    let answer = menu.show(ui, |ui| {
        for (key, view) in VIEWS {
            if ui.add(MenuItem::new(t(key))).clicked() {
                chosen = Some(view);
            }
        }
    });
    ui.ctx.access_label(answer.id, t("brain.dockViews"));
    if let Some(view) = chosen {
        ui.ctx.set_popup(answer.id, false);
        mine.look_from(view);
    }
}

/// Nothing is left: say why, and offer the way back.
fn no_nodes(ctx: &mut Context, rect: Rect, mine: &State, wishes: &mut Vec<Wish>) {
    let Some(known) = &mine.known else {
        return;
    };
    let has_code = !known.graph.code.files.is_empty();
    let has_memory = !known.graph.nodes.is_empty();
    let (title, text) = match mine.wanted.layer {
        _ if mine.wanted.is_filtered() => ("brain.filteredEmptyTitle", "brain.filteredEmptyDesc"),
        Layer::Code if !has_code => ("brain.codeEmpty", "brain.codeEmptyDesc"),
        _ if !has_memory => ("brain.memoryEmpty", "brain.memoryEmptyDesc"),
        _ => return,
    };
    let size = vec2(360.0_f32.min(rect.width() - 32.0), 160.0);
    let place = Rect::from_center_size(rect.center(), size);
    region(ctx, "map empty", place, |ui| {
        look::section(ui, t(title), |ui| {
            look::note(ui, t(text));
            if mine.wanted.is_filtered() {
                if look::small_button(ui, t("brain.clearFilters")) {
                    wishes.push(Wish::ClearFilters);
                }
            } else if !has_code && mine.wanted.layer == Layer::Code {
                if look::small_button(ui, t("brain.codeIndexAction")) {
                    wishes.push(Wish::CodeSettings);
                }
            } else if look::small_button(ui, t("brain.addMemory")) {
                wishes.push(Wish::Add);
            }
        });
    });
}
