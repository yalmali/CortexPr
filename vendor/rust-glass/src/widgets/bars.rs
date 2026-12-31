//! Bars at the edges of a screen: a navigation bar whose title takes over
//! from a large title as it scrolls away, and a toolbar of glass buttons and a
//! search field. Sizes and timing are measured on iOS 27 Mail at 3x.

use std::ops::Range;

use crate::accessibility::Role;
use crate::animation::Tuning;
use crate::color::Color;
use crate::context::{Context, Cursor, Id, Order, Response, Sense};
use crate::geometry::{Rect, Vec2, vec2};
use crate::icon::Icon;
use crate::input::Key;
use crate::material::{Corner, Glass};
use crate::paint::Feather;
use crate::theme::Surface;
use crate::ui::{Ui, Widget};
use crate::widgets::menu::MenuItem;
use crate::widgets::popup::{GlassIcon, GlassSource, SOURCE_ICONS, popup_from};
use crate::widgets::press::{PressEffect, shared_press};
use crate::widgets::text_edit::TextEdit;

/// Height of the glass buttons in a navigation bar.
const NAV_ITEM: f32 = 44.0;
/// Space between the edge of the screen and the bar buttons.
const NAV_MARGIN: f32 = 16.0;
/// Space between two bar buttons.
const GAP: f32 = 11.0;
/// How far the scroll edge reaches below the bar buttons.
const EDGE_BELOW: f32 = 10.0;
/// Height of the glass in a toolbar.
const TOOL_ITEM: f32 = 48.0;
/// Space between the toolbar and the sides and bottom of the screen.
const TOOL_MARGIN: f32 = 28.0;
/// Most items a bar keeps a rectangle for.
const MAX_ITEMS: usize = SOURCE_ICONS;
/// Room an icon takes in a group of items on one piece of glass, and how much
/// less the first and the last one take. Measured on iOS 27 Calendar and
/// Photos: icons 54 to 61 points apart, 22 to 28 from the ends of the glass.
const GROUP_ITEM: f32 = 57.0;
const GROUP_END: f32 = 3.5;
/// Narrowest a toolbar search field gets before it becomes a round button.
const SEARCH_MIN: f32 = 140.0;

/// What a bar button shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BarItem<'a> {
    /// A round button with an icon.
    Icon(Icon),
    /// A capsule with a text label.
    Text(&'a str),
    /// A search field that takes the room the other items leave. It reports a
    /// click like a button; open your search when it does.
    Search(&'a str),
    /// Room that pushes the items around it apart, as in the Select mode of
    /// iOS 27 Mail, where the toolbar has a button at each end and one in
    /// the middle. Spacers share the room a search field leaves. They draw
    /// nothing, and a navigation bar ignores them.
    Spacer,
}

/// What happened in a bar this frame.
#[derive(Clone, Copy, Debug)]
pub struct BarResponse {
    /// The back button was clicked.
    pub back: bool,
    /// Index of the item that was clicked.
    pub clicked: Option<usize>,
    /// Bottom of the bar's scroll edge, or top of a toolbar. Content behind it
    /// is covered.
    pub edge: f32,
    /// The toolbar's search is open: show results in place of the content.
    pub searching: bool,
    rects: [Rect; MAX_ITEMS],
    sources: [Option<GlassSource>; MAX_ITEMS],
    count: usize,
}

impl BarResponse {
    fn new(edge: f32) -> Self {
        Self {
            back: false,
            clicked: None,
            edge,
            searching: false,
            rects: [Rect::NOTHING; MAX_ITEMS],
            sources: [None; MAX_ITEMS],
            count: 0,
        }
    }
    fn push(&mut self, rect: Rect, source: Option<GlassSource>) {
        if self.count < MAX_ITEMS {
            self.rects[self.count] = rect;
            self.sources[self.count] = source;
            self.count += 1;
        }
    }
    /// Rectangle of item `index`, in the order they were given. The back
    /// button is not counted.
    pub fn item(&self, index: usize) -> Option<Rect> {
        (index < self.count).then(|| self.rects[index])
    }
    /// The glass of item `index`, for a [`Sheet`](crate::widgets::sheet::Sheet)
    /// or another overlay that grows out of the button and takes over its
    /// glass. `None` for an item in the overflow menu or one that is hidden.
    pub fn source(&self, index: usize) -> Option<GlassSource> {
        self.sources.get(index).copied().flatten().filter(|_| index < self.count)
    }
}

/// The large title at the top of a scrolling screen, with an optional line
/// below it. Put it first in the scroll area under a [`NavigationBar`] and
/// pass its rectangle to [`NavigationBar::large_title`], so the bar shows
/// the title once this one scrolls away.
///
/// ```
/// # use rust_glass::prelude::*;
/// # fn f(ui: &mut Ui) {
/// let title = ui.add(LargeTitle::new("Inbox").subtitle("12 Unread"));
/// # }
/// ```
pub struct LargeTitle<'a> {
    title: &'a str,
    subtitle: Option<&'a str>,
}

impl<'a> LargeTitle<'a> {
    /// Height the title takes, from the bottom of the bar buttons to just
    /// above the first row of content.
    pub const HEIGHT: f32 = 88.0;

    /// Creates a large title.
    pub fn new(title: &'a str) -> Self {
        Self { title, subtitle: None }
    }
    /// Adds a smaller line in the secondary color below the title.
    pub fn subtitle(mut self, subtitle: &'a str) -> Self {
        self.subtitle = Some(subtitle);
        self
    }
}

impl Widget for LargeTitle<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        // The title's baseline 54 points below the bar buttons, and the line
        // below it 22 points lower. Fonts come from the theme's typography.
        let fonts = ui.ctx.theme.typography;
        let title = ui.layout_text(self.title, &fonts.large_title);
        let size = vec2(ui.available_width(), Self::HEIGHT);
        let rect = ui.allocate_min(size, vec2(title.size.x, Self::HEIGHT));
        let color = ui.surface.text_color();
        ui.painter().text(vec2(rect.min.x, rect.min.y + 54.0 - title.baseline), &title, color);
        if let Some(subtitle) = self.subtitle {
            let line = ui.layout_text(subtitle, &fonts.large_subtitle);
            let color = ui.surface.secondary_color();
            ui.painter().text(vec2(rect.min.x, rect.min.y + 76.0 - line.baseline), &line, color);
        }
        let id = ui.next_id();
        if let Some(n) = ui.access(id, Role::Heading, rect) {
            n.label(self.title);
        }
        Response::idle(id, rect, ui.ctx.input.pointer)
    }
}

/// The bar at the top of a screen: a back button, buttons at the trailing
/// edge, and a title that appears once the large title below has scrolled
/// under the bar buttons. Content under the bar is covered by a scroll edge that
/// fades in as soon as something scrolls beneath it, frosted in the color of
/// the background and cut straight 10 points below the buttons.
///
/// Draw it after the content, so it sits on top.
///
/// ```
/// # use rust_glass::prelude::*;
/// # fn f(ctx: &mut Context, screen: Rect, large_title: Rect) {
/// let bar = NavigationBar::new("inbox bar")
///     .back(true)
///     .title("Inbox")
///     .trailing(&[BarItem::Text("Select"), BarItem::Icon(Icon::Ellipsis)])
///     .large_title(large_title)
///     .show(ctx, screen);
/// if bar.back {
///     // Go back.
/// }
/// # }
/// ```
pub struct NavigationBar<'a> {
    id: Id,
    back: bool,
    title: &'a str,
    subtitle: Option<&'a str>,
    trailing: &'a [BarItem<'a>],
    large_title: Option<Rect>,
    scrolled: bool,
    top_inset: f32,
    edge_color: Option<Color>,
    screen_corner: f32,
    joined: u8,
}

impl<'a> NavigationBar<'a> {
    /// Creates an empty bar.
    pub fn new(id: impl std::hash::Hash) -> Self {
        Self {
            id: Id::new(("navigation bar", Id::new(id).0)),
            back: false,
            title: "",
            subtitle: None,
            trailing: &[],
            large_title: None,
            scrolled: false,
            top_inset: NAV_MARGIN,
            edge_color: None,
            screen_corner: 0.0,
            joined: 0,
        }
    }
    /// Shows a round back button at the leading edge.
    pub fn back(mut self, on: bool) -> Self {
        self.back = on;
        self
    }
    /// Sets the title shown in the bar.
    pub fn title(mut self, title: &'a str) -> Self {
        self.title = title;
        self
    }
    /// Adds a smaller line below the title.
    pub fn subtitle(mut self, subtitle: &'a str) -> Self {
        self.subtitle = Some(subtitle);
        self
    }
    /// Sets the buttons at the trailing edge, from left to right.
    pub fn trailing(mut self, items: &'a [BarItem<'a>]) -> Self {
        self.trailing = items;
        self
    }
    /// Puts these items on one piece of glass, such as `0..2` for the first
    /// two, as iOS 27 Calendar does with the buttons in its bars. Only icons
    /// and texts join a group. A press lights the whole group, and a menu or
    /// sheet that opens from one of its items grows out of the whole glass.
    pub fn group(mut self, items: Range<usize>) -> Self {
        self.joined |= join(items);
        self
    }
    /// Where the [`LargeTitle`] is this frame. The bar shows its own title
    /// and the scroll edge once the large title has gone under the bar
    /// buttons. Without a
    /// large title the bar title always shows.
    pub fn large_title(mut self, rect: Rect) -> Self {
        self.large_title = Some(rect);
        self
    }
    /// Tells the bar that content has scrolled under it, for screens without
    /// a large title.
    pub fn scrolled(mut self, scrolled: bool) -> Self {
        self.scrolled = scrolled;
        self
    }
    /// Space above the buttons. The default is 16; on a phone it is the
    /// height of the status bar.
    pub fn top_inset(mut self, inset: f32) -> Self {
        self.top_inset = inset;
        self
    }

    /// Sets the color of the scroll edge. Use the color behind your content;
    /// the default is the theme's background color.
    pub fn edge_color(mut self, color: Color) -> Self {
        self.edge_color = Some(color);
        self
    }

    /// Corner radius of the screen, so the scroll edge follows its rounded
    /// top corners. The default is 0.
    pub fn screen_corner(mut self, radius: f32) -> Self {
        self.screen_corner = radius;
        self
    }

    /// Shows the bar across the top of `screen`.
    pub fn show(self, ctx: &mut Context, screen: Rect) -> BarResponse {
        let id = self.id;
        let top = screen.min.y + self.top_inset;
        let edge = top + NAV_ITEM + EDGE_BELOW;
        let mut response = BarResponse::new(edge);
        let layer = ctx.layer(id, Order::Bar);

        // The scroll edge comes in when the large title has gone under it,
        // and the title follows it in. iOS 27 Mail at 60 fps: the edge takes
        // about 6 frames, the title blurs in over the next 10, its second
        // line a few frames behind.
        // Measured: the handover starts when the bottom of the large title,
        // where the first row begins, passes the bottom of the bar buttons.
        let under = match self.large_title {
            Some(r) => r.max.y <= top + NAV_ITEM,
            None => self.scrolled,
        };
        let cover = ctx.animate_bool(id.with("edge"), under, Tuning::new(0.12, 1.0));
        let title_on = match self.large_title {
            Some(_) => under && cover > 0.6,
            None => true,
        };
        let title = ctx.animate_bool(id.with("title"), title_on, Tuning::new(0.2, 1.0));
        let second = ctx.animate_bool(id.with("subtitle"), title_on && title > 0.4, Tuning::new(0.2, 1.0));

        let band = Rect { min: screen.min, max: vec2(screen.max.x, edge) };
        let background = self.edge_color.unwrap_or(ctx.theme.background_color());
        if cover > 0.001 {
            let mut p = ctx.painter(layer, screen);
            let mask = match self.screen_corner {
                r if r > 0.0 => p.add_mask(screen, r, false, Feather::default()),
                _ => 0,
            };
            // Content shows through about 6 percent at the top and 13 at the
            // edge, softened.
            p.with_mask(mask, |p| {
                p.blur(band, 0.0, 6.0 * cover);
                let (top, bottom) = (background.alpha(0.94 * cover), background.alpha(0.86 * cover));
                p.gradient(band, 0.0, top, bottom, vec2(0.0, 1.0));
            });
        }
        ctx.interact(id.with("block"), band, screen, layer, Sense::Hover);

        let mut x = screen.min.x + NAV_MARGIN;
        if self.back {
            let rect = Rect::from_min_size(vec2(x, top), Vec2::splat(NAV_ITEM));
            let back = BarItem::Icon(Icon::ChevronLeft);
            response.back = bar_button(ctx, layer, id.with("back"), rect, back, 1.0, 1.0).0;
            x = rect.max.x + 12.0;
        }

        // Trailing items, laid out from the right edge. Those that do not
        // fit before the back button go into an overflow menu, from the one
        // furthest from the edge.
        let row = Row::new(ctx, self.trailing, self.joined, NAV_ITEM);
        let n = row.items.len();
        let edge_x = screen.max.x - NAV_MARGIN;
        let room = edge_x - x;
        let first = (0..n).find(|&i| row.total(i..n) + row.more(i..n) <= room + 0.5).unwrap_or(n);
        let fit = first..n;
        let mut right = edge_x;
        let mut rects = [Rect::NOTHING; MAX_ITEMS];
        for i in fit.clone().rev() {
            right -= row.gap(&fit, i);
            let width = row.width(&fit, i);
            rects[i] = Rect::from_min_size(vec2(right - width, top), vec2(width, NAV_ITEM));
            right -= width;
        }
        if !fit.is_empty() {
            right -= GAP;
        }
        let more = (first > 0).then(|| {
            let rect = Rect::from_min_size(vec2(right - NAV_ITEM, top), Vec2::splat(NAV_ITEM));
            right -= NAV_ITEM + GAP;
            rect
        });
        let mut sources = [None; MAX_ITEMS];
        let mut i = first;
        while i < n {
            let run = row.run(&fit, i);
            i = run.end;
            if row.items[run.start] == BarItem::Spacer {
                continue;
            }
            let cells = row.cells(&fit, run.clone(), &rects, id);
            let (clicked, _, source) = bar_glass(ctx, layer, &cells, 1.0, 1.0, true);
            for (cell, j) in cells.iter().zip(run.clone()) {
                sources[j] = Some(source.starting_at(cell.center()));
            }
            response.clicked = clicked.map(|c| run.start + c).or(response.clicked);
        }
        if let Some(rect) = more {
            let hidden: Vec<(usize, BarItem)> = row.items.iter().copied().enumerate().take(first).collect();
            if let Some(i) = overflow(ctx, layer, id.with("more"), rect, 1.0, &hidden) {
                response.clicked = Some(i);
            }
            for r in rects.iter_mut().take(first) {
                *r = rect;
            }
        }
        for (r, source) in rects.iter().zip(sources).take(n) {
            response.push(*r, source);
        }

        // The title, 17 point bold with its baseline a little above the
        // middle of the buttons, and a 12 point line below it.
        if title > 0.002 && !self.title.is_empty() {
            let center = top + NAV_ITEM * 0.5;
            // Room for the blur to spread above and below.
            let room = Rect { min: vec2(x - 12.0, top - 12.0), max: vec2(right, top + NAV_ITEM + 12.0) };
            let color = ctx.theme.text_color();
            let secondary = Surface::Content { dark: ctx.theme.dark }.secondary_color();
            let fit = (right - x).max(0.0);
            let main = ctx.text.layout(self.title, &ctx.theme.typography.bar_title.truncate(fit));
            let baseline = if self.subtitle.is_some() { center - 4.7 } else { center + 6.0 };
            let at = vec2(x, baseline - main.baseline);
            let mut p = ctx.painter(layer, room);
            p.opacity = title;
            p.text_blurred(at, &main, color, 6.0 * (1.0 - title));
            if let Some(line) = self.subtitle {
                let line = ctx.text.layout(line, &ctx.theme.typography.bar_subtitle.truncate(fit));
                let at = vec2(x, baseline + 19.7 - line.baseline);
                let mut p = ctx.painter(layer, room);
                p.opacity = second;
                p.text_blurred(at, &line, secondary, 6.0 * (1.0 - second));
            }
        }
        response
    }
}

/// A row of glass at the bottom of a screen: round buttons, capsules and a
/// search field that takes the room left over. Each item is its own piece of
/// glass, 48 points tall, 28 points from the sides and bottom.
///
/// ```
/// # use rust_glass::prelude::*;
/// # fn f(ctx: &mut Context, screen: Rect) {
/// let items = [BarItem::Icon(Icon::Filter), BarItem::Search("Search"), BarItem::Icon(Icon::Compose)];
/// let bar = Toolbar::new("inbox tools", &items).show(ctx, screen);
/// if bar.clicked == Some(1) {
///     // Open the search.
/// }
/// # }
/// ```
pub struct Toolbar<'a> {
    id: Id,
    items: &'a [BarItem<'a>],
    max_width: f32,
    query: Option<&'a mut String>,
    joined: u8,
}

/// Whether a toolbar's search is open.
#[derive(Clone, Copy, Default)]
struct Search {
    open: bool,
    /// The field takes the keyboard focus in the next frame it is shown.
    focus: bool,
}

impl<'a> Toolbar<'a> {
    /// Creates a toolbar with `items`, from left to right.
    pub fn new(id: impl std::hash::Hash, items: &'a [BarItem<'a>]) -> Self {
        Self {
            id: Id::new(("toolbar", Id::new(id).0)),
            items,
            max_width: f32::INFINITY,
            query: None,
            joined: 0,
        }
    }
    /// Keeps the row at most `width` points wide, centered, so a search
    /// field does not stretch across a wide window. The default has no limit.
    pub fn max_width(mut self, width: f32) -> Self {
        self.max_width = width;
        self
    }
    /// Puts these items on one piece of glass, such as `0..2` for the first
    /// two, as iOS 27 Calendar does with the buttons in its bars. Only icons
    /// and texts join a group. A press lights the whole group, and a menu or
    /// sheet that opens from one of its items grows out of the whole glass.
    pub fn group(mut self, items: Range<usize>) -> Self {
        self.joined |= join(items);
        self
    }
    /// Makes the [`BarItem::Search`] item a working search field that edits
    /// `query`. A click opens it: the other items fade out, the field
    /// stretches across the bar and takes the keyboard, and a round close
    /// button appears at the end. The close button or Escape closes it and
    /// clears `query`. [`BarResponse::searching`] tells you to show results.
    pub fn search(mut self, query: &'a mut String) -> Self {
        self.query = Some(query);
        self
    }

    /// Shows the toolbar along the bottom of `screen`.
    pub fn show(self, ctx: &mut Context, screen: Rect) -> BarResponse {
        let id = self.id;
        let layer = ctx.layer(id, Order::Bar);
        let top = screen.max.y - TOOL_MARGIN - TOOL_ITEM;
        let mut response = BarResponse::new(top);
        let mut row = Row::new(ctx, self.items, self.joined, TOOL_ITEM);
        let n = row.items.len();
        let span = (screen.width() - TOOL_MARGIN * 2.0).min(self.max_width).max(TOOL_ITEM);
        let left = screen.center().x - span * 0.5;
        // The search field and the spacers share the room the rest leaves.
        let flexible = row.items.iter().filter(|i| matches!(i, BarItem::Search(_))).count();
        let spacers = row.items.iter().filter(|i| **i == BarItem::Spacer).count();
        row.search = 0.0;
        // A search field without room for its hint becomes a round search
        // button, as a toolbar search minimizes on iOS. Items that still do
        // not fit go into an overflow menu at the end, from the last one.
        let minimized = flexible > 0 && (span - row.total(0..n)) / (flexible as f32) < SEARCH_MIN;
        if minimized {
            row.search = TOOL_ITEM;
        }
        let room = (span - row.total(0..n)).max(0.0);
        let shown = (0..=n).rev().find(|&k| row.total(0..k) + row.more(0..k) <= span + 0.5).unwrap_or(0);
        let fit = 0..shown;

        // An open search takes the whole row but a round close button at
        // the end, as in iOS 27 Mail.
        let mut state: Search = ctx.get(id.with("search"));
        let searchable = self.query.is_some();
        if !searchable {
            state.open = false;
        }
        let mut closed = false;
        if state.open && ctx.input.take_key(Key::Escape) {
            state.open = false;
            closed = true;
        }
        let open = ctx.animate_bool(id.with("open"), state.open, Tuning::new(0.32, 0.86));
        let fade = ctx.animate_bool(id.with("fade"), state.open, Tuning::new(0.1, 1.0));
        let wide = Rect::from_min_size(vec2(left, top), vec2(span - TOOL_ITEM - GAP, TOOL_ITEM));
        let moving = open > 0.001 || fade > 0.001;

        let mut x = left;
        let mut field = None;
        let mut rects = [Rect::NOTHING; MAX_ITEMS];
        for i in fit.clone() {
            let width = match row.items[i] {
                BarItem::Search(_) if !minimized => room / flexible as f32,
                BarItem::Spacer if flexible == 0 || minimized => room / spacers as f32,
                _ => row.width(&fit, i),
            };
            rects[i] = Rect::from_min_size(vec2(x, top), vec2(width, TOOL_ITEM));
            x += width + row.gap(&fit, i);
        }
        if !fit.is_empty() {
            x += GAP;
        }
        let mut i = 0;
        while i < shown {
            let run = row.run(&fit, i);
            i = run.end;
            let item = row.items[run.start];
            let search = searchable && matches!(item, BarItem::Search(_));
            let alpha = if moving && !search { 1.0 - fade } else { 1.0 };
            if item == BarItem::Spacer || alpha <= 0.001 {
                for j in run {
                    response.push(rects[j], None);
                }
                continue;
            }
            let mut cells = row.cells(&fit, run.clone(), &rects, id);
            if search && moving {
                cells[0].rect = lerp_rect(cells[0].rect, wide, open);
            } else if minimized && matches!(item, BarItem::Search(_)) {
                cells[0].item = BarItem::Icon(Icon::Search);
            }
            let hint = !(search && state.open);
            let (clicked, surface, source) = bar_glass(ctx, layer, &cells, TOOL_ITEM / NAV_ITEM, alpha, hint);
            for (cell, j) in cells.iter().zip(run.clone()) {
                response.push(rects[j], Some(source.starting_at(cell.center())));
            }
            if search && state.open {
                field = Some((cells[0].rect, surface));
            }
            if let Some(c) = clicked
                && !state.open
            {
                response.clicked = Some(run.start + c);
                if search {
                    state = Search { open: true, focus: true };
                }
            }
        }
        if shown < n {
            let rect = Rect::from_min_size(vec2(x, top), Vec2::splat(TOOL_ITEM));
            let hidden: Vec<(usize, BarItem)> = row.items.iter().copied().enumerate().skip(shown).collect();
            let alpha_ok = !moving;
            if alpha_ok
                && let Some(i) = overflow(ctx, layer, id.with("more"), rect, TOOL_ITEM / NAV_ITEM, &hidden)
            {
                response.clicked = Some(i);
            }
            for _ in shown..n {
                response.push(rect, None);
            }
        }

        if let Some(query) = self.query {
            if let Some((rect, surface)) = field {
                let hint = self.items.iter().find_map(|i| match i {
                    BarItem::Search(h) => Some(*h),
                    _ => None,
                });
                let hint = hint.unwrap_or("");
                search_edit(ctx, layer, id.with("field"), rect, surface, query, hint, &mut state.focus);
            }
            if open > 0.001 || state.open {
                let rect = Rect::from_min_size(vec2(left + span - TOOL_ITEM, top), Vec2::splat(TOOL_ITEM));
                let rect = Rect::from_center_size(rect.center(), rect.size() * (0.7 + 0.3 * open.min(1.0)));
                let close = BarItem::Icon(Icon::Close);
                let (clicked, _) =
                    bar_button(ctx, layer, id.with("close"), rect, close, TOOL_ITEM / NAV_ITEM, fade);
                if clicked && state.open {
                    state.open = false;
                    closed = true;
                }
            }
            if closed {
                query.clear();
                ctx.set_focus(None);
            }
        }
        ctx.set(id.with("search"), state);
        response.searching = state.open;
        response
    }
}

/// The text of an open search field on the glass `rect`: where its hint was,
/// up to the microphone. It takes the keyboard once if `focus` asks for it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn search_edit(
    ctx: &mut Context,
    layer: usize,
    id: Id,
    rect: Rect,
    surface: Surface,
    query: &mut String,
    hint: &str,
    focus: &mut bool,
) {
    let room = Rect { min: vec2(rect.min.x + 43.0, rect.min.y), max: vec2(rect.max.x - 48.0, rect.max.y) };
    let height = ctx.theme.control_height;
    let room = Rect::from_center_size(room.center(), vec2(room.width().max(1.0), height));
    let mut ui = Ui::new(ctx, layer, id, room);
    ui.surface = surface;
    let style = ui.ctx.theme.typography.search_hint;
    let r = ui.add(TextEdit::new(query).hint(hint).frameless().style(style).width(room.width()));
    if std::mem::take(focus) {
        ui.ctx.set_focus(Some(r.id));
    }
}

/// One bit for each item that joins the one before it on its glass.
fn join(items: Range<usize>) -> u8 {
    (items.start.saturating_add(1)..items.end.min(MAX_ITEMS)).fold(0, |bits, i| bits | 1 << i)
}

/// The items of a bar and how much room they take side by side. A range says
/// which of them are shown, so a group that is cut off keeps round ends.
struct Row<'a> {
    items: &'a [BarItem<'a>],
    joined: u8,
    /// Width of the words of each item.
    words: [f32; MAX_ITEMS],
    /// Width of a round button, and of a search field.
    button: f32,
    search: f32,
}

impl<'a> Row<'a> {
    fn new(ctx: &mut Context, items: &'a [BarItem<'a>], joined: u8, button: f32) -> Self {
        let items = &items[..items.len().min(MAX_ITEMS)];
        let label = ctx.theme.typography.bar_label;
        let mut words = [0.0; MAX_ITEMS];
        for (width, item) in words.iter_mut().zip(items) {
            if let BarItem::Text(t) | BarItem::Search(t) = item {
                *width = ctx.text.layout(t, &label).size.x;
            }
        }
        Self { items, joined, words, button, search: button }
    }
    /// Whether item `i` shares the glass of the one before it.
    fn joins(&self, shown: &Range<usize>, i: usize) -> bool {
        let plain = |i: usize| matches!(self.items[i], BarItem::Icon(_) | BarItem::Text(_));
        i > shown.start && i < shown.end && self.joined >> i & 1 == 1 && plain(i - 1) && plain(i)
    }
    /// The items on one piece of glass that starts at `start`.
    fn run(&self, shown: &Range<usize>, start: usize) -> Range<usize> {
        let end = (start + 1..shown.end).find(|&i| !self.joins(shown, i)).unwrap_or(shown.end);
        start..end
    }
    /// How far the middle of item `i` is from the middle of its room: the
    /// ends of a group are cut a little shorter.
    fn shift(&self, shown: &Range<usize>, i: usize) -> f32 {
        match (self.joins(shown, i), self.joins(shown, i + 1)) {
            (false, true) => -GROUP_END * 0.5,
            (true, false) => GROUP_END * 0.5,
            _ => 0.0,
        }
    }
    fn width(&self, shown: &Range<usize>, i: usize) -> f32 {
        let grouped = self.joins(shown, i) || self.joins(shown, i + 1);
        let end = self.shift(shown, i).abs() * 2.0;
        match self.items[i] {
            BarItem::Icon(_) if grouped => GROUP_ITEM - end,
            BarItem::Icon(_) => self.button,
            BarItem::Text(_) => self.words[i] + 36.0 - end,
            BarItem::Search(_) => self.search,
            BarItem::Spacer => 0.0,
        }
    }
    /// Space after item `i`. Spacers take none of their own.
    fn gap(&self, shown: &Range<usize>, i: usize) -> f32 {
        let last = i + 1 >= shown.end;
        if last || self.items[i] == BarItem::Spacer || self.joins(shown, i + 1) { 0.0 } else { GAP }
    }
    fn total(&self, shown: Range<usize>) -> f32 {
        shown.clone().map(|i| self.width(&shown, i) + self.gap(&shown, i)).sum()
    }
    /// Room for the overflow button when not all items are shown.
    fn more(&self, shown: Range<usize>) -> f32 {
        match shown.len() {
            n if n == self.items.len() => 0.0,
            0 => self.button,
            _ => GAP + self.button,
        }
    }
    fn cells(&self, shown: &Range<usize>, run: Range<usize>, rects: &[Rect], bar: Id) -> Vec<Cell<'a>> {
        let cell = |i: usize| Cell {
            id: bar.with(("item", i)),
            rect: rects[i],
            item: self.items[i],
            shift: self.shift(shown, i),
        };
        run.map(cell).collect()
    }
}

/// One item on a piece of glass.
struct Cell<'a> {
    id: Id,
    rect: Rect,
    item: BarItem<'a>,
    shift: f32,
}

impl Cell<'_> {
    fn center(&self) -> Vec2 {
        self.rect.center() + vec2(self.shift, 0.0)
    }
}

/// A round button that holds the bar items that do not fit, `hidden` with
/// their index, and opens a menu of them. Returns the index of the item
/// picked.
fn overflow(
    ctx: &mut Context,
    layer: usize,
    id: Id,
    rect: Rect,
    scale: f32,
    hidden: &[(usize, BarItem)],
) -> Option<usize> {
    let (clicked, source) = bar_button(ctx, layer, id, rect, BarItem::Icon(Icon::ChevronsRight), scale, 1.0);
    if clicked && !ctx.popup_open(id) {
        ctx.set_popup(id, true);
    }
    let mut picked = None;
    popup_from(ctx, id, source.into(), 220.0, |ui| {
        for &(i, item) in hidden {
            let entry = match item {
                BarItem::Icon(icon) => MenuItem::new(icon.name()).icon(icon),
                BarItem::Text(t) => MenuItem::new(t),
                BarItem::Search(t) => MenuItem::new(t).icon(Icon::Search),
                BarItem::Spacer => continue,
            };
            if ui.add(entry).clicked {
                picked = Some(i);
            }
        }
    });
    if picked.is_some() {
        ctx.set_popup(id, false);
    }
    picked
}

pub(crate) fn lerp_rect(a: Rect, b: Rect, t: f32) -> Rect {
    Rect { min: a.min.lerp(b.min, t), max: a.max.lerp(b.max, t) }
}

/// A single button on its own glass, see [`bar_glass`].
fn bar_button(
    ctx: &mut Context,
    layer: usize,
    id: Id,
    rect: Rect,
    item: BarItem,
    scale: f32,
    alpha: f32,
) -> (bool, GlassSource) {
    let (clicked, _, source) =
        bar_glass(ctx, layer, &[Cell { id, rect, item, shift: 0.0 }], scale, alpha, true);
    (clicked.is_some(), source)
}

/// One piece of glass in a bar with the items on it, at least one. `scale`
/// grows the icons with the glass, `alpha` fades it, and `hint` draws the
/// hint of a search field; leave it out when a text field draws the text.
/// Returns the item that was clicked and the glass as a source for an overlay
/// that grows out of it; while one holds it, the bar draws neither the glass
/// nor what is on it.
fn bar_glass(
    ctx: &mut Context,
    layer: usize,
    cells: &[Cell],
    scale: f32,
    alpha: f32,
    hint: bool,
) -> (Option<usize>, Surface, GlassSource) {
    let snap = |cell: &Cell| cell.rect.snap(ctx.pixels_per_point);
    let whole = cells[1..].iter().fold(snap(&cells[0]), |r, cell| r.union(snap(cell)));
    // The glass answers to a press on any of its items.
    let id = if cells.len() == 1 { cells[0].id } else { cells[0].id.with("group") };
    let mut parts = Vec::with_capacity(cells.len());
    let mut clicked = None;
    for (i, cell) in cells.iter().enumerate() {
        let rect = cell.rect.snap(ctx.pixels_per_point);
        let sense = if alpha > 0.5 { Sense::Click } else { Sense::Hover };
        let r = ctx.interact(cell.id, rect, Rect::EVERYTHING, layer, sense);
        let name = match cell.item {
            BarItem::Icon(icon) => icon.name(),
            BarItem::Text(t) | BarItem::Search(t) => t,
            BarItem::Spacer => "",
        };
        let role = if matches!(cell.item, BarItem::Search(_)) { Role::TextInput } else { Role::Button };
        if let Some(n) = ctx.access_node(cell.id, role, rect, layer) {
            n.label(name);
        }
        ctx.focusable(cell.id);
        if r.hovered && alpha > 0.5 {
            ctx.cursor = Cursor::Pointer;
        }
        if r.clicked() {
            clicked = Some(i);
        }
        parts.push(r);
    }
    let press = PressEffect::update(ctx, &shared_press(id, whole, &parts), 1.0);
    let mut glass = Glass::new(press.rect, Corner::Capsule, ctx.theme.regular);
    let backdrop = ctx.prepare_glass(id, &mut glass, true);
    press.apply(&mut glass);
    let surface = backdrop.surface();
    let k = press.scale;
    let stretch = press.rect.width() / whole.width().max(1.0);
    let place = |cell: &Cell| match cells.len() {
        1 => Vec2::ZERO,
        _ => (cell.center() - whole.center()) * stretch,
    };
    let mut icons = [None; SOURCE_ICONS];
    for (slot, cell) in icons.iter_mut().zip(cells) {
        if let BarItem::Icon(icon) = cell.item {
            let (size, stroke) = glyph(icon);
            *slot = Some(GlassIcon { icon, at: place(cell), size: size * scale.min(1.0) * k, stroke });
        }
    }
    let source = GlassSource {
        id,
        rect: press.rect,
        corner: Corner::Capsule,
        material: glass.material,
        darkness: backdrop.darkness,
        glow: glass.glow,
        start: Vec2::ZERO,
        icons,
    };
    if ctx.glass_taken(id) {
        return (clicked, surface, source);
    }
    let (color, faint) = (surface.text_color(), surface.secondary_color());
    let mut p = ctx.painter(layer, Rect::EVERYTHING);
    p.opacity = alpha;
    p.glass(&glass);
    source.paint_icons(&mut p, press.rect, 1.0, color);
    for cell in cells {
        let c = press.rect.center() + place(cell);
        match cell.item {
            BarItem::Text(t) => {
                let text = ctx.text.layout(t, &ctx.theme.typography.bar_label);
                let mut p = ctx.painter(layer, Rect::EVERYTHING);
                p.opacity = alpha;
                p.text_centered(Rect::from_center_size(c, text.size), &text, color, k);
            }
            BarItem::Search(words) => {
                // Measured: the glass 23 points in from the left, the hint from
                // 43, the microphone 26 points in from the right.
                let left = press.rect.min.x;
                let mut p = ctx.painter(layer, Rect::EVERYTHING);
                p.opacity = alpha;
                let (size, stroke) = glyph(Icon::Search);
                p.icon_with_stroke(vec2(left + 23.0, c.y), size * k, Icon::Search, color, stroke);
                let (size, stroke) = glyph(Icon::Mic);
                p.icon_with_stroke(vec2(press.rect.max.x - 26.0, c.y), size * k, Icon::Mic, color, stroke);
                if hint {
                    let text = ctx.text.layout(words, &ctx.theme.typography.search_hint);
                    let at = vec2(left + 43.0, c.y - text.size.y * 0.5);
                    let mut p = ctx.painter(layer, Rect::EVERYTHING);
                    p.opacity = alpha;
                    p.text(at, &text, faint);
                }
            }
            BarItem::Icon(_) | BarItem::Spacer => {}
        }
        if ctx.shows_focus(cell.id) {
            let ring = ctx.theme.accent.alpha(0.85 * alpha);
            // Around the glass, or inside it around one item of a group.
            let around = if cells.len() == 1 { 3.5 } else { -4.0 };
            let at = cell.rect.snap(ctx.pixels_per_point).expand(around);
            ctx.painter(layer, Rect::EVERYTHING).stroke(at, Corner::Capsule, 2.5, ring);
        }
    }
    (clicked, surface, source)
}

/// Size and line width of an icon in a bar, with lines about 2 points wide.
/// The sizes are those of iOS 27 Mail at 3x: the back chevron 20 points tall,
/// the ellipsis dots 8.3 points apart, the magnifier 17.3 points. The
/// recording has Bold Text on, so the lines follow the same symbols recorded
/// without it, which are 0.63 as wide.
pub(crate) fn glyph(icon: Icon) -> (f32, f32) {
    match icon {
        Icon::ChevronLeft | Icon::ChevronRight => (27.4, 2.35),
        Icon::Ellipsis => (29.3, Icon::STROKE),
        Icon::Search => (21.6, 2.0),
        _ => (25.0, 1.85),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Event;

    #[test]
    fn an_open_overflow_menu_has_the_glass_of_its_button() {
        let mut ctx = Context::new();
        let items = [BarItem::Text("Phone"), BarItem::Text("Select"), BarItem::Icon(Icon::Ellipsis)];
        let screen = Rect::from_min_size(Vec2::ZERO, vec2(200.0, 600.0));
        let mut t = 0.0;
        let mut frame = |ctx: &mut Context, ev: &[Event]| {
            t += 1.0 / 60.0;
            ctx.begin_frame(vec2(200.0, 600.0), 1.0, t, ev);
            let bar = NavigationBar::new("bar").back(true).trailing(&items).show(ctx, screen);
            ctx.end_frame();
            (bar.item(0).unwrap_or(Rect::NOTHING), ctx.paint.data.glasses.len())
        };
        let (more, closed) = frame(&mut ctx, &[]);
        frame(&mut ctx, &[Event::PointerMoved(more.center())]);
        frame(&mut ctx, &[Event::PointerDown]);
        frame(&mut ctx, &[Event::PointerUp]);
        let mut open = 0;
        for _ in 0..90 {
            open = frame(&mut ctx, &[]).1;
        }
        // The menu took the glass over, so there is as much of it as before.
        assert_eq!((closed, open), (3, 3));
    }

    /// The glass of a group and of its menu is one piece in every frame, it
    /// never jumps, and it ends as the group, for bars at both edges and for
    /// a menu that opens again halfway back.
    #[test]
    fn the_menu_of_a_group_flows_without_a_jump() {
        let items = [BarItem::Icon(Icon::Filter), BarItem::Icon(Icon::Search), BarItem::Icon(Icon::Plus)];
        let size = vec2(400.0, 800.0);
        for (bottom, item, again) in [(false, 0, false), (true, 2, false), (false, 1, true), (true, 0, true)]
        {
            let mut ctx = Context::new();
            let id = Id::new("menu");
            let mut t = 0.0;
            let mut frame = |ctx: &mut Context| {
                t += 1.0 / 60.0;
                ctx.begin_frame(size, 1.0, t, &[]);
                let screen = Rect::from_min_size(Vec2::ZERO, size);
                let bar = if bottom {
                    Toolbar::new("bar", &items).group(0..3).show(ctx, screen)
                } else {
                    NavigationBar::new("bar").trailing(&items).group(0..3).show(ctx, screen)
                };
                popup_from(ctx, id, bar.source(item).unwrap().into(), 250.0, |ui| {
                    for label in ["One", "Two", "Three", "Four"] {
                        ui.add(MenuItem::new(label));
                    }
                });
                ctx.end_frame();
                // The blur that brings the menu into focus has no rim.
                let mut glass = ctx.paint.data.glasses.iter().filter(|g| g.rim > 0.0);
                let one = glass.next().expect("glass in every frame");
                assert!(glass.next().is_none(), "one piece of glass in every frame");
                let shapes = &ctx.paint.data.gshapes[one.shape_start as usize..];
                let shapes = &shapes[..one.shape_count as usize];
                shapes.iter().fold(Rect::NOTHING, |r, s| {
                    let (c, h) = (vec2(s.center[0], s.center[1]), vec2(s.half[0], s.half[1]));
                    r.union(Rect { min: c - h, max: c + h })
                })
            };
            let rest = frame(&mut ctx);
            let mut last = rest;
            let mut run = |ctx: &mut Context, open: bool, frames: usize| {
                ctx.set_popup(id, open);
                for i in 0..frames {
                    let now = frame(ctx);
                    let step = (now.min - last.min).abs().max((now.max - last.max).abs());
                    assert!(step.x.max(step.y) < 50.0, "a jump of {step:?} in frame {i}, open {open}");
                    last = now;
                }
                last
            };
            let open = run(&mut ctx, true, 90);
            assert!(open.height() > 150.0, "the menu is open: {open:?}");
            if again {
                run(&mut ctx, false, 7);
                let back = run(&mut ctx, true, 90);
                assert!((back.min - open.min).length() < 1.0, "it opens again: {back:?}");
            }
            let end = run(&mut ctx, false, 90);
            assert!((end.min - rest.min).length() < 0.5 && (end.max - rest.max).length() < 0.5);
            assert!(!ctx.wants_repaint(), "nothing moves at the end");
        }
    }
}
