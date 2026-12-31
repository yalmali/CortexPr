//! Layout. A `Ui` is a region that hands out rectangles to widgets.

use std::hash::Hash;
use std::rc::Rc;

use crate::accessibility::{Node, Role};
use crate::color::Color;
use crate::context::{Context, Id, Response, Sense};
use crate::geometry::{Rect, Vec2, vec2, within};
use crate::material::{Corner, Glass, Material};
use crate::paint::Painter;
use crate::text::{TextLayout, TextStyle, Weight};
use crate::theme::Surface;

/// How children line up across the direction of a layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    /// At the left, or the top in a row.
    Start,
    /// In the middle.
    Center,
    /// At the right, or the bottom in a row.
    End,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Dir {
    Vertical,
    /// Row whose lines are at least `row` high; children are centered in
    /// their line. A row that `wrap`s starts a new line for a child that does
    /// not fit in what is left of the current one.
    Horizontal {
        row: f32,
        wrap: bool,
    },
}

/// Anything that can be added with [`Ui::add`].
pub trait Widget {
    /// Lays out and draws the widget, and returns what happened to it.
    fn ui(self, ui: &mut Ui) -> Response;
}

/// A region that places widgets one after another and hands each a
/// rectangle.
///
/// A `Ui` stacks widgets vertically unless it was made by
/// [`Ui::horizontal`]. Widgets are drawn on its layer and clipped to
/// [`Ui::clip`].
pub struct Ui<'a> {
    /// The window state.
    pub ctx: &'a mut Context,
    /// The layer widgets are drawn on.
    pub layer: usize,
    /// Widgets are only drawn and only react inside this rectangle.
    pub clip: Rect,
    /// Mask applied to everything drawn. 0 is none.
    pub mask: u32,
    /// Opacity of everything drawn, from 0 to 1.
    pub opacity: f32,
    /// The space this `Ui` may use.
    pub max_rect: Rect,
    /// Where the next widget goes.
    pub cursor: Vec2,
    /// Gap between widgets, in points.
    pub spacing: f32,
    /// How widgets line up across the layout direction.
    pub align: Align,
    /// Widgets react to input. Disabled widgets are drawn faded.
    pub enabled: bool,
    /// Widgets take no input for now but look as usual, while what they are
    /// on is still moving.
    pub(crate) still: bool,
    /// Room left free at both ends of a separator between rows, for menus.
    pub(crate) separator_inset: f32,
    /// What widgets are drawn on. It decides label and fill colors.
    pub surface: Surface,
    /// Id of this `Ui`. Widget ids are derived from it.
    pub id: Id,
    dir: Dir,
    content: Rect,
    auto: u64,
    first: bool,
    /// Where this layout reports its flexible items, see [`Fill`]: an index
    /// into the context's list for this frame.
    flex: Option<usize>,
    /// The shape this `Ui` sits in, for [`Ui::concentric`].
    container: Option<(Rect, Corner)>,
    /// In a row: the top of the current line.
    line_top: f32,
    /// The length of the lines above the current one, gaps included.
    lines_before: f32,
    /// In a row: the tallest child of the current line.
    line_tallest: f32,
    /// In a row: the tallest child of all lines.
    tallest: f32,
    /// The size the children asked for, from the top left of `max_rect`:
    /// more than [`Self::used`] where they were given less than they wanted.
    ideal: Vec2,
    /// The smallest size the content can take with nothing going out of
    /// this layout, see [`Self::minimum`].
    min: Vec2,
}

/// A layout with flexible items, as measured in one frame.
#[derive(Clone)]
pub(crate) struct FlexLayout {
    pub id: Id,
    /// The length of everything but the flexible items, gaps included.
    pub fixed: f32,
    /// The length the flexible items took.
    pub taken: f32,
    /// The limits of each flexible item.
    pub items: Vec<(f32, f32)>,
}

impl Default for FlexLayout {
    fn default() -> Self {
        Self { id: Id(0), fixed: 0.0, taken: 0.0, items: Vec::new() }
    }
}

/// Returns the share of item `index` when `room` is shared among items with
/// the given limits: each gets the same length, kept within its own minimum
/// and maximum.
fn share(room: f32, items: &[(f32, f32)], index: usize) -> f32 {
    let mut lengths: Vec<f32> = items.iter().map(|i| i.0).collect();
    let mut left = room - lengths.iter().sum::<f32>();
    // Pour what is left evenly into the items that can still grow.
    for _ in 0..items.len() {
        let growing = (0..items.len()).filter(|&i| lengths[i] < items[i].1).count();
        if left <= 0.01 || growing == 0 {
            break;
        }
        let each = left / growing as f32;
        for i in 0..items.len() {
            if lengths[i] < items[i].1 {
                let add = each.min(items[i].1 - lengths[i]);
                lengths[i] += add;
                left -= add;
            }
        }
    }
    lengths[index]
}

/// Space or content that takes a share of what is left of a row or a
/// column, such as space that pushes the items after it to the end of a
/// toolbar, or a search field that takes the room the buttons leave.
///
/// All flexible items of a layout share the room equally, each within its
/// minimum and maximum. The room is measured in the frame before, and a
/// layout whose measure changed is laid out again before it is shown. In a
/// column that grows with its content, such as the inside of a scroll area,
/// no room is left over, and a fill takes its minimum.
///
/// ```
/// # use rust_glass::prelude::*;
/// # fn f(ui: &mut Ui) {
/// ui.horizontal(|ui| {
///     ui.add(Button::icon_only(Icon::ChevronLeft));
///     ui.spacer();
///     ui.add(Button::icon_only(Icon::Share));
/// });
/// # }
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Fill {
    min: f32,
    max: f32,
}

impl Default for Fill {
    fn default() -> Self {
        Self::new()
    }
}

impl Fill {
    /// Creates a fill without limits.
    pub const fn new() -> Self {
        Self { min: 0.0, max: f32::INFINITY }
    }
    /// Sets the shortest the fill gets, in points.
    pub fn min(mut self, min: f32) -> Self {
        self.min = min.max(0.0);
        self.max = self.max.max(self.min);
        self
    }
    /// Sets the longest the fill gets, in points.
    pub fn max(mut self, max: f32) -> Self {
        self.max = max.max(self.min);
        self
    }
    /// Lays out `f` in the fill's share: a column of that width in a row,
    /// or a block of that height in a column.
    pub fn show<R>(self, ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> R {
        let length = ui.flex_share(self.min, self.max);
        if ui.is_horizontal() {
            let least = self.min;
            ui.vertical(length, |ui| {
                ui.min_size(vec2(least, 0.0));
                f(ui)
            })
        } else {
            // The content's minimum width comes from the frame before, as
            // the block takes its place before the content runs.
            let id = ui.next_id();
            let wide = ui.ctx.try_get::<SizeMem>(id.with("min")).map_or(0.0, |m| m.0.x);
            let r = ui.allocate_min(vec2(ui.available_width(), length), vec2(wide, self.min));
            let (out, _, least) = ui.in_rect_measured(id, r, f);
            ui.remember(id.with("min"), least);
            out
        }
    }
}

#[derive(Clone, Copy, Default)]
struct SizeMem(Vec2);

impl<'a> Ui<'a> {
    /// Creates a vertical layout in `max_rect`. Most code gets a `Ui` from
    /// [`region`](crate::prelude::region) or [`Panel`](crate::prelude::Panel)
    /// instead.
    pub fn new(ctx: &'a mut Context, layer: usize, id: Id, max: Rect) -> Self {
        let spacing = ctx.theme.spacing;
        let surface = Surface::Content { dark: ctx.theme.dark };
        Ui {
            ctx,
            layer,
            clip: Rect::EVERYTHING,
            mask: 0,
            opacity: 1.0,
            max_rect: max,
            cursor: max.min,
            spacing,
            align: Align::Start,
            enabled: true,
            still: false,
            separator_inset: 0.0,
            surface,
            id,
            dir: Dir::Vertical,
            content: Rect::from_min_size(max.min, Vec2::ZERO),
            auto: 0,
            first: true,
            flex: None,
            container: None,
            line_top: max.min.y,
            lines_before: 0.0,
            line_tallest: 0.0,
            tallest: 0.0,
            ideal: Vec2::ZERO,
            min: Vec2::ZERO,
        }
    }

    fn sub(&mut self, id: Id, max: Rect, dir: Dir) -> Ui<'_> {
        Ui {
            layer: self.layer,
            clip: self.clip,
            mask: self.mask,
            opacity: self.opacity,
            max_rect: max,
            cursor: max.min,
            spacing: self.spacing,
            align: self.align,
            enabled: self.enabled,
            still: self.still,
            separator_inset: self.separator_inset,
            surface: self.surface,
            id,
            dir,
            content: Rect::from_min_size(max.min, Vec2::ZERO),
            auto: 0,
            first: true,
            flex: None,
            container: self.container,
            line_top: max.min.y,
            lines_before: 0.0,
            line_tallest: 0.0,
            tallest: 0.0,
            ideal: Vec2::ZERO,
            min: Vec2::ZERO,
            ctx: self.ctx,
        }
    }

    /// Takes the share of a flexible item with the limits `min` and `max`
    /// along this layout, see [`Fill`].
    fn flex_share(&mut self, min: f32, max: f32) -> f32 {
        let slot = *self.flex.get_or_insert_with(|| self.ctx.flex_layout(self.id));
        let total = if self.is_horizontal() { self.max_rect.width() } else { self.max_rect.height() };
        let (index, before) = {
            let now = &mut self.ctx.flex_now[slot];
            now.items.push((min, max));
            (now.items.len() - 1, now.taken)
        };
        let length = match self.ctx.peek::<FlexLayout>(self.id) {
            Some(m) if index < m.items.len() && total < 1e5 => share(total - m.fixed, &m.items, index),
            _ => min,
        };
        let length = within(length, min, max);
        self.ctx.flex_now[slot].taken = before + length;
        length
    }

    /// Tells the context how long this layout is now, when it has flexible
    /// items.
    fn note_flex(&mut self) {
        if let Some(slot) = self.flex {
            let size = self.content.size();
            let along = if self.is_horizontal() { size.x } else { size.y };
            // A row that went on in a new line is measured as one line when
            // it fits there, so it goes back to one line once there is room.
            let one_line = self.lines_before + self.cursor.x - self.max_rect.min.x;
            let now = &mut self.ctx.flex_now[slot];
            now.fixed = along - now.taken;
            if self.lines_before > 0.0 {
                let fixed = one_line - now.taken;
                let least: f32 = now.items.iter().map(|i| i.0).sum();
                if fixed + least <= self.max_rect.width() + 0.5 {
                    now.fixed = fixed;
                }
            }
        }
    }

    /// Adds space that takes a share of what is left of this row or column,
    /// pushing what comes after it to the end. See [`Fill`].
    pub fn spacer(&mut self) {
        Fill::new().show(self, |_| {});
    }

    /// Makes `rect` with `corner` the shape the content of this `Ui` sits
    /// in, for [`Ui::concentric`]. Cards, glass panels and
    /// [`Panel`](crate::prelude::Panel) set it for you.
    pub fn container_shape(&mut self, rect: Rect, corner: impl Into<Corner>) {
        self.container = Some((rect, corner.into()));
    }

    /// Returns corners for `rect` that are concentric with the shape this
    /// `Ui` sits in: each corner shares its center with the container's
    /// corner, so its radius is the container's radius less the inset of
    /// that corner. A radius is never smaller than `minimum`, and without a
    /// container every corner is `minimum`. Corners that come out different
    /// are returned as [`Corner::Each`].
    pub fn concentric(&self, rect: Rect, minimum: f32) -> Corner {
        let Some((outer, corner)) = self.container else { return Corner::Radius(minimum) };
        let radii = match corner {
            Corner::Radius(r) | Corner::Circular(r) => [r; 4],
            Corner::Each(radii) => radii,
            Corner::Capsule => [outer.width().min(outer.height()) * 0.5; 4],
            other => {
                let (r, _) = other.resolve(outer.size());
                [r.x.min(r.y); 4]
            }
        };
        let (l, t) = (rect.min.x - outer.min.x, rect.min.y - outer.min.y);
        let (r, b) = (outer.max.x - rect.max.x, outer.max.y - rect.max.y);
        let insets = [l.max(t), r.max(t), r.max(b), l.max(b)];
        let each: [f32; 4] = std::array::from_fn(|i| (radii[i] - insets[i].max(0.0)).max(minimum));
        if each.iter().all(|&e| (e - each[0]).abs() < 0.01) {
            Corner::Radius(each[0])
        } else {
            Corner::Each(each)
        }
    }

    /// Returns a new id for the next widget, derived from its position in this
    /// layout.
    pub fn next_id(&mut self) -> Id {
        self.auto += 1;
        self.id.with(self.auto)
    }
    /// Derives an id from this `Ui`'s id and `source`.
    pub fn make_id(&self, source: impl Hash) -> Id {
        self.id.with(source)
    }

    /// Returns the width left in this layout.
    pub fn available_width(&self) -> f32 {
        (self.max_rect.max.x - self.cursor.x).max(0.0)
    }
    /// Returns the height left in this layout.
    pub fn available_height(&self) -> f32 {
        (self.max_rect.max.y - self.cursor.y).max(0.0)
    }
    /// Returns the space left in this layout.
    pub fn available(&self) -> Rect {
        Rect { min: self.cursor, max: self.max_rect.max.max(self.cursor) }
    }
    /// Returns the space used so far.
    pub fn used(&self) -> Rect {
        self.content
    }
    /// Returns `true` in a row.
    pub fn is_horizontal(&self) -> bool {
        matches!(self.dir, Dir::Horizontal { .. })
    }

    /// Returns where a child of `size` goes next in a row: the top left of
    /// its line and whether it starts a new line there.
    fn row_slot(&self, size: Vec2) -> (Vec2, bool) {
        let Dir::Horizontal { wrap, .. } = self.dir else {
            return (self.cursor, false);
        };
        let gap = if self.first { 0.0 } else { self.spacing };
        let x = self.cursor.x + gap;
        if wrap && !self.first && x + size.x > self.max_rect.max.x + 0.5 {
            let below = self.line_top + self.line_height() + self.spacing;
            (vec2(self.max_rect.min.x, below), true)
        } else {
            (vec2(x, self.line_top), false)
        }
    }

    /// The height of the current line of a row.
    fn line_height(&self) -> f32 {
        match self.dir {
            Dir::Horizontal { row, .. } => row.max(self.line_tallest),
            Dir::Vertical => 0.0,
        }
    }

    /// Returns where a child that was `size` last frame starts: below the
    /// last one in a column, or after it and centered on the line in a row.
    /// [`Self::allocate`] puts a child of the same size at the same place.
    fn child_start(&self, size: Vec2) -> Vec2 {
        match self.dir {
            Dir::Vertical => self.cursor + vec2(0.0, if self.first { 0.0 } else { self.spacing }),
            Dir::Horizontal { row, .. } => {
                let (at, _) = self.row_slot(size);
                at + vec2(0.0, ((row - size.y) * 0.5).max(0.0))
            }
        }
    }

    /// Notes that a child layout that starts at `at` asked for `ideal`.
    fn child_ideal(&mut self, at: Vec2, ideal: Vec2) {
        self.ideal = self.ideal.max(at + ideal - self.max_rect.min);
    }

    /// Takes space for a widget of `size` and returns where it goes.
    ///
    /// The width is what the widget asks for, up to the width of this
    /// layout: a parent offers its space and a child takes what it needs
    /// within it. A row that runs out of width goes on in a new line below.
    ///
    /// The widget is taken to work at any width it gets, so only its height
    /// counts towards [`Self::minimum`]. A widget that cannot get narrower
    /// uses [`Self::allocate_fixed`], and one that can down to a point
    /// [`Self::allocate_min`].
    pub fn allocate(&mut self, size: Vec2) -> Rect {
        self.allocate_min(size, vec2(0.0, size.y))
    }

    /// Like [`Self::allocate`] for a widget that cannot get narrower than
    /// `size`: its whole size counts towards [`Self::minimum`].
    pub fn allocate_fixed(&mut self, size: Vec2) -> Rect {
        self.allocate_min(size, size)
    }

    /// Like [`Self::allocate`] for a widget that still works when it gets
    /// less than `size`, down to `min`: a slider with a shorter track, text
    /// that wraps or ends in an ellipsis. The smallest size of this layout,
    /// [`Self::minimum`], counts `min` for it.
    pub fn allocate_min(&mut self, size: Vec2, min: Vec2) -> Rect {
        let asked = size;
        let least = min.min(size).max(Vec2::ZERO);
        let size = vec2(size.x.min(self.max_rect.width().max(0.0)), size.y);
        let gap = if self.first { 0.0 } else { self.spacing };
        let r = match self.dir {
            Dir::Vertical => {
                self.cursor.y += gap;
                let free = (self.max_rect.width() - size.x).max(0.0);
                let x = match self.align {
                    Align::Start => self.max_rect.min.x,
                    Align::Center => self.max_rect.min.x + free * 0.5,
                    Align::End => self.max_rect.min.x + free,
                };
                let r = Rect::from_min_size(vec2(x, self.cursor.y), size);
                self.cursor.y += size.y;
                r
            }
            Dir::Horizontal { row, .. } => {
                let (at, new_line) = self.row_slot(size);
                if new_line {
                    self.lines_before += self.cursor.x - self.max_rect.min.x + gap;
                    self.line_top = at.y;
                    self.line_tallest = 0.0;
                }
                let y = at.y + ((row - size.y) * 0.5).max(0.0);
                let r = Rect::from_min_size(vec2(at.x, y), size);
                self.cursor.x = at.x + size.x;
                self.line_tallest = self.line_tallest.max(size.y);
                self.tallest = self.tallest.max(size.y);
                r
            }
        };
        // A column is as wide as its widest child and as long as all of them,
        // a row the other way round; a row that wraps is as wide as its
        // widest child, on as many lines as it takes now.
        match self.dir {
            Dir::Vertical => self.min = vec2(self.min.x.max(least.x), self.min.y + gap + least.y),
            Dir::Horizontal { wrap: false, .. } => {
                self.min = vec2(self.min.x + gap + least.x, self.min.y.max(least.y));
            }
            Dir::Horizontal { wrap: true, .. } => {
                let lines = (r.max.y - self.max_rect.min.y).max(0.0);
                self.min = vec2(self.min.x.max(least.x), self.min.y.max(lines));
            }
        }
        self.first = false;
        self.content = self.content.union(r);
        self.ideal = self.ideal.max(r.min + asked - self.max_rect.min);
        self.note_flex();
        // Whole pixels keep edges and text crisp.
        let p = self.ctx.pixels_per_point;
        let snap = |v: f32| (v * p).round() / p;
        Rect { min: vec2(snap(r.min.x), snap(r.min.y)), max: vec2(snap(r.max.x), snap(r.max.y)) }
    }

    /// Returns the smallest size the content added so far can take with
    /// nothing going out of this layout. Widgets count their own minimum
    /// (see [`Self::allocate_min`]), or the size they asked for when they
    /// cannot shrink. Containers add it up, and the window takes its
    /// minimum size from it unless [`Options::min_size`](crate::Options::min_size)
    /// sets one.
    pub fn minimum(&self) -> Vec2 {
        self.min
    }

    /// Keeps this layout at least `size` large, whatever its content needs:
    /// the minimum of a container that should not get smaller.
    pub fn min_size(&mut self, size: Vec2) {
        self.min = self.min.max(size);
    }

    /// Returns where the next widget will start.
    pub fn next_pos(&self) -> Vec2 {
        let gap = if self.first { 0.0 } else { self.spacing };
        match self.dir {
            Dir::Vertical => vec2(self.max_rect.min.x, self.cursor.y + gap),
            Dir::Horizontal { .. } => vec2(self.cursor.x + gap, self.line_top),
        }
    }

    /// Takes space for a widget of `size` and senses input on it.
    pub fn allocate_response(&mut self, size: Vec2, sense: Sense) -> Response {
        let r = self.allocate(size);
        let id = self.next_id();
        self.interact(id, r, sense)
    }

    /// Like [`Self::allocate_response`] for a widget that still works down
    /// to `min`, see [`Self::allocate_min`].
    pub fn allocate_response_min(&mut self, size: Vec2, min: Vec2, sense: Sense) -> Response {
        let r = self.allocate_min(size, min);
        let id = self.next_id();
        self.interact(id, r, sense)
    }

    /// Whether widgets take input: enabled, on something that has arrived.
    pub(crate) fn live(&self) -> bool {
        self.enabled && !self.still
    }

    /// Senses input on `rect` without taking space.
    pub fn interact(&mut self, id: Id, rect: Rect, sense: Sense) -> Response {
        if !self.live() {
            let mut res = self.ctx.interact(id, rect, self.clip, self.layer, Sense::Hover);
            res.hovered = false;
            res.focused = false;
            self.ctx.drop_access_requests(id);
            return res;
        }
        self.ctx.interact(id, rect, self.clip, self.layer, sense)
    }

    /// Lets `id` take the keyboard focus with Tab, unless this `Ui` is
    /// disabled. Call it every frame the widget is visible.
    pub fn focusable(&mut self, id: Id) {
        if self.live() {
            self.ctx.focusable(id);
        }
    }

    /// Lets the arrow keys and typing reach `id`, a row of a menu, see
    /// [`Context::menu_row`].
    pub(crate) fn menu_row(&mut self, id: Id, rect: Rect, label: &str, selected: bool) {
        if self.live() {
            self.ctx.menu_row(id, rect, label, selected);
        }
    }

    /// Registers `rect` as a scroll area for the wheel on the axes `x` and `y`
    /// and returns the movement it receives. The part outside [`Self::clip`]
    /// does not take the wheel.
    pub fn scroll_wheel(&mut self, id: Id, rect: Rect, x: bool, y: bool) -> Vec2 {
        if !self.live() {
            return Vec2::ZERO;
        }
        let visible = rect.intersect(self.clip);
        self.ctx.scroll_area_axes(id, visible, self.layer, x, y)
    }

    /// Runs `f` as usual, but nothing it adds is shown or reacts. See
    /// [`Context::hidden`]. The widgets still take space in this layout.
    pub fn hidden<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> R {
        let saved = self.ctx.enter_hidden();
        let out = f(self);
        self.ctx.leave_hidden(saved);
        out
    }

    /// Makes the space used so far at least `size`, measured from the top left.
    pub fn reserve(&mut self, size: Vec2) {
        self.content.max = self.content.max.max(self.max_rect.min + size);
        match self.dir {
            Dir::Vertical => self.cursor.y = self.cursor.y.max(self.content.max.y),
            Dir::Horizontal { .. } => self.cursor.x = self.cursor.x.max(self.content.max.x),
        }
        self.note_flex();
    }

    /// Adds an empty gap of `amount` points.
    pub fn space(&mut self, amount: f32) {
        match self.dir {
            Dir::Vertical => self.cursor.y += amount,
            Dir::Horizontal { .. } => self.cursor.x += amount,
        }
        self.content.max = self.content.max.max(vec2(
            if self.is_horizontal() { self.cursor.x } else { self.content.max.x },
            if self.is_horizontal() { self.content.max.y } else { self.cursor.y },
        ));
        self.note_flex();
    }

    /// Returns a painter on this `Ui`'s layer, with its clip, mask and opacity.
    pub fn painter(&mut self) -> Painter<'_> {
        let (l, c, m, o) = (self.layer, self.clip, self.mask, self.opacity);
        let o = if self.enabled { o } else { o * 0.4 };
        let mut p = self.ctx.painter(l, c);
        p.mask = m;
        p.opacity = o;
        p
    }

    /// Lays out `text` in `style`. The result can be painted and measured.
    pub fn layout_text(&mut self, text: &str, style: &TextStyle) -> Rc<TextLayout> {
        self.ctx.text.layout(text, style)
    }

    /// Adds a widget, such as [`Button`](crate::prelude::Button) or
    /// [`Slider`](crate::prelude::Slider).
    pub fn add(&mut self, widget: impl Widget) -> Response {
        widget.ui(self)
    }

    /// Describe an element for screen readers. `None` while none is listening.
    ///
    /// ```
    /// # use rust_glass::prelude::*;
    /// # use rust_glass::accessibility::Role;
    /// # fn f(ui: &mut Ui, r: Response, on: bool) {
    /// if let Some(n) = ui.access(r.id, Role::Switch, r.rect) {
    ///     n.label("Airplane mode").toggled(on);
    /// }
    /// # }
    /// ```
    pub fn access(&mut self, id: Id, role: Role, rect: Rect) -> Option<&mut Node> {
        let enabled = self.enabled;
        let n = self.ctx.access_node(id, role, rect, self.layer)?;
        n.disabled = !enabled;
        Some(n)
    }

    /// Runs `f` with widgets enabled or disabled.
    pub fn add_enabled<R>(&mut self, enabled: bool, f: impl FnOnce(&mut Ui) -> R) -> R {
        let old = self.enabled;
        self.enabled &= enabled;
        let r = f(self);
        self.enabled = old;
        r
    }

    // ----- containers -----

    pub(crate) fn size_of(&mut self, id: Id) -> Vec2 {
        match self.ctx.try_get::<SizeMem>(id) {
            Some(s) => s.0,
            None => {
                self.ctx.request_relayout();
                Vec2::ZERO
            }
        }
    }
    pub(crate) fn remember(&mut self, id: Id, size: Vec2) {
        let old = self.ctx.try_get::<SizeMem>(id).map(|s| s.0);
        if old.is_none_or(|o| (o - size).length() > 0.5) {
            if old.is_some() {
                self.ctx.request_repaint();
            }
            self.ctx.set(id, SizeMem(size));
        } else {
            self.ctx.set(id, SizeMem(old.unwrap()));
        }
    }

    /// Lays out the widgets added in `f` side by side, centered vertically.
    pub fn horizontal<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> R {
        self.row(Align::Start, f)
    }
    /// Like [`Self::horizontal`], centered in the available width.
    pub fn horizontal_centered<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> R {
        self.row(Align::Center, f)
    }
    /// Like [`Self::horizontal`], pushed to the right edge.
    pub fn horizontal_right<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> R {
        self.row(Align::End, f)
    }

    /// A row whose children go on in a new line when they run out of width,
    /// the way a stack falls back to a layout that fits. Its lines are as
    /// high as its tallest child, measured in the frame before.
    fn row<R>(&mut self, align: Align, f: impl FnOnce(&mut Ui) -> R) -> R {
        let id = self.next_id();
        let prev = self.size_of(id);
        let row = self.size_of(id.with("line")).y;
        let start = self.child_start(prev);
        // A row in a row wraps within the line of the outer one.
        let avail = match self.dir {
            Dir::Vertical => self.available_width(),
            Dir::Horizontal { .. } => self.max_rect.max.x - start.x,
        }
        .max(0.0);
        let x = match align {
            Align::Start => start.x,
            Align::Center => start.x + ((avail - prev.x) * 0.5).max(0.0),
            Align::End => start.x + (avail - prev.x).max(0.0),
        };
        // Lines wrap at the full width, wherever the row is aligned: a
        // centered row is never narrower than its widest line.
        let max = Rect { min: vec2(x, start.y), max: vec2(x + avail, self.max_rect.max.y) };
        let mut ui = self.sub(id, max, Dir::Horizontal { row, wrap: true });
        ui.align = Align::Start;
        let out = f(&mut ui);
        let used = ui.content.size();
        let tallest = ui.tallest;
        let ideal = ui.ideal;
        let least = ui.min;
        self.child_ideal(max.min, ideal);
        self.remember(id, used);
        self.remember(id.with("line"), vec2(0.0, tallest));
        let taken = match (align, self.dir) {
            (Align::Start, _) | (_, Dir::Horizontal { .. }) => used,
            _ => vec2(avail, used.y),
        };
        self.allocate_min(taken, least);
        out
    }

    /// Stacks the widgets added in `f` in a column of `width` points.
    pub fn vertical<R>(&mut self, width: f32, f: impl FnOnce(&mut Ui) -> R) -> R {
        let id = self.next_id();
        let width = width.min(self.max_rect.width()).max(0.0);
        let prev = self.size_of(id);
        let start = self.child_start(vec2(width, prev.y));
        let max = Rect { min: start, max: vec2(start.x + width, self.max_rect.max.y) };
        let (out, used, least) = self.column(id, max, f);
        self.allocate_min(vec2(width, used.y), least);
        out
    }

    /// Lays out `f` in a column in `max` and remembers the size it used for
    /// the next frame. Returns the size it used and its minimum.
    fn column<R>(&mut self, id: Id, max: Rect, f: impl FnOnce(&mut Ui) -> R) -> (R, Vec2, Vec2) {
        let mut ui = self.sub(id, max, Dir::Vertical);
        let out = f(&mut ui);
        let used = ui.content.size();
        let (ideal, least) = (ui.ideal, ui.min);
        self.child_ideal(max.min, ideal);
        self.remember(id, used);
        (out, used, least)
    }

    /// Takes space for a child placed by its parent, so this layout's own
    /// alignment does not move it.
    fn allocate_placed(&mut self, size: Vec2, min: Vec2) -> Rect {
        let align = std::mem::replace(&mut self.align, Align::Start);
        let r = self.allocate_min(size, min);
        self.align = align;
        r
    }

    /// Stacks the widgets added in `f` in a column at most `max_width` points
    /// wide, centered in the available width. Use it for a readable column in
    /// a wide window; a [`ScrollArea`](crate::prelude::ScrollArea) around it
    /// keeps its scroll bar at the edge of the window.
    pub fn with_max_width<R>(&mut self, max_width: f32, f: impl FnOnce(&mut Ui) -> R) -> R {
        let id = self.next_id();
        let avail = self.available_width();
        let width = avail.min(max_width).max(0.0);
        let prev = self.size_of(id);
        let start = match self.dir {
            Dir::Horizontal { .. } => self.child_start(vec2(width, prev.y)),
            Dir::Vertical => self.child_start(prev) + vec2((avail - width) * 0.5, 0.0),
        };
        let max = Rect { min: start, max: vec2(start.x + width, self.max_rect.max.y) };
        let (out, used, least) = self.column(id, max, f);
        self.allocate_placed(vec2(if self.is_horizontal() { width } else { avail }, used.y), least);
        out
    }

    /// Stacks the widgets added in `f` in a column as wide as they need, placed
    /// like a single widget. Returns the result of `f` and the rectangle used.
    pub fn scope<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> (R, Rect) {
        let id = self.next_id();
        self.scope_id(id, f)
    }

    /// Like [`Self::scope`] with an id of your own, so the state of the widgets
    /// inside follows the content when it moves in the layout.
    pub fn scope_id<R>(&mut self, id: Id, f: impl FnOnce(&mut Ui) -> R) -> (R, Rect) {
        let prev = self.size_of(id);
        let start = self.child_start(prev);
        let max = Rect { min: start, max: self.max_rect.max.max(start) };
        let (out, used, least) = self.column(id, max, f);
        (out, self.allocate_placed(used, least))
    }

    /// Splits the width into `columns` columns of equal width with `gap` between
    /// them. `f` is called once per column with its index.
    pub fn grid(&mut self, columns: usize, gap: f32, mut f: impl FnMut(&mut Ui, usize)) {
        let n = columns;
        let id = self.next_id();
        if n == 0 {
            return;
        }
        let w = ((self.available_width() - gap * (n as f32 - 1.0)) / n as f32).max(1.0);
        let g = if self.first { 0.0 } else { self.spacing };
        let top = self.cursor.y + g;
        let left = self.cursor.x;
        let mut h: f32 = 0.0;
        let mut least = Vec2::ZERO;
        for i in 0..n {
            let min = vec2(left + i as f32 * (w + gap), top);
            let max = Rect { min, max: vec2(min.x + w, self.max_rect.max.y) };
            let mut ui = self.sub(id.with(i), max, Dir::Vertical);
            f(&mut ui, i);
            h = h.max(ui.content.height());
            least = least.max(ui.min);
        }
        let gaps = gap * (n as f32 - 1.0);
        self.allocate_min(vec2(w * n as f32 + gaps, h), vec2(least.x * n as f32 + gaps, least.y));
    }

    /// Insets the widgets added in `f` by `padding` on each side.
    pub fn padded<R>(&mut self, padding: Vec2, f: impl FnOnce(&mut Ui) -> R) -> R {
        let pad = padding;
        let id = self.next_id();
        let gap = if self.first || self.is_horizontal() { 0.0 } else { self.spacing };
        let start = self.cursor + vec2(0.0, gap);
        let max = Rect { min: start + pad, max: vec2(self.max_rect.max.x - pad.x, self.max_rect.max.y) };
        let mut ui = self.sub(id, max, Dir::Vertical);
        let out = f(&mut ui);
        let used = ui.content.size();
        let ideal = ui.ideal + pad;
        let least = ui.min + pad * 2.0;
        self.child_ideal(max.min, ideal);
        self.allocate_min(vec2(self.available_width(), used.y + pad.y * 2.0), least);
        out
    }

    /// Lays out the widgets added in `f` at the bottom of this layout, as
    /// high as they need, and leaves the space above them to what comes
    /// after: a footer under a list. Call it before the content above, so
    /// that content knows the height it has, and put content that may not
    /// fit in a [`ScrollArea`](crate::prelude::ScrollArea).
    ///
    /// ```
    /// # use rust_glass::prelude::*;
    /// # fn f(ui: &mut Ui) {
    /// ui.bottom(|ui| ui.caption("Footer"));
    /// ScrollArea::new().show(ui, |ui| {
    ///     ui.label("Content above the footer");
    /// });
    /// # }
    /// ```
    pub fn bottom<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> R {
        let id = self.next_id();
        let h = self.size_of(id).y;
        let top = (self.max_rect.max.y - h).max(self.next_pos().y);
        let rect = Rect { min: vec2(self.max_rect.min.x, top), max: self.max_rect.max };
        let mut ui = self.sub(id, rect, Dir::Vertical);
        let out = f(&mut ui);
        let used = ui.content.size();
        let least = ui.min;
        self.remember(id, used);
        self.max_rect.max.y = (top - self.spacing).max(self.cursor.y);
        // The footer needs its own room below what comes above it.
        self.min = vec2(self.min.x.max(least.x), self.min.y + least.y + self.spacing);
        out
    }

    /// Lays out the widgets added in `f` in `rect`, without taking space here.
    pub fn in_rect<R>(&mut self, id: impl Hash, rect: Rect, f: impl FnOnce(&mut Ui) -> R) -> R {
        self.in_rect_sized(id, rect, f).0
    }

    /// Like [`Self::in_rect`], and also returns the size used.
    pub fn in_rect_sized<R>(&mut self, id: impl Hash, rect: Rect, f: impl FnOnce(&mut Ui) -> R) -> (R, Vec2) {
        let (out, used, _) = self.in_rect_measured(id, rect, f);
        (out, used)
    }

    /// Like [`Self::in_rect_sized`], and also returns the minimum of the
    /// content, see [`Self::minimum`].
    pub(crate) fn in_rect_measured<R>(
        &mut self,
        id: impl Hash,
        rect: Rect,
        f: impl FnOnce(&mut Ui) -> R,
    ) -> (R, Vec2, Vec2) {
        let id = self.id.with(id);
        let mut ui = self.sub(id, rect, Dir::Vertical);
        let out = f(&mut ui);
        (out, ui.content.size(), ui.min)
    }

    /// Lays out the widgets added in `f` side by side in `rect`, centered on its
    /// height.
    pub fn row_in_rect<R>(&mut self, id: impl Hash, rect: Rect, f: impl FnOnce(&mut Ui) -> R) -> R {
        let id = self.id.with(id);
        self.row_sized(id, rect, f).0
    }

    pub(crate) fn row_sized<R>(&mut self, id: Id, r: Rect, f: impl FnOnce(&mut Ui) -> R) -> (R, Vec2) {
        let (out, used, _) = self.row_measured(id, r, f);
        (out, used)
    }

    /// Like [`Self::row_sized`], and also returns the minimum of the content.
    pub(crate) fn row_measured<R>(
        &mut self,
        id: Id,
        r: Rect,
        f: impl FnOnce(&mut Ui) -> R,
    ) -> (R, Vec2, Vec2) {
        let mut ui = self.sub(id, r, Dir::Horizontal { row: r.height(), wrap: false });
        let out = f(&mut ui);
        (out, ui.content.size().max(ui.ideal), ui.min)
    }

    /// Groups the widgets added in `f` on a rounded, nearly opaque card, for
    /// content. Floating controls use [`Ui::glass_panel`].
    pub fn card<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> R {
        self.backed(
            Corner::Radius(20.0),
            |ui, _, r, corner| {
                let dark = ui.surface.darkness() > 0.5;
                let fill = if dark { Color::gray(0.13).alpha(0.88) } else { Color::white(0.86) };
                ui.painter().fill(r, corner, fill);
                None
            },
            f,
        )
    }

    /// Groups the widgets added in `f` on a glass panel that sizes itself to the
    /// content.
    pub fn glass_panel<R>(&mut self, material: Material, f: impl FnOnce(&mut Ui) -> R) -> R {
        self.backed(
            Corner::Radius(24.0),
            |ui, id, r, corner| Some(ui.glass(id, r, corner, material, false)),
            f,
        )
    }

    /// Lays out `f` on a full width backing that `paint` draws at the size the
    /// content had last frame. `paint` may return the surface the content sits
    /// on.
    fn backed<R>(
        &mut self,
        corner: Corner,
        paint: impl FnOnce(&mut Ui, Id, Rect, Corner) -> Option<Surface>,
        f: impl FnOnce(&mut Ui) -> R,
    ) -> R {
        let id = self.next_id();
        let w = self.available_width();
        let gap = if self.first || self.is_horizontal() { 0.0 } else { self.spacing };
        let start = self.cursor + vec2(0.0, gap);
        let h = self.size_of(id.with("card")).y;
        let surface = paint(self, id, Rect::from_min_size(start, vec2(w, h)), corner);
        let max = Rect { min: start + vec2(18.0, 16.0), max: vec2(start.x + w - 18.0, self.max_rect.max.y) };
        let mut ui = self.sub(id, max, Dir::Vertical);
        ui.container = Some((Rect::from_min_size(start, vec2(w, h)), corner));
        // What does not fit across stays inside the card. It grows down with
        // its content, so it does not clip there.
        ui.clip = ui.clip.intersect(Rect { min: vec2(start.x, -1e6), max: vec2(start.x + w, 1e6) });
        if let Some(surface) = surface {
            ui.surface = surface;
        }
        let out = f(&mut ui);
        let used = ui.content.height() + 32.0;
        let least = ui.min + vec2(36.0, 32.0);
        self.remember(id.with("card"), vec2(w, used));
        self.allocate_min(vec2(w, used), least);
        out
    }

    /// Paints an adaptive glass element and returns the surface for content on
    /// it.
    pub fn glass(
        &mut self,
        id: Id,
        rect: Rect,
        corner: impl Into<Corner>,
        material: Material,
        adaptive: bool,
    ) -> Surface {
        let mut g = Glass::new(rect, corner, material);
        let a = self.ctx.prepare_glass(id, &mut g, adaptive);
        self.painter().glass(&g);
        a.surface()
    }

    // ----- text -----

    /// Adds text in the body size.
    pub fn label(&mut self, text: &str) -> Response {
        let c = self.surface.text_color();
        self.styled_text(text, TextStyle::new(self.ctx.theme.body_size), c)
    }
    /// Adds less important text in the body size.
    pub fn secondary(&mut self, text: &str) -> Response {
        let c = self.surface.secondary_color();
        self.styled_text(text, TextStyle::new(self.ctx.theme.body_size), c)
    }
    /// Adds small, less important text.
    pub fn caption(&mut self, text: &str) -> Response {
        let c = self.surface.secondary_color();
        self.styled_text(text, TextStyle::new(self.ctx.theme.caption_size), c)
    }
    /// Adds bold text in the body size.
    pub fn strong(&mut self, text: &str) -> Response {
        let c = self.surface.text_color();
        self.styled_text(text, TextStyle::new(self.ctx.theme.body_size).weight(Weight::Semibold), c)
    }
    /// Adds a large title.
    pub fn heading(&mut self, text: &str) -> Response {
        let c = self.surface.text_color();
        let st = TextStyle::new(self.ctx.theme.title_size).weight(Weight::Bold);
        self.text_role(text, st, c, Role::Heading)
    }
    /// Adds a smaller title.
    pub fn subheading(&mut self, text: &str) -> Response {
        let c = self.surface.text_color();
        self.styled_text(text, TextStyle::new(17.0).weight(Weight::Semibold), c)
    }

    /// Adds text in `style` and `color`.
    pub fn styled_text(&mut self, text: &str, style: TextStyle, color: Color) -> Response {
        self.text_role(text, style, color, Role::Label)
    }

    fn text_role(&mut self, text: &str, mut st: TextStyle, c: Color, role: Role) -> Response {
        // Text takes the width it is offered: it wraps in a column and in a
        // row that goes on in new lines, and ends in an ellipsis in a row of
        // a fixed height.
        if st.wrap.is_none() && st.truncate.is_none() {
            match self.dir {
                Dir::Horizontal { wrap: false, .. } => st.truncate = Some(self.available_width()),
                _ => st.wrap = Some(self.max_rect.width().max(10.0)),
            }
        }
        let l = self.layout_text(text, &st);
        let least = vec2(self.text_min_width(text, &st).min(l.size.x), l.size.y);
        let r = self.allocate_min(l.size, least);
        self.painter().text(r.min, &l, c);
        let id = self.next_id();
        if let Some(n) = self.access(id, role, r) {
            n.label(text);
        }
        let mut res = Response::idle(id, r, self.ctx.input.pointer);
        res.hovered = !self.ctx.is_hidden() && self.ctx.input.pointer.is_some_and(|p| r.contains(p));
        res
    }

    /// The narrowest `text` in `st` gets with nothing going out of its
    /// layout: its longest word when it wraps, its first letter and an
    /// ellipsis when it is cut short, and all of it on one line otherwise.
    pub fn text_min_width(&mut self, text: &str, st: &TextStyle) -> f32 {
        let one_line = TextStyle { wrap: None, truncate: None, ..*st };
        if st.truncate.is_some() {
            // The first letter and the ellipsis, without a heap allocation.
            let mut buf = [0u8; 8];
            let first = text.chars().next().map_or(0, |c| c.encode_utf8(&mut buf).len());
            let len = first + '…'.encode_utf8(&mut buf[first..]).len();
            let short = std::str::from_utf8(&buf[..len]).unwrap_or("…");
            return self.layout_text(short, &one_line).size.x;
        }
        if st.wrap.is_some() {
            let longest = text.split_whitespace().max_by_key(|w| w.chars().count()).unwrap_or("");
            return self.layout_text(longest, &one_line).size.x;
        }
        self.layout_text(text, &one_line).size.x
    }

    /// Adds a thin line across the layout direction.
    pub fn separator(&mut self) {
        let c = self.surface.separator_color();
        match self.dir {
            Dir::Vertical => {
                let w = self.available_width();
                let mut r = self.allocate_min(vec2(w, 1.0), vec2(0.0, 1.0));
                r.min.x += self.separator_inset;
                r.max.x -= self.separator_inset;
                self.painter().fill(r, 0.0, c);
            }
            Dir::Horizontal { .. } => {
                let h = self.line_height().max(20.0) * 0.6;
                let r = self.allocate_fixed(vec2(1.0, h));
                self.painter().fill(r, 0.0, c);
            }
        }
    }

    /// Draws the keyboard focus ring around `rect` while `id` has focus from the
    /// keyboard.
    pub fn focus_ring(&mut self, id: Id, rect: Rect, corner: impl Into<Corner>) {
        if self.ctx.shows_focus(id) {
            let c = self.ctx.theme.accent;
            self.painter().stroke(rect.expand(3.5), corner, 2.5, c.alpha(0.85));
        }
    }
}
