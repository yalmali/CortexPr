//! The state of one window: input, theme, layers, widget memory and the
//! measurements glass adapts to.

use std::any::{Any, TypeId};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use crate::accessibility::{Access, Action, LayerInfo, Node, Role};
use crate::animation::{Flow, Spring, Spring2d, SpringRect, Tuning};
use crate::color::Color;
use crate::geometry::{Rect, Vec2, vec2};
use crate::input::{Event, Input, Key, SLOP};
use crate::material::Glass;
use crate::paint::{ImageId, Inset, Paint, Painter};
use crate::platform::Idiom;
use crate::text::{TextEngine, TextStyle, Weight};
use crate::theme::{Surface, Theme};

/// Identifies a widget across frames, so it can keep state such as an
/// animation or a scroll position.
///
/// Ids are hashes. Widgets added to a [`Ui`](crate::Ui) get one from their
/// position automatically. Give your own with [`Id::new`] when the widget
/// can move in the layout, for example in a list that reorders.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id(pub u64);

impl Id {
    /// Creates an id from any hashable value.
    pub fn new(source: impl Hash) -> Self {
        let mut h = std::hash::DefaultHasher::new();
        source.hash(&mut h);
        Id(h.finish())
    }
    /// Derives a child id, for a part of this widget.
    pub fn with(self, source: impl Hash) -> Self {
        let mut h = std::hash::DefaultHasher::new();
        self.0.hash(&mut h);
        source.hash(&mut h);
        Id(h.finish())
    }
}

/// Where a layer sits in the stack. Later orders draw on top and get input
/// first. Within one order, the layer used or clicked last is on top.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Order {
    /// Behind everything, such as a wallpaper.
    Background,
    /// The app content.
    Content,
    /// Floating bars: toolbars, tab bars and sidebars.
    Bar,
    /// Floating windows.
    Window,
    /// Alerts and sheets, which block everything below.
    Modal,
    /// Menus and other popups.
    Popup,
    /// Toasts.
    Toast,
    /// Tooltips and items being dragged.
    Tooltip,
}

/// What a widget reacts to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sense {
    /// Only hovering. It still blocks the widgets below it.
    Hover,
    /// Clicks, reported when the button is released over the widget.
    Click,
    /// Clicks reported as soon as the button goes down, for controls that
    /// select, such as rows of a sidebar. Like a sidebar on macOS, the
    /// selection does not wait for the release.
    Press,
    /// Clicks and drags.
    Drag,
}

/// The mouse cursor shape. Set [`Context::cursor`] while drawing a widget.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Cursor {
    /// The arrow.
    #[default]
    Default,
    /// A hand, for things that can be clicked.
    Pointer,
    /// A text cursor.
    Text,
    /// For things that can be dragged.
    Grab,
    /// A horizontal resize arrow.
    ResizeHorizontal,
    /// The widget is disabled.
    NotAllowed,
}

/// What happened to a widget this frame.
#[derive(Clone, Copy, Debug)]
pub struct Response {
    /// The widget's id.
    pub id: Id,
    /// Where the widget is.
    pub rect: Rect,
    /// The pointer is over the widget and nothing else is being dragged.
    pub hovered: bool,
    /// The pointer is down and the press started on this widget.
    pub held: bool,
    /// The press started on this widget this frame.
    pub pressed: bool,
    /// A press that started on this widget ended this frame.
    pub released: bool,
    /// The widget was clicked, with the pointer, the keyboard or a screen
    /// reader.
    pub clicked: bool,
    /// The press this frame is the second of a double click.
    pub double_clicked: bool,
    /// The secondary button was pressed over the widget.
    pub secondary_clicked: bool,
    /// The widget has keyboard focus.
    pub focused: bool,
    /// The value the widget edits changed this frame.
    pub changed: bool,
    /// How far the pointer moved while held.
    pub delta: Vec2,
    /// Pointer position, if the pointer is in the window.
    pub pointer: Option<Vec2>,
}

impl Response {
    /// A response where nothing happened.
    pub(crate) fn idle(id: Id, rect: Rect, pointer: Option<Vec2>) -> Self {
        Response {
            id,
            rect,
            hovered: false,
            held: false,
            pressed: false,
            released: false,
            clicked: false,
            double_clicked: false,
            secondary_clicked: false,
            focused: false,
            changed: false,
            delta: Vec2::ZERO,
            pointer,
        }
    }
    /// Returns [`Response::clicked`].
    pub fn clicked(&self) -> bool {
        self.clicked
    }
    /// Returns [`Response::changed`].
    pub fn changed(&self) -> bool {
        self.changed
    }
    /// Returns [`Response::hovered`].
    pub fn hovered(&self) -> bool {
        self.hovered
    }
}

#[derive(Clone, Copy)]
struct Hit {
    id: Id,
    rect: Rect,
    layer: usize,
    sense: Sense,
    /// Axes a scroll area takes wheel input for: bit 0 x, bit 1 y.
    scroll: u8,
}

struct Layer {
    id: Id,
    order: Order,
    z: u64,
    used: u64,
}

/// What is behind a glass element, smoothed.
#[derive(Clone, Copy, Debug, Default)]
struct Adapt {
    mean: f32,
    dev: f32,
    known: bool,
    is_dark: bool,
    dark: Spring,
    boost: Spring,
    used: u64,
    used_time: f64,
}

/// How a glass element should look over what is behind it. Returned by
/// [`Context::backdrop`] and [`Context::prepare_glass`].
#[derive(Clone, Copy, Debug)]
pub struct Backdrop {
    /// 0 for light glass with dark labels, 1 for dark glass with light labels.
    pub darkness: f32,
    /// Extra shadow over busy content, from 0 to 1.
    pub shadow_boost: f32,
}

impl Backdrop {
    /// Returns the surface for content drawn on this glass.
    pub fn surface(&self) -> Surface {
        Surface::Glass { dark: self.darkness }
    }
}

/// A request from the UI to the window host, handled after the frame.
#[derive(Clone, Debug)]
pub enum HostCommand {
    /// Put text on the clipboard.
    Copy(String),
    /// Open a web address in the default browser.
    OpenUrl(String),
    /// Close the window and end [`run`](crate::run).
    Close,
    /// Hide the window. The app keeps running and can show it again.
    Hide,
    /// Show the window and bring it to the front.
    Show,
}

/// Wakes the window from another thread, for example when a download
/// finishes. Get one from [`Context::waker`]. Cloning is cheap.
#[derive(Clone)]
pub struct Waker(pub(crate) std::sync::Arc<dyn Fn() + Send + Sync>);

impl Waker {
    /// Asks the window for a new frame. Safe to call from any thread.
    pub fn wake(&self) {
        (self.0)();
    }
}

impl std::fmt::Debug for Waker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Waker")
    }
}

pub(crate) struct ImageUpload {
    pub id: ImageId,
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// The state of one window. Every widget reads and writes it.
///
/// [`App::update`](crate::App::update) gets it each frame. Most code reaches
/// it through [`Ui::ctx`](crate::Ui::ctx).
pub struct Context {
    /// Input of the current frame.
    pub input: Input,
    /// Appearance and accessibility settings.
    pub theme: Theme,
    pub(crate) paint: Paint,
    /// Text layout and fonts.
    pub text: TextEngine,
    /// Seconds since the app started.
    pub time: f64,
    /// Seconds since the last frame, at most 1/24 so an idle gap does not
    /// turn into one big animation step.
    pub dt: f32,
    /// Number of the current frame.
    pub frame: u64,
    /// The window, in points. Its top left corner is `(0, 0)`.
    pub screen: Rect,
    /// Physical pixels per point, from the display scale.
    pub pixels_per_point: f32,
    /// Color behind everything.
    pub clear_color: Color,
    /// How far glass may be simplified to keep up with the display. Windows
    /// start with [`Quality::Auto`](crate::Quality::Auto), which steps down
    /// only on a GPU that cannot keep up.
    pub quality: crate::Quality,
    /// Cortex: makes everything in the window larger (above 1) or smaller,
    /// as the zoom of a browser does. Takes effect with the next frame.
    pub zoom: f32,
    /// Mouse cursor for this frame. Widgets set it while hovered.
    pub cursor: Cursor,
    /// Requests to the window host, handled after the frame.
    pub host_commands: Vec<HostCommand>,
    pub(crate) uploads: Vec<ImageUpload>,
    pub(crate) removed_images: Vec<ImageId>,
    /// Caret of the focused text field, where an input method shows its
    /// candidates. The field sets it every frame it has focus. A password
    /// field leaves it empty, which turns the input method off, so it does not
    /// learn the password.
    pub ime_area: Option<Rect>,
    next_image: u32,
    /// State by id: the value, and the frame and time it was last used.
    states: HashMap<(Id, TypeId), Stored>,
    retention: f64,
    hidden: u32,
    repaint_at: Option<f64>,
    waker: Option<Waker>,
    layers: Vec<Layer>,
    z_top: u64,
    hits: Vec<Hit>,
    prev_hits: Vec<Hit>,
    pub(crate) hovered: Option<Id>,
    scroll_target: [Option<Id>; 2],
    pub(crate) active: Option<Id>,
    /// What the current press went down on.
    press_hit: Option<Hit>,
    /// When the press held now turns into a long press.
    long_press_at: Option<f64>,
    pub(crate) focus: Option<Id>,
    focus_by_key: bool,
    /// Widgets that take focus in this frame, with their layer.
    focus_list: Vec<(Id, usize)>,
    /// The layer of the last widget that asked for input.
    input_layer: usize,
    /// The layer that keeps the keyboard focus, see [`Self::hold_focus`], and
    /// whether it leaves it to a text field below that is being typed in.
    focus_held: Option<(usize, bool)>,
    /// The layer that held the focus when this frame began.
    focus_top: Option<usize>,
    /// The rows of the menus drawn in this frame.
    menu_rows: Vec<MenuRow>,
    /// What was typed to find a menu row, and when.
    menu_typed: (String, f64),
    /// The text field that has focus.
    pub(crate) typing: Option<Id>,
    /// What had focus before a layer took hold of it.
    focus_before: Option<Id>,
    focus_seen: bool,
    /// A widget that got focus from the keyboard or a screen reader and should
    /// be scrolled into view, with the frames left to find it.
    pub(crate) reveal: Option<(Id, u8)>,
    /// Where that widget was drawn this frame.
    pub(crate) reveal_rect: Option<Rect>,
    adapt: HashMap<u64, Adapt>,
    repaint: bool,
    relayout: bool,
    light: Spring,
    tilt: Vec2,
    scroll_energy: f32,
    toasts: Vec<crate::widgets::toast::ToastState>,
    open_popups: HashSet<Id>,
    access: Access,
    drawn: Vec<usize>,
    drag: Option<Drag>,
    morphs: HashMap<Id, Morph>,
    /// Layouts with flexible items in this frame; the first `flex_used`
    /// count, the rest keep their memory for the next frame.
    pub(crate) flex_now: Vec<crate::ui::FlexLayout>,
    flex_used: usize,
    /// Containers placed in the window this frame, with the smallest size
    /// their content takes: id, rectangle and minimum.
    roots: Vec<(Id, Rect, Vec2)>,
    /// The smallest window that keeps every container at its minimum, as
    /// found at the end of the last frame.
    min_window: Option<Vec2>,
    /// Controls whose glass an overlay took over, with the last frame it did.
    taken: Vec<(Id, u64)>,
}

/// A widget's state, with the frame and time it was last used.
type Stored = (Box<dyn Any>, u64, f64);

/// An element shown by one view after another. See [`Context::morph`].
#[derive(Clone, Copy)]
struct Morph {
    view: Id,
    shape: SpringRect,
    /// Where the view put the element in the last frame.
    target: Rect,
    moving: bool,
    seen: u64,
}

/// Something picked up with [`Ui::drag_source`](crate::Ui::drag_source).
struct Drag {
    source: Id,
    payload: Box<dyn Any>,
    /// Pointer position inside the item when it was picked up.
    grab: Vec2,
    size: Vec2,
}

impl Default for Context {
    fn default() -> Self {
        Self::new()
    }
}

impl Context {
    /// Creates the state of a window with the default theme.
    pub fn new() -> Self {
        Self::with_text(TextEngine::new())
    }

    fn with_text(text: TextEngine) -> Self {
        Self {
            input: Input::new(),
            theme: Theme::default(),
            paint: Paint::default(),
            text,
            time: 0.0,
            dt: 0.0,
            frame: 0,
            screen: Rect::default(),
            pixels_per_point: 1.0,
            clear_color: Color::gray(0.85),
            quality: crate::Quality::Auto,
            zoom: 1.0,
            cursor: Cursor::Default,
            host_commands: Vec::new(),
            uploads: Vec::new(),
            removed_images: Vec::new(),
            ime_area: None,
            next_image: 1,
            states: HashMap::new(),
            retention: 300.0,
            hidden: 0,
            repaint_at: None,
            waker: None,
            layers: Vec::new(),
            z_top: 0,
            hits: Vec::new(),
            prev_hits: Vec::new(),
            hovered: None,
            scroll_target: [None; 2],
            active: None,
            press_hit: None,
            long_press_at: None,
            focus: None,
            focus_by_key: false,
            focus_list: Vec::new(),
            input_layer: 0,
            focus_held: None,
            focus_top: None,
            menu_rows: Vec::new(),
            menu_typed: (String::new(), 0.0),
            typing: None,
            focus_before: None,
            focus_seen: false,
            reveal: None,
            reveal_rect: None,
            adapt: HashMap::new(),
            repaint: false,
            relayout: false,
            light: Spring::default(),
            tilt: Vec2::ZERO,
            scroll_energy: 0.0,
            toasts: Vec::new(),
            open_popups: HashSet::new(),
            access: Access::default(),
            drawn: Vec::new(),
            drag: None,
            morphs: HashMap::new(),
            flex_now: Vec::new(),
            flex_used: 0,
            roots: Vec::new(),
            min_window: None,
            taken: Vec::new(),
        }
    }

    // ----- frame -----

    /// Starts a frame of `size` points at `pixels_per_point`, `time` seconds after
    /// the start, with the input `events`. The window host and
    /// [`Headless`](crate::headless::Headless) call it for you.
    pub fn begin_frame(&mut self, size: Vec2, ppp: f32, time: f64, events: &[Event]) {
        self.paint.begin(ppp);
        self.text.begin_frame(ppp, time);
        self.start(size, ppp, time, events);
    }

    /// Everything a frame starts with but the draw list and the text, which a
    /// [`Self::nested`] window shares with the one around it.
    fn start(&mut self, size: Vec2, ppp: f32, time: f64, events: &[Event]) {
        // A long idle gap must not turn into one huge animation step.
        self.dt = ((time - self.time) as f32).clamp(0.0, 1.0 / 24.0);
        self.time = time;
        self.frame += 1;
        self.pixels_per_point = ppp;
        self.screen = Rect::from_min_size(Vec2::ZERO, size);
        self.roots.clear();
        self.cursor = Cursor::Default;
        self.repaint = false;
        self.relayout = false;
        self.repaint_at = None;
        self.hidden = 0;
        self.ime_area = None;
        self.reveal_rect = None;
        self.input.begin(events, time);
        if self.input.cancelled {
            // What was pressed or dragged goes back to where it was.
            self.active = None;
            self.drag = None;
            self.repaint = true;
        }
        // Let go outside the window, the pointer is over nothing.
        if self.input.left && !self.input.down && !self.input.released {
            self.input.left = false;
            if self.input.pointer.is_some_and(|p| !self.screen.contains(p)) {
                self.input.pointer = None;
            }
        }
        self.access.nodes.clear();
        self.access.requests.clear();
        for e in events {
            if let Event::Access(id, a) = e {
                self.access_request(*id, a.clone());
            }
        }
        self.paint.glass_tint = self.theme.glass_tint;
        self.paint.reduce_transparency = self.theme.reduce_transparency;
        self.paint.increase_contrast = self.theme.increase_contrast;
        self.paint.dark = self.theme.dark;

        std::mem::swap(&mut self.hits, &mut self.prev_hits);
        self.hits.clear();
        self.hovered = None;
        self.scroll_target = [None; 2];
        if let Some(p) = self.input.pointer {
            let key = |h: &Hit, i: usize| {
                let l = &self.layers[h.layer];
                (l.order, l.z, i)
            };
            type Best = Option<((Order, u64, usize), Hit)>;
            let mut best: Best = None;
            let mut best_scroll: [Best; 2] = [None; 2];
            for (i, h) in self.prev_hits.iter().enumerate() {
                if !h.rect.contains(p) {
                    continue;
                }
                let k = key(h, i);
                if h.scroll == 0 {
                    if best.as_ref().is_none_or(|b| k > b.0) {
                        best = Some((k, *h));
                    }
                    continue;
                }
                for (axis, slot) in best_scroll.iter_mut().enumerate() {
                    if h.scroll & (1 << axis) != 0 && slot.as_ref().is_none_or(|b| k > b.0) {
                        *slot = Some((k, *h));
                    }
                }
            }
            // A scroll area below an opaque layer does not scroll.
            let top = best.map(|(k, _)| (k.0, k.1));
            for (axis, s) in best_scroll.iter().enumerate() {
                if let Some((ks, s)) = s
                    && top.is_none_or(|t| (ks.0, ks.1) >= t)
                {
                    self.scroll_target[axis] = Some(s.id);
                }
            }
            if self.input.pressed {
                self.press_hit = best.map(|(_, h)| h);
            }
            if let Some((_, h)) = best {
                self.hovered = Some(h.id);
                if self.input.pressed {
                    if h.sense != Sense::Hover {
                        self.active = Some(h.id);
                    }
                    // Raise the clicked window.
                    self.z_top += 1;
                    let z = self.z_top;
                    self.layers[h.layer].z = z;
                }
            }
        }
        self.long_press();
        if self.input.pressed {
            self.focus_by_key = false;
            if self.hovered != self.focus {
                self.focus = None;
            }
        }
        if self.drag.is_some() && self.input.take_key(Key::Escape) {
            self.drag = None;
            self.active = None;
        }
        self.settle_focus();
        if self.input.take_key(Key::Tab) {
            self.move_focus(if self.input.modifiers.shift { -1 } else { 1 });
        }
        self.move_in_menu();
        self.focus_list.clear();
        self.menu_rows.clear();
        self.focus_held = None;
        self.typing = None;
        self.focus_seen = false;

        // The virtual light stays put, except for device tilt and a hint of
        // movement while scrolling.
        let mut target = self.tilt.x + self.scroll_energy * 0.22;
        self.scroll_energy *= (-self.dt * 9.0).exp();
        if self.theme.reduce_motion {
            target = 0.0;
        }
        if self.light.step(target, Tuning::new(0.55, 1.0), self.dt) {
            self.repaint = true;
        }
    }

    /// Turns a press held still for [`Theme::long_press`] into a secondary
    /// click, so a touch opens context menus. With [`Idiom::Desktop`] only
    /// presses of a touch screen count, with [`Idiom::Touch`] every press.
    fn long_press(&mut self) {
        if self.input.pressed {
            let counts = self.by_touch();
            self.long_press_at = counts.then_some(self.time + self.theme.long_press as f64);
        }
        let Some(at) = self.long_press_at else { return };
        let input = &self.input;
        let still = input.pointer.is_some_and(|p| (p - input.press_origin).length() <= SLOP);
        if !input.down || !still || self.drag.is_some() {
            self.long_press_at = None;
        } else if self.time >= at {
            self.long_press_at = None;
            self.input.secondary_clicked = true;
            // The press became the long press, so its release clicks nothing.
            self.active = None;
        } else {
            self.request_repaint_after(std::time::Duration::from_secs_f64(at - self.time));
        }
    }

    /// Ends the frame and builds the draw list. The window host and
    /// [`Headless`](crate::headless::Headless) call it for you.
    pub fn end_frame(&mut self) {
        let order = self.finish();
        self.paint.flatten(&order);
        self.drawn = order;
        let a = self.light.value;
        let d = &mut self.paint.data;
        d.clear = self.clear_color.to_array();
        d.light = [a.sin(), -a.cos()];
        d.time = self.time as f32;
        d.ppp = self.pixels_per_point;
        d.quality = self.quality;
        if self.input.pending() || self.text.needs_rebuild() {
            self.repaint = true;
        }
        // Glyphs drawn before the atlas grew point at the old layout of it.
        if self.text.take_grown() {
            self.relayout = true;
        }
    }

    /// Ends the frame but for the draw list, and returns the layers drawn in
    /// it from the bottom up.
    fn finish(&mut self) -> Vec<usize> {
        self.settle_flex();
        self.settle_min_window();
        // A focused widget is revealed once. Give up on one that is not drawn.
        self.reveal = match self.reveal {
            Some(_) if self.reveal_rect.is_some() => None,
            Some((id, frames)) if frames > 0 => Some((id, frames - 1)),
            _ => None,
        };
        crate::widgets::toast::show_toasts(self);
        if self.input.released || !self.input.down {
            self.active = None;
            if self.drag.take().is_some() {
                self.repaint = true;
            }
        }
        if self.drag.is_some() {
            self.repaint = true;
        }
        if self.focus.is_some() && !self.focus_seen {
            self.focus = None;
        }
        let frame = self.frame;
        self.taken.retain(|t| t.1 + 1 >= frame);
        // Forget the state of widgets that have not been drawn for a while.
        // Both the frames and the time must have passed, so a window that
        // draws all the time, such as one with a level meter, keeps the state
        // of a page it left a moment ago.
        if self.frame.is_multiple_of(600) {
            let (f, now, keep) = (self.frame, self.time, self.retention);
            self.states.retain(|_, v| f - v.1 < 1200 || now - v.2 < keep);
            self.adapt.retain(|_, a| f - a.used < 1200 || now - a.used_time < keep);
            self.morphs.retain(|_, m| f - m.seen < 1200);
        }
        let mut order: Vec<usize> =
            (0..self.layers.len()).filter(|&i| self.layers[i].used == self.frame).collect();
        order.sort_by_key(|&i| (self.layers[i].order, self.layers[i].z, i));
        order
    }

    /// Runs `f` in a window of its own, `window` points large, and paints it
    /// into `layer` of this one, scaled into `place`. The inner window takes
    /// no input and is painted as it looks once everything in it has come to
    /// rest. It keeps its own layers, popups and widget state under `id`, so
    /// the same content can show elsewhere at the same time.
    /// [`Thumbnail`](crate::widgets::thumbnail::Thumbnail) is the way to use
    /// it.
    pub(crate) fn nested(
        &mut self,
        id: Id,
        window: Vec2,
        place: Rect,
        inset: Inset,
        f: &mut dyn FnMut(&mut Context),
    ) {
        /// Length of a pass, the longest step of a frame.
        const STEP: f32 = 1.0 / 24.0;
        /// Passes before content that never rests, such as a spinner, is
        /// taken as it is: five seconds.
        const LIMIT: usize = 120;
        #[derive(Default)]
        struct Nested {
            inner: Option<Box<Context>>,
            /// It came to rest once, so its clock stands still.
            rested: bool,
            restless: bool,
        }
        if self.hidden > 0 || !place.is_positive() || window.x < 1.0 || window.y < 1.0 {
            return;
        }
        let mut state: Nested = self.take(id);
        let mut inner =
            state.inner.take().unwrap_or_else(|| Box::new(Context::with_text(TextEngine::empty())));
        let ppp = self.pixels_per_point;
        let inner_ppp = ppp * place.width() / window.x;
        inner.theme.clone_from(&self.theme);
        inner.waker.clone_from(&self.waker);
        inner.quality = self.quality;
        self.share(&mut inner);
        inner.text.set_scale(inner_ppp);
        let mark = inner.paint.mark_all();
        let mut passes = 0;
        let order = loop {
            inner.paint.restart(inner_ppp, mark);
            let time = inner.time + if state.rested { 0.0 } else { STEP as f64 };
            inner.start(window, inner_ppp, time, &[]);
            inner.dt = STEP;
            f(&mut inner);
            let order = inner.finish();
            passes += 1;
            state.restless |= passes == LIMIT;
            let moving = inner.relayout || (inner.repaint && !state.restless);
            if !moving || passes == LIMIT {
                break order;
            }
        };
        state.rested = true;
        inner.host_commands.clear();
        inner.text.set_scale(ppp);
        self.share(&mut inner);
        self.paint.absorb(&mut inner.paint, &order, mark, inset, place.min * ppp);
        state.inner = Some(inner);
        self.set(id, state);
    }

    /// Trades what two windows of one renderer share: the text, the images
    /// and the lists the draw commands point into.
    fn share(&mut self, other: &mut Context) {
        use std::mem::swap;
        swap(&mut self.text, &mut other.text);
        swap(&mut self.paint.data, &mut other.paint.data);
        swap(&mut self.uploads, &mut other.uploads);
        swap(&mut self.removed_images, &mut other.removed_images);
        swap(&mut self.next_image, &mut other.next_image);
    }

    /// Asks for another frame as soon as possible. Call it every frame while
    /// something animates. An idle window draws nothing.
    pub fn request_repaint(&mut self) {
        self.repaint = true;
    }
    /// Returns `true` if another frame was asked for.
    pub fn wants_repaint(&self) -> bool {
        self.repaint
    }
    /// Asks for a frame once `delay` has passed, such as the next blink of a
    /// caret or the next reading of a meter. The window sleeps until then.
    /// The earliest request of a frame wins.
    ///
    /// ```
    /// # use rust_glass::prelude::*;
    /// # fn f(ctx: &mut Context) {
    /// // A meter that updates 25 times a second.
    /// ctx.request_repaint_after(std::time::Duration::from_millis(40));
    /// # }
    /// ```
    pub fn request_repaint_after(&mut self, delay: std::time::Duration) {
        let at = self.time + delay.as_secs_f64();
        self.repaint_at = Some(self.repaint_at.map_or(at, |old| old.min(at)));
    }
    /// Returns when a frame was asked for with [`Self::request_repaint_after`],
    /// in seconds since the start like [`Self::time`].
    pub fn repaint_deadline(&self) -> Option<f64> {
        self.repaint_at
    }
    /// Returns a [`Waker`] that asks for a frame from another thread, or
    /// `None` without a window, as in [`Headless`](crate::headless::Headless).
    pub fn waker(&self) -> Option<Waker> {
        self.waker.clone()
    }
    pub(crate) fn set_waker(&mut self, waker: Waker) {
        self.waker = Some(waker);
    }
    /// Keeps the state of widgets that are not drawn for at least `keep`.
    /// State is dropped only when both this time and 1200 frames have passed
    /// since it was last used. The default is five minutes.
    pub fn set_retention(&mut self, keep: std::time::Duration) {
        self.retention = keep.as_secs_f64();
    }
    /// Tells the host that sizes used for layout this frame were guesses. The
    /// frame runs again before it is shown.
    ///
    /// Call it too when input changed state that was already drawn earlier in
    /// the same frame. A page drawn before the sidebar that switches it would
    /// otherwise show the old page for one more frame. [`nav_list`](crate::prelude::nav_list)
    /// does this for you.
    pub fn request_relayout(&mut self) {
        if self.hidden == 0 {
            self.relayout = true;
        }
    }

    /// Runs `f` without showing anything it draws. Layout, text shaping,
    /// animations and widget state work as usual, but nothing is painted,
    /// nothing reacts to the pointer, and nothing takes focus or appears to
    /// screen readers. Use it to prepare a page before it is shown, so its
    /// first frame is as fast as the ones after it.
    ///
    /// ```
    /// # use rust_glass::prelude::*;
    /// # fn settings(ui: &mut Ui) {}
    /// # fn f(ctx: &mut Context, area: Rect) {
    /// // Same region id as when the page is shown, so it shares the state.
    /// ctx.hidden(|ctx| region(ctx, "settings", area, settings));
    /// # }
    /// ```
    pub fn hidden<R>(&mut self, f: impl FnOnce(&mut Context) -> R) -> R {
        let saved = self.enter_hidden();
        let out = f(self);
        self.leave_hidden(saved);
        out
    }
    pub(crate) fn enter_hidden(&mut self) -> (bool, bool, Option<f64>) {
        self.hidden += 1;
        (self.repaint, self.relayout, self.repaint_at)
    }
    pub(crate) fn leave_hidden(&mut self, saved: (bool, bool, Option<f64>)) {
        self.hidden -= 1;
        // What is not shown asks for no frames.
        (self.repaint, self.relayout, self.repaint_at) = saved;
    }
    /// Returns `true` inside [`Self::hidden`].
    pub fn is_hidden(&self) -> bool {
        self.hidden > 0
    }
    /// Returns `true` if the frame should run again before it is shown.
    pub fn wants_relayout(&self) -> bool {
        self.relayout
    }

    /// Sets the tilt of the device in radians. It turns the highlights on glass.
    pub fn set_tilt(&mut self, tilt: Vec2) {
        self.tilt = tilt;
    }
    /// Adds to the movement that briefly turns the highlights while scrolling.
    pub fn add_scroll_energy(&mut self, v: f32) {
        self.scroll_energy = (self.scroll_energy + v).clamp(-1.0, 1.0);
    }

    // ----- memory -----

    /// Returns a copy of the state stored for `id`, or the default if there is
    /// none.
    pub fn get<T: Clone + Default + 'static>(&mut self, id: Id) -> T {
        self.try_get(id).unwrap_or_default()
    }
    /// Returns a copy of the state stored for `id`, if there is any.
    pub fn try_get<T: Clone + 'static>(&mut self, id: Id) -> Option<T> {
        let (f, now) = (self.frame, self.time);
        let (b, used, at) = self.states.get_mut(&(id, TypeId::of::<T>()))?;
        (*used, *at) = (f, now);
        b.downcast_ref::<T>().cloned()
    }
    /// Like [`Self::get`], for what is in motion. A widget that was not shown
    /// in the last frame starts from the default, at rest, so a value that
    /// changed out of sight shows in place instead of travelling there.
    pub(crate) fn motion<T: Clone + Default + 'static>(&mut self, id: Id) -> T {
        let last = self.frame.saturating_sub(1);
        let seen = self.states.get(&(id, TypeId::of::<T>())).is_some_and(|s| s.1 >= last);
        if seen { self.get(id) } else { T::default() }
    }
    /// Starts the report of the layout `id`, which has flexible items, for
    /// this frame and returns its index.
    pub(crate) fn flex_layout(&mut self, id: Id) -> usize {
        if self.flex_used == self.flex_now.len() {
            self.flex_now.push(crate::ui::FlexLayout::default());
        }
        let now = &mut self.flex_now[self.flex_used];
        now.id = id;
        now.fixed = 0.0;
        now.taken = 0.0;
        now.items.clear();
        self.flex_used += 1;
        self.flex_used - 1
    }

    /// Keeps what each layout with flexible items measured, for the next
    /// frame, and lays the frame out again where that changed.
    fn settle_flex(&mut self) {
        for i in 0..std::mem::take(&mut self.flex_used) {
            let now = &self.flex_now[i];
            let same = |m: &crate::ui::FlexLayout| (m.fixed - now.fixed).abs() < 0.5 && m.items == now.items;
            let (f, t) = (self.frame, self.time);
            match self.states.get_mut(&(now.id, TypeId::of::<crate::ui::FlexLayout>())) {
                Some((b, used, at)) => {
                    (*used, *at) = (f, t);
                    let Some(m) = b.downcast_mut::<crate::ui::FlexLayout>() else { continue };
                    if !same(m) {
                        m.fixed = now.fixed;
                        m.items.clone_from(&now.items);
                        self.request_relayout();
                    }
                }
                None => {
                    let copy = now.clone();
                    self.set(copy.id, copy);
                    self.request_relayout();
                }
            }
        }
    }

    /// Notes a container placed at `rect` in the window whose content needs
    /// at least `min`, for [`Self::min_window_size`]. [`Panel`](crate::prelude::Panel)
    /// and [`region`](crate::prelude::region) report themselves; call it for
    /// containers of your own that follow the size of the window.
    pub fn report_container(&mut self, id: Id, rect: Rect, min: Vec2) {
        self.roots.push((id, rect, min));
    }

    /// Returns the smallest window that keeps every container reported this
    /// frame at its minimum, so nothing goes out of them. The window takes
    /// this as its minimum size unless
    /// [`Options::min_size`](crate::Options::min_size) sets one. `None`
    /// before any container was reported.
    pub fn min_window_size(&self) -> Option<Vec2> {
        self.min_window
    }

    /// Works out [`Self::min_window_size`]. How a container follows the
    /// window is learned whenever the window changes size: how many points
    /// its near edge moves and how many it grows per point of the window,
    /// so a sidebar of a fixed width, a page beside it that grows and a bar
    /// pinned to the bottom each get the right minimum. Before the first
    /// change a container that ends within 32 points of the window's far
    /// edge is taken to grow with it, and that guess always leaves the
    /// window a little room to shrink.
    fn settle_min_window(&mut self) {
        #[derive(Clone, Copy, Default)]
        struct Follow {
            screen: Vec2,
            near: Vec2,
            size: Vec2,
            /// Points the near edge moves and the size grows per point of
            /// the window, per axis, once a change was seen.
            moves: Vec2,
            grows: Vec2,
            known: [bool; 2],
        }
        if self.roots.is_empty() {
            return;
        }
        let screen = self.screen.size();
        let mut need = Vec2::ZERO;
        for i in 0..self.roots.len() {
            let (id, rect, min) = self.roots[i];
            let key = id.with("follow");
            let mut f: Follow = self.try_get(key).unwrap_or_default();
            let size = rect.size();
            for a in 0..2 {
                let (s, old) = (screen[a], f.screen[a]);
                if f.screen != Vec2::ZERO && (s - old).abs() >= 4.0 {
                    f.known[a] = true;
                    f.moves[a] = ((rect.min[a] - f.near[a]) / (s - old)).clamp(0.0, 1.0);
                    f.grows[a] = ((size[a] - f.size[a]) / (s - old)).clamp(0.0, 1.0);
                }
                let at_least = if f.known[a] {
                    // Its content fits in it, and it stays in the window.
                    let (p, k) = (f.moves[a], f.grows[a]);
                    let fits = if k > 0.01 { s - (size[a] - min[a]) / k } else { 0.0 };
                    let inside = if p < 0.99 { (rect.min[a] + min[a] - p * s) / (1.0 - p) } else { 0.0 };
                    fits.max(inside)
                } else {
                    let far = s - rect.max[a];
                    let guess = if far <= 32.0 { s - (size[a] - min[a]) } else { rect.min[a] + min[a] };
                    // Room to shrink a little, so the first resize shows
                    // how the container follows the window.
                    guess.min(s - 8.0)
                };
                need[a] = need[a].max(at_least.ceil());
            }
            if f.screen != screen {
                for a in 0..2 {
                    if f.screen == Vec2::ZERO || (screen[a] - f.screen[a]).abs() >= 4.0 {
                        (f.screen[a], f.near[a], f.size[a]) = (screen[a], rect.min[a], size[a]);
                    }
                }
            }
            self.set(key, f);
        }
        self.min_window = Some(need);
    }

    /// Returns the state of type `T` stored for `id` without copying it.
    pub(crate) fn peek<T: 'static>(&mut self, id: Id) -> Option<&T> {
        let (f, now) = (self.frame, self.time);
        let (b, used, at) = self.states.get_mut(&(id, TypeId::of::<T>()))?;
        (*used, *at) = (f, now);
        b.downcast_ref::<T>()
    }
    /// Moves the state out and leaves the default in its place. Cheaper than
    /// [`Self::get`] for large state. Put it back with [`Self::set`], which
    /// then costs no allocation.
    pub fn take<T: Default + 'static>(&mut self, id: Id) -> T {
        match self.states.get_mut(&(id, TypeId::of::<T>())) {
            Some((b, ..)) => b.downcast_mut::<T>().map(std::mem::take).unwrap_or_default(),
            None => T::default(),
        }
    }
    /// Stores state for `id`. State that is not used for a while is dropped,
    /// see [`Self::set_retention`].
    pub fn set<T: 'static>(&mut self, id: Id, value: T) {
        let (f, now) = (self.frame, self.time);
        // Overwrite the stored value in place, so state kept from frame to
        // frame costs no allocation.
        match self.states.entry((id, TypeId::of::<T>())) {
            std::collections::hash_map::Entry::Occupied(mut e) => {
                let (b, used, at) = e.get_mut();
                match b.downcast_mut::<T>() {
                    Some(v) => *v = value,
                    None => *b = Box::new(value),
                }
                (*used, *at) = (f, now);
            }
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert((Box::new(value), f, now));
            }
        }
    }

    /// Drops the state stored for `id`.
    pub(crate) fn forget<T: 'static>(&mut self, id: Id) {
        self.states.remove(&(id, TypeId::of::<T>()));
    }

    /// Moves a value stored under `id` towards `target` on a spring and returns
    /// it. Keeps asking for frames until it arrives. A value that was not
    /// animated in the last frame starts at its target.
    pub fn animate(&mut self, id: Id, target: f32, tuning: Tuning) -> f32 {
        let mut s: Spring = self.motion(id);
        if s.step(target, self.tuning(tuning), self.dt) {
            self.repaint = true;
        }
        self.set(id, s);
        s.value
    }
    /// Like [`Self::animate`], towards 1 when `on` and 0 when off.
    pub fn animate_bool(&mut self, id: Id, on: bool, tuning: Tuning) -> f32 {
        self.animate(id, on as u32 as f32, tuning)
    }
    /// Like [`Self::animate`], for a point. Returns the spring, so you can read
    /// its velocity too.
    pub fn animate_vec2(&mut self, id: Id, target: Vec2, tuning: Tuning) -> Spring2d {
        let mut s: Spring2d = self.motion(id);
        if s.step(target, self.tuning(tuning), self.dt) {
            self.repaint = true;
        }
        self.set(id, s);
        s
    }

    /// Returns `tuning` as it should be used: unchanged, or short and without
    /// overshoot when [`Theme::reduce_motion`] is on.
    pub fn tuning(&self, tuning: Tuning) -> Tuning {
        if self.theme.reduce_motion { Tuning::new(tuning.response.min(0.25), 1.0) } else { tuning }
    }

    /// Returns `flow` as it should be used: unchanged, or without bulges,
    /// pushes and overshoot when [`Theme::reduce_motion`] is on.
    pub fn flow(&self, flow: Flow) -> Flow {
        if self.theme.reduce_motion {
            let t = self.tuning(flow.stretch);
            Flow { stretch: t, volume: t, drain: 0.0, kick: 0.0 }
        } else {
            flow
        }
    }

    // ----- layers -----

    /// Puts layer `i` in front of the others of its order.
    pub(crate) fn raise_layer(&mut self, i: usize) {
        self.z_top += 1;
        self.layers[i].z = self.z_top;
    }

    /// Returns the index of the layer `id`, created on first use. Layers draw in
    /// [`Order`], and within an order the one used or clicked last is on top.
    pub fn layer(&mut self, id: Id, order: Order) -> usize {
        let i = match self.layers.iter().position(|l| l.id == id) {
            // Content that is not shown does not raise or keep its layer.
            Some(i) if self.hidden > 0 => {
                self.paint.ensure_layer(i);
                return i;
            }
            Some(i) => i,
            None => {
                self.z_top += 1;
                // Reuse slots of layers that are gone.
                let f = self.frame;
                let l = Layer { id, order, z: self.z_top, used: f };
                match self.layers.iter().position(|l| f - l.used > 240) {
                    Some(i) => {
                        self.layers[i] = l;
                        i
                    }
                    None => {
                        self.layers.push(l);
                        self.layers.len() - 1
                    }
                }
            }
        };
        if self.layers[i].used + 1 < self.frame {
            // Reappearing layers go to the front of their order.
            self.z_top += 1;
            self.layers[i].z = self.z_top;
        }
        self.layers[i].order = order;
        self.layers[i].used = self.frame;
        self.paint.ensure_layer(i);
        i
    }

    /// Returns a painter for `layer` that clips to `clip`.
    pub fn painter(&mut self, layer: usize, clip: Rect) -> Painter<'_> {
        self.paint.ensure_layer(layer);
        Painter {
            paint: &mut self.paint,
            text: &mut self.text,
            layer,
            clip,
            mask: 0,
            opacity: 1.0,
            hidden: self.hidden > 0,
            text_soft: 0.0,
            text_squash: 1.0,
        }
    }

    /// Returns a painter for the whole window, behind all widgets.
    pub fn background(&mut self) -> Painter<'_> {
        let l = self.layer(Id::new("background"), Order::Background);
        // The scene texture is padded; cover that too.
        let r = self.screen.expand(64.0);
        self.painter(l, r)
    }

    // ----- input -----

    /// Registers `rect` on `layer` for input and returns what happened to it.
    /// Parts outside `clip` do not react. Only the topmost widget under the
    /// pointer is hovered.
    pub fn interact(&mut self, id: Id, rect: Rect, clip: Rect, layer: usize, sense: Sense) -> Response {
        if self.hidden > 0 {
            return Response::idle(id, rect, None);
        }
        self.input_layer = layer;
        if self.reveal.is_some_and(|(wanted, _)| wanted == id) {
            self.reveal_rect = Some(rect);
        }
        // With the touch idiom small controls react a little around their shape.
        let target = vec2(1.0, 1.0) * self.theme.idiom.min_target();
        let area = if sense == Sense::Hover {
            rect
        } else {
            Rect::from_center_size(rect.center(), rect.size().max(target))
        };
        let visible = area.intersect(clip);
        if visible.is_positive() {
            self.hits.push(Hit { id, rect: visible, layer, sense, scroll: 0 });
        }
        let hovered = self.hovered == Some(id) && (self.active.is_none() || self.active == Some(id));
        let held = self.active == Some(id) && (self.input.down || self.input.released);
        let focused = self.focus == Some(id);
        let key_click = (focused
            && self.focus_by_key
            && matches!(sense, Sense::Click | Sense::Press)
            && (self.input.key_once(Key::Enter) || self.input.key_once(Key::Space)))
            || (sense != Sense::Hover && self.access_requested(id, &Action::Click));
        let pointer_click = match sense {
            Sense::Hover => false,
            Sense::Press => held && self.input.pressed,
            Sense::Click | Sense::Drag => held && self.input.released && hovered,
        };
        // The app reacts to a click after this frame has laid out what it
        // showed before, so the next frame has to follow without waiting for
        // more input.
        if (pointer_click || key_click || (held && self.input.released)) && self.hidden == 0 {
            self.repaint = true;
        }
        Response {
            id,
            rect,
            hovered,
            held: held && self.input.down,
            pressed: held && self.input.pressed,
            released: held && self.input.released,
            clicked: pointer_click || key_click,
            double_clicked: held && self.input.pressed && self.input.double_clicked,
            secondary_clicked: hovered && self.input.secondary_clicked,
            focused,
            changed: false,
            delta: if held { self.input.delta } else { Vec2::ZERO },
            pointer: self.input.pointer,
        }
    }

    /// Lets `id` take keyboard focus with Tab. Call it every frame the widget is
    /// visible.
    pub fn focusable(&mut self, id: Id) {
        if self.hidden > 0 {
            return;
        }
        self.focus_list.push((id, self.input_layer));
        if self.access.on
            && let Some(n) = self.access.nodes.iter_mut().rev().find(|n| n.id == id)
        {
            n.focusable = true;
        }
        if self.focus == Some(id) {
            self.focus_seen = true;
        }
    }
    /// Gives keyboard focus to `id`, or takes it away with `None`.
    pub fn set_focus(&mut self, id: Option<Id>) {
        self.focus = id;
        self.focus_seen = true;
    }
    /// Gives keyboard focus to `id` the way the Tab key does: the focus ring
    /// shows, and a scroll area around the widget brings it into view. Use it
    /// to move between widgets of your own with the arrow keys.
    pub fn move_focus_to(&mut self, id: Id) {
        self.focus = Some(id);
        self.focus_seen = true;
        self.focus_by_key = true;
        self.reveal = Some((id, 3));
        self.repaint = true;
    }
    /// Returns `true` if `id` has focus from the keyboard, which is when the focus
    /// ring shows.
    pub fn shows_focus(&self, id: Id) -> bool {
        self.focus == Some(id) && self.focus_by_key
    }
    /// Keeps the keyboard focus on `layer` and the layers above it. Something
    /// that blocks the window below it calls this in every frame it is open,
    /// so the keyboard reaches no more than the pointer does. What had focus
    /// before gets it back afterwards.
    pub(crate) fn hold_focus(&mut self, layer: usize) {
        self.hold_focus_unless_typing(layer, false);
    }

    /// Like [`Self::hold_focus`]. With `unless_typing` a text field below
    /// keeps the focus, so a list of suggestions can open while it is used.
    pub(crate) fn hold_focus_unless_typing(&mut self, layer: usize, unless_typing: bool) {
        let above = |i: usize| (self.layers[i].order, self.layers[i].z, i);
        if self.focus_held.is_none_or(|held| above(layer) > above(held.0)) {
            self.focus_held = Some((layer, unless_typing));
        }
    }

    /// Whether `layer` holds the keyboard, and did already before this frame,
    /// so a key pressed now is meant for it.
    pub(crate) fn holds_focus(&self, layer: usize) -> bool {
        self.focus_top == Some(layer)
    }

    /// Whether any widget has focus.
    pub(crate) fn has_focus(&self) -> bool {
        self.focus.is_some()
    }

    /// Makes the widget `id` a row of the menu it is in: the arrow keys, Home
    /// and End move between the rows, and typing goes to the row whose
    /// `label` starts with what is typed. `selected` marks the row a menu
    /// opened from the keyboard starts at.
    pub(crate) fn menu_row(&mut self, id: Id, rect: Rect, label: &str, selected: bool) {
        self.focusable(id);
        if self.hidden == 0 {
            let label = label.to_lowercase();
            self.menu_rows.push(MenuRow { id, layer: self.input_layer, rect, label, selected });
        }
    }

    /// Moves the focus between the rows of the menu that holds the keyboard.
    fn move_in_menu(&mut self) {
        let Some(top) = self.focus_top else { return };
        let mut rows = std::mem::take(&mut self.menu_rows);
        rows.retain(|r| r.layer == top);
        let at = self.focus.or(self.hovered).and_then(|f| rows.iter().position(|r| r.id == f));
        // Keys belong to what has the focus, such as a text field in a popup.
        if rows.is_empty() || (self.focus.is_some() && at.is_none()) {
            return;
        }
        let start = || rows.iter().position(|r| r.selected);
        let mut next = None;
        for (key, dir) in [(Key::Down, 1), (Key::Up, -1)] {
            if self.input.take_key(key) {
                next = Some(match at {
                    Some(i) => line_step(&rows, i, dir),
                    None => start().unwrap_or(if dir > 0 { 0 } else { rows.len() - 1 }),
                });
            }
        }
        for (key, dir) in [(Key::Right, 1), (Key::Left, -1)] {
            // Without a row beside this one the key is left to its submenu.
            if let Some(i) = at
                && let Some(j) = i.checked_add_signed(dir).filter(|&j| j < rows.len())
                && same_line(&rows[i].rect, &rows[j].rect)
                && self.input.take_key(key)
            {
                next = Some(j);
            }
        }
        if self.input.take_key(Key::Home) {
            next = Some(0);
        }
        if self.input.take_key(Key::End) {
            next = Some(rows.len() - 1);
        }
        let typed: String = self.input.text.chars().filter(|c| !c.is_control() && *c != ' ').collect();
        if !typed.is_empty() {
            self.input.text.clear();
            if self.time - self.menu_typed.1 > TYPE_AHEAD {
                self.menu_typed.0.clear();
            }
            self.menu_typed.0.push_str(&typed.to_lowercase());
            self.menu_typed.1 = self.time;
            next = find_row(&rows, at, &self.menu_typed.0).or(next);
        }
        if let Some(i) = next {
            self.focus = Some(rows[i].id);
            self.focus_by_key = true;
            self.reveal = Some((rows[i].id, 3));
            self.repaint = true;
        }
    }

    /// Applies [`Self::hold_focus`] of the last frame: leaves only the widgets
    /// in reach, and moves the focus off a widget below them or back to it.
    fn settle_focus(&mut self) {
        let above = |i: usize| (self.layers[i].order, self.layers[i].z, i);
        let typing_below = |held: usize| {
            self.focus.is_some()
                && self.focus == self.typing
                && self.focus_list.iter().any(|&(id, l)| Some(id) == self.focus && above(l) < above(held))
        };
        let held = self.focus_held.filter(|&(held, unless)| !(unless && typing_below(held)));
        self.focus_top = held.map(|h| h.0);
        let Some(held) = self.focus_top else {
            if let Some(before) = self.focus_before.take()
                && self.focus.is_none()
                && !self.input.pressed
            {
                self.focus = Some(before);
            }
            return;
        };
        let floor = above(held);
        if let Some(focus) = self.focus
            && self.focus_list.iter().any(|&(id, layer)| id == focus && above(layer) < floor)
        {
            self.focus_before.get_or_insert(focus);
            // A menu opened from the keyboard starts at its selected row, or
            // at the first.
            let mut rows = self.menu_rows.iter().filter(|r| r.layer == held && self.focus_by_key);
            let first = rows.clone().next();
            self.focus = rows.find(|r| r.selected).or(first).map(|r| r.id);
            self.reveal = self.focus.map(|id| (id, 3));
        }
        self.focus_list.retain(|&(_, layer)| above(layer) >= floor);
    }

    fn move_focus(&mut self, dir: i32) {
        if self.focus_list.is_empty() {
            return;
        }
        let n = self.focus_list.len() as i32;
        let at = self.focus.and_then(|f| self.focus_list.iter().position(|x| x.0 == f));
        let next = match at {
            Some(i) => (i as i32 + dir).rem_euclid(n),
            None if dir > 0 => 0,
            None => n - 1,
        };
        self.focus = Some(self.focus_list[next as usize].0);
        self.focus_by_key = true;
        self.reveal = self.focus.map(|id| (id, 3));
    }

    /// Registers a scroll area and returns the wheel movement it receives, on
    /// both axes. `rect` is taken as given, without a clip. Inside a clipped
    /// region use [`Ui::scroll_wheel`](crate::Ui::scroll_wheel), which cuts
    /// it to the clip.
    pub fn scroll_area(&mut self, id: Id, rect: Rect, layer: usize) -> Vec2 {
        self.scroll_area_axes(id, rect, layer, true, true)
    }

    /// Registers a scroll area that scrolls on the given axes and returns the
    /// wheel movement it receives. Movement on the other axis goes to the scroll
    /// area around it, so a horizontal row inside a page leaves vertical scrolling
    /// to the page.
    pub fn scroll_area_axes(&mut self, id: Id, rect: Rect, layer: usize, x: bool, y: bool) -> Vec2 {
        if self.hidden > 0 || !rect.is_positive() {
            return Vec2::ZERO;
        }
        let scroll = x as u8 | (y as u8) << 1;
        self.hits.push(Hit { id, rect, layer, sense: Sense::Hover, scroll });
        let s = self.input.scroll;
        vec2(
            if x && self.scroll_target[0] == Some(id) { s.x } else { 0.0 },
            if y && self.scroll_target[1] == Some(id) { s.y } else { 0.0 },
        )
    }

    /// Returns `true` while `id` is being pressed or dragged.
    pub fn is_active(&self, id: Id) -> bool {
        self.active == Some(id)
    }
    /// Makes `id` the target of the current press or drag.
    pub fn grab(&mut self, id: Id) {
        self.active = Some(id);
    }
    /// Presses act as those of a finger: they come from a touch screen, or
    /// the theme shows the touch idiom.
    pub(crate) fn by_touch(&self) -> bool {
        self.input.touch || self.theme.idiom == Idiom::Touch
    }
    /// The current press started in `area` of `layer`, on nothing that needs
    /// the drag itself.
    pub(crate) fn may_take(&self, area: Rect, layer: usize) -> bool {
        let free = match self.press_hit {
            Some(h) => h.layer == layer && h.sense != Sense::Drag && self.active.is_none_or(|a| a == h.id),
            None => self.active.is_none(),
        };
        free && self.hidden == 0 && self.input.down && area.contains(self.input.press_origin)
    }
    /// Hands the current press to `id` once it moved along `axis`, 0 for x and
    /// 1 for y, if it may be taken. Returns `true` in the frame it does.
    pub(crate) fn take_drag(&mut self, id: Id, area: Rect, layer: usize, axis: usize) -> bool {
        let Some(p) = self.input.pointer else { return false };
        let by = (p - self.input.press_origin).abs();
        let (along, across) = if axis == 0 { (by.x, by.y) } else { (by.y, by.x) };
        let take = along > SLOP && along > across * 1.2 && self.may_take(area, layer);
        if take {
            self.active = Some(id);
        }
        take
    }
    /// Returns `true` while any widget is being pressed or dragged.
    pub fn any_active(&self) -> bool {
        self.active.is_some()
    }

    // ----- glass -----

    /// Returns how the glass element `id` should look over what is behind it.
    /// With `adaptive` set, small elements switch between light and dark with the
    /// backdrop. Large surfaces keep the theme appearance.
    pub fn backdrop(&mut self, id: Id, adaptive: bool) -> Backdrop {
        let dark_theme = self.theme.dark;
        let theme_adaptive = self.theme.adaptive;
        let f = self.frame;
        let dt = self.dt;
        let now = self.time;
        let a = self.adapt.entry(id.0).or_insert_with(|| Adapt {
            mean: if dark_theme { 0.1 } else { 0.9 },
            is_dark: dark_theme,
            ..Default::default()
        });
        a.used = f;
        a.used_time = now;
        if !adaptive || !theme_adaptive {
            a.is_dark = dark_theme;
        } else if a.known {
            // Hysteresis keeps the style stable over mid tones. Dark appearance
            // only gives way to really bright content and the other way round.
            let (to_dark, to_light) = if dark_theme { (0.62, 0.78) } else { (0.30, 0.44) };
            if a.is_dark && a.mean > to_light {
                a.is_dark = false;
            } else if !a.is_dark && a.mean < to_dark {
                a.is_dark = true;
            }
        }
        let mut moving = a.dark.step(a.is_dark as u32 as f32, Tuning::new(0.32, 1.0), dt);
        moving |= a.boost.step((a.dev * 4.0).min(1.0), Tuning::new(0.4, 1.0), dt);
        let out =
            Backdrop { darkness: a.dark.value.clamp(0.0, 1.0), shadow_boost: a.boost.value.clamp(0.0, 1.0) };
        if moving {
            self.repaint = true;
        }
        out
    }

    /// Feed measurements from the renderer. Returns true when a redraw would
    /// look different.
    pub(crate) fn apply_stats(&mut self, stats: &[(u64, f32, f32)]) -> bool {
        let mut changed = false;
        for &(k, mean, dev) in stats {
            if let Some(a) = self.adapt.get_mut(&k) {
                if !a.known {
                    changed = true;
                    a.known = true;
                    // First measurement: adopt without a visible transition.
                    if self.theme.adaptive && a.frame_young(self.frame) {
                        a.dark = Spring::default();
                    }
                }
                changed |= (a.mean - mean).abs() > 0.012 || (a.dev - dev).abs() > 0.02;
                a.mean = mean;
                a.dev = dev;
            }
        }
        changed
    }

    /// Adapts `glass` to what is behind it and has the backdrop measured for the
    /// next frame. Call it before painting glass you build yourself.
    pub fn prepare_glass(&mut self, id: Id, glass: &mut Glass, adaptive: bool) -> Backdrop {
        let a = self.backdrop(id, adaptive);
        glass.darkness = Some(a.darkness);
        glass.shadow_boost = a.shadow_boost;
        glass.stat_key = Some(id.0);
        a
    }

    // ----- accessibility -----

    /// Turns collecting the accessibility tree on or off. The window host turns it
    /// on when a screen reader asks for the tree.
    pub fn set_accessibility(&mut self, on: bool) {
        self.access.on = on;
        self.repaint = true;
    }
    /// Returns `true` while the accessibility tree is collected.
    pub fn accessibility(&self) -> bool {
        self.access.on
    }

    /// Describes an element for screen readers. Returns `None` while none is
    /// listening, so building labels costs nothing then.
    /// [`Ui::access`](crate::Ui::access) fills in the layer for you.
    pub fn access_node(&mut self, id: Id, role: Role, rect: Rect, layer: usize) -> Option<&mut Node> {
        if !self.access.on || self.hidden > 0 {
            return None;
        }
        let mut n = Node::new(id, role, rect);
        n.layer = layer;
        n.focusable = self.focus_list.iter().any(|f| f.0 == id);
        self.access.nodes.push(n);
        self.access.nodes.last_mut()
    }

    /// Labels the node `id` described this frame, for widgets without text of
    /// their own, such as sliders.
    pub fn access_label(&mut self, id: Id, label: impl Into<String>) {
        if let Some(n) = self.access.nodes.iter_mut().rev().find(|n| n.id == id) {
            n.label = label.into();
        }
    }

    /// Labels every node described since `from` (an index into
    /// [`Self::access_nodes`]) that has no label yet. Settings rows use it to name
    /// the switch or slider at their end.
    pub fn access_label_since(&mut self, from: usize, label: &str) {
        for n in self.access.nodes.iter_mut().skip(from) {
            if n.label.is_empty() && n.role != Role::Label {
                n.label = label.to_string();
            }
        }
    }

    /// Returns the nodes described so far this frame.
    pub fn access_nodes(&self) -> &[Node] {
        &self.access.nodes
    }

    /// Returns `true` if a screen reader asked for `action` on `id` this frame.
    pub fn access_requested(&self, id: Id, action: &Action) -> bool {
        self.access.requests.iter().any(|(i, x)| *i == id && x == action)
    }

    /// Forgets what a screen reader asked of `id`, a disabled widget.
    pub(crate) fn drop_access_requests(&mut self, id: Id) {
        self.access.requests.retain(|r| r.0 != id);
    }

    /// Returns the text a screen reader wants to put into the field `id`.
    pub fn take_access_text(&mut self, id: Id) -> Option<String> {
        let i =
            self.access.requests.iter().position(|(i, a)| *i == id && matches!(a, Action::SetValue(_)))?;
        match self.access.requests.remove(i).1 {
            Action::SetValue(s) => Some(s),
            _ => None,
        }
    }

    /// Returns the value a screen reader wants to give the slider or stepper `id`.
    pub fn take_access_number(&mut self, id: Id) -> Option<f64> {
        let i =
            self.access.requests.iter().position(|(i, a)| *i == id && matches!(a, Action::SetNumber(_)))?;
        match self.access.requests.remove(i).1 {
            Action::SetNumber(v) => Some(v),
            _ => None,
        }
    }

    fn access_request(&mut self, id: Id, a: Action) {
        self.repaint = true;
        match &a {
            Action::Focus => {
                self.focus = Some(id);
                self.focus_by_key = true;
                self.reveal = Some((id, 3));
            }
            Action::Blur => {
                if self.focus == Some(id) {
                    self.focus = None;
                }
            }
            // Steps arrive as arrow keys, which every adjustable widget handles.
            Action::Increment | Action::Decrement => {
                self.focus = Some(id);
                self.focus_by_key = true;
                let k = if a == Action::Increment { Key::Right } else { Key::Left };
                self.input.keys.push((k, Default::default()));
            }
            Action::ReplaceSelection(t) => {
                self.focus = Some(id);
                self.input.text.push_str(t);
            }
            Action::Click | Action::SetValue(_) | Action::SetNumber(_) => {}
        }
        self.access.requests.push((id, a));
    }

    /// Returns the full accessibility tree of the last frame for AccessKit.
    pub fn access_update(&self, title: &str) -> accesskit::TreeUpdate {
        let layers: Vec<LayerInfo> = self
            .drawn
            .iter()
            .map(|&i| LayerInfo { index: i, id: self.layers[i].id, order: self.layers[i].order })
            .collect();
        crate::accessibility::tree(
            &self.access.nodes,
            &layers,
            self.focus,
            self.pixels_per_point,
            self.screen,
            title,
        )
    }

    // ----- glass taken over by an overlay -----

    /// Takes over the glass of the control `id` for this frame, for an
    /// overlay that grows out of the control and flows back into it, such as
    /// a [`Sheet`](crate::widgets::sheet::Sheet) opened from a toolbar
    /// button. Call it every frame the overlay draws the glass. The control
    /// leaves its glass and content out while [`Self::glass_taken`] is `true`.
    pub fn take_glass(&mut self, id: Id) {
        let frame = self.frame;
        match self.taken.iter_mut().find(|t| t.0 == id) {
            Some(t) => t.1 = frame,
            None => self.taken.push((id, frame)),
        }
    }

    /// Returns `true` while an overlay holds the glass of the control `id`,
    /// see [`Self::take_glass`]. A control draws before the overlay in a
    /// frame, so it goes by what the overlay did in the frame before as well.
    pub fn glass_taken(&self, id: Id) -> bool {
        let frame = self.frame;
        self.taken.iter().any(|t| t.0 == id && t.1 + 1 >= frame)
    }

    /// Paints what `f` paints into `layer` scaled by `scale` around `from`,
    /// which lands on `to`, all in points. Input is not moved with it, so
    /// content painted this way should take no input until the scale is 1.
    pub(crate) fn paint_scaled(
        &mut self,
        layer: usize,
        from: Vec2,
        to: Vec2,
        scale: f32,
        f: impl FnOnce(&mut Context),
    ) {
        let mark = self.paint.mark(layer);
        f(self);
        if (scale - 1.0).abs() > 1e-4 || (to - from).length() > 1e-3 {
            let ppp = self.pixels_per_point;
            self.paint.transform_since(mark, from * ppp, to * ppp, scale);
        }
    }

    // ----- morphing between views -----

    /// Moves an element from the view that showed it before to the view that
    /// shows it now, such as a cover that grows from a grid into a detail
    /// page.
    ///
    /// Call it every frame the element is drawn, with the same `key` from
    /// every view, the `view` that draws it, and where that view puts it.
    /// Draw the element at the returned rectangle. While the view stays the
    /// same, the result is `rect`. When the view changes, it travels from the
    /// old place to `rect` on a spring. An element that was not drawn for 20
    /// seconds starts over where it is.
    ///
    /// ```
    /// # use rust_glass::prelude::*;
    /// # fn f(ui: &mut Ui, image: ImageId, open: bool) {
    /// let key = Id::new(("cover", 7));
    /// let (view, place) = if open {
    ///     (Id::new("detail"), rect(40.0, 40.0, 320.0, 320.0))
    /// } else {
    ///     (Id::new("grid"), ui.allocate(vec2(120.0, 120.0)))
    /// };
    /// let shown = ui.ctx.morph(key, view, place);
    /// ui.painter().image(shown, 14.0, image, rect(0.0, 0.0, 1.0, 1.0), Color::WHITE);
    /// # }
    /// ```
    pub fn morph(&mut self, key: Id, view: Id, rect: Rect) -> Rect {
        let frame = self.frame;
        let fresh = Morph { view, shape: SpringRect::new(rect), target: rect, moving: false, seen: frame };
        let mut morph = match self.morphs.get(&key) {
            Some(m) if frame - m.seen < 1200 => *m,
            _ => fresh,
        };
        if morph.view != view {
            morph.view = view;
            morph.moving = true;
        } else if morph.moving {
            // The view moved its place while the element travels to it, as
            // when the page scrolls. Carry the element along, so it does not
            // trail behind or drift once it seems to have arrived.
            let carried = rect.center() - morph.target.center();
            morph.shape.center.x.value += carried.x;
            morph.shape.center.y.value += carried.y;
        }
        morph.target = rect;
        let shown = if morph.moving {
            let center = self.tuning(Tuning::new(0.38, 0.86));
            let size = self.tuning(Tuning::new(0.38, 0.94));
            let springing = morph.shape.step(rect, center, size, self.dt);
            // Done once it is a fraction of a point away and nearly still,
            // rather than when the spring has died out completely.
            let s = &morph.shape;
            let off = (s.rect().min - rect.min).abs().max((s.rect().max - rect.max).abs());
            let speed = s.center.velocity().abs().max(s.size.velocity().abs());
            morph.moving = springing && (off.x.max(off.y) > 0.25 || speed.x.max(speed.y) > 8.0);
            self.repaint = true;
            if morph.moving { morph.shape.rect() } else { rect }
        } else {
            morph.shape = SpringRect::new(rect);
            rect
        };
        morph.seen = frame;
        self.morphs.insert(key, morph);
        shown
    }

    /// Returns `true` while the element `key` travels between views.
    pub fn is_morphing(&self, key: Id) -> bool {
        self.morphs.get(&key).is_some_and(|m| m.moving)
    }

    // ----- drag and drop -----

    /// Picks up `payload`. [`Ui::drag_source`](crate::Ui::drag_source) calls it
    /// for you.
    pub fn start_drag(&mut self, source: Id, payload: Box<dyn Any>, grab: Vec2, size: Vec2) {
        self.drag = Some(Drag { source, payload, grab, size });
        self.active = Some(source);
        self.repaint = true;
    }
    /// Returns the id of the widget being dragged.
    pub fn dragged_id(&self) -> Option<Id> {
        self.drag.as_ref().map(|d| d.source)
    }
    /// Returns the payload being dragged, if it has type `P`.
    pub fn dragged<P: Clone + 'static>(&self) -> Option<P> {
        self.drag.as_ref()?.payload.downcast_ref::<P>().cloned()
    }
    /// Returns where the dragged item is drawn: at the pointer, keeping the
    /// offset where it was grabbed.
    pub fn drag_rect(&self) -> Option<Rect> {
        let d = self.drag.as_ref()?;
        let p = self.input.pointer?;
        Some(Rect::from_min_size(p - d.grab, d.size))
    }
    /// Returns `true` while a payload of type `P` is dragged over `rect`.
    pub fn drag_over<P: 'static>(&self, rect: Rect) -> bool {
        self.hidden == 0
            && self.drag.as_ref().is_some_and(|d| d.payload.is::<P>())
            && self.input.pointer.is_some_and(|p| rect.contains(p))
    }
    /// Returns the payload when it is released over `rect`. Only the first caller
    /// gets it.
    pub fn take_drop<P: 'static>(&mut self, rect: Rect) -> Option<P> {
        if !self.input.released || !self.drag_over::<P>(rect) {
            return None;
        }
        let d = self.drag.take()?;
        self.repaint = true;
        d.payload.downcast::<P>().ok().map(|b| *b)
    }

    // ----- misc -----

    /// Adds an image of `width` by `height` pixels in RGBA order, 8 bits per
    /// channel, and returns its id. Draw it with [`Ui::image`](crate::Ui::image)
    /// or [`Painter::image`](crate::Painter::image). An image larger than the
    /// GPU takes is stored at a smaller size, and one without pixels shows
    /// nothing.
    ///
    /// # Panics
    ///
    /// When `rgba` does not hold exactly `width * height * 4` bytes.
    pub fn add_image(&mut self, width: u32, height: u32, rgba: Vec<u8>) -> ImageId {
        let bytes = width as u64 * height as u64 * 4;
        assert_eq!(rgba.len() as u64, bytes, "image data does not match its size");
        let id = ImageId(self.next_image);
        self.next_image += 1;
        if bytes == 0 {
            return id;
        }
        self.uploads.push(ImageUpload { id, w: width, h: height, rgba });
        id
    }

    /// The renderer lost what it was given: glyphs are rasterized again.
    pub(crate) fn graphics_lost(&mut self) {
        self.text.restart_atlas();
        self.repaint = true;
    }

    /// Frees an image added with [`Self::add_image`]. Drawing it afterwards shows
    /// nothing.
    pub fn remove_image(&mut self, id: ImageId) {
        self.removed_images.push(id);
    }

    /// Hides the window. The app keeps running; [`Self::show_window`] brings
    /// it back.
    pub fn hide_window(&mut self) {
        self.host_commands.push(HostCommand::Hide);
    }
    /// Shows the window and brings it to the front.
    pub fn show_window(&mut self) {
        self.host_commands.push(HostCommand::Show);
    }

    /// Puts `text` on the clipboard.
    pub fn copy_text(&mut self, text: impl Into<String>) {
        self.host_commands.push(HostCommand::Copy(text.into()));
    }

    /// Returns the size of `text` in one line at `size` points.
    pub fn measure(&mut self, text: &str, size: f32, weight: Weight) -> Vec2 {
        self.text.layout(text, &TextStyle::new(size).weight(weight)).size
    }

    /// Shows a short message at the top of the window for a few seconds.
    pub fn toast(&mut self, icon: Option<crate::icon::Icon>, text: impl Into<String>) {
        self.toasts.push(crate::widgets::toast::ToastState::new(icon, text.into()));
    }
    pub(crate) fn take_toasts(&mut self) -> Vec<crate::widgets::toast::ToastState> {
        std::mem::take(&mut self.toasts)
    }
    pub(crate) fn put_toasts(&mut self, t: Vec<crate::widgets::toast::ToastState>) {
        self.toasts = t;
    }

    /// Returns `true` if the popup `id` is open.
    pub fn popup_open(&self, id: Id) -> bool {
        self.open_popups.contains(&id)
    }
    /// Opens or closes the popup `id`.
    pub fn set_popup(&mut self, id: Id, open: bool) {
        if open {
            self.open_popups.insert(id);
        } else {
            self.open_popups.remove(&id);
        }
        self.repaint = true;
    }
    /// Opens the popup `id` if it is closed, and closes it if it is open.
    pub fn toggle_popup(&mut self, id: Id) {
        let o = !self.popup_open(id);
        self.set_popup(id, o);
    }

    /// Returns `true` if nothing drew the popup `id` since the frame `seen`
    /// names, as when the app showed another page. It starts over then, and
    /// closes unless the app opened it again meanwhile. `seen` also says
    /// whether it was open in that frame.
    pub(crate) fn popup_left(&mut self, id: Id, seen: (u64, bool)) -> bool {
        let left = seen.0 + 1 < self.frame;
        if left && seen.1 {
            self.set_popup(id, false);
        }
        left
    }

    /// Returns `true` if the pointer was pressed this frame outside `rect`,
    /// with either button.
    pub fn pressed_outside(&self, rect: Rect) -> bool {
        (self.input.pressed || self.input.secondary_clicked)
            && self.input.pointer.is_some_and(|p| !rect.contains(p))
    }

    /// Returns the pointer position, or `fallback` while the pointer is outside
    /// the window.
    pub fn pointer_or(&self, fallback: Vec2) -> Vec2 {
        self.input.pointer.unwrap_or(fallback)
    }
}

impl Adapt {
    fn frame_young(&self, frame: u64) -> bool {
        self.used + 4 >= frame
    }
}

/// A row of a menu, see [`Context::menu_row`].
struct MenuRow {
    id: Id,
    layer: usize,
    rect: Rect,
    /// In lowercase.
    label: String,
    selected: bool,
}

/// Seconds after which typing in a menu starts a new word.
const TYPE_AHEAD: f64 = 1.0;

/// Whether two menu rows are side by side, as those of a palette are.
fn same_line(a: &Rect, b: &Rect) -> bool {
    a.min.y < b.center().y && b.center().y < a.max.y
}

/// The row above or below row `at`, on to the other end after the last. Of
/// rows side by side it is the one closest to the column of `at`.
fn line_step(rows: &[MenuRow], at: usize, dir: isize) -> usize {
    let n = rows.len() as isize;
    let from = &rows[at].rect;
    let other = |i: isize| (at as isize + dir * i).rem_euclid(n) as usize;
    let Some(line) = (1..n).map(other).find(|&i| !same_line(from, &rows[i].rect)) else { return at };
    let off = |i: usize| (rows[i].rect.center().x - from.center().x).abs();
    (0..rows.len())
        .filter(|&i| same_line(&rows[line].rect, &rows[i].rect))
        .min_by(|&a, &b| off(a).total_cmp(&off(b)))
        .unwrap_or(line)
}

/// The row whose label starts with `typed`. One letter, typed once or again
/// and again, goes through the rows that start with it.
fn find_row(rows: &[MenuRow], at: Option<usize>, typed: &str) -> Option<usize> {
    let first = typed.chars().next()?;
    let one = typed.chars().all(|c| c == first);
    let whole = |i: &usize| rows[*i].label.starts_with(typed);
    let n = rows.len();
    let from = at.unwrap_or(n - 1);
    if !one {
        return (0..n).map(|i| (at.unwrap_or(0) + i) % n).find(whole);
    }
    (1..=n).map(|i| (from + i) % n).find(|&i| rows[i].label.starts_with(first))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::rect;

    fn frame(ctx: &mut Context, ev: &[Event], f: impl FnOnce(&mut Context)) {
        let t = ctx.time + 1.0 / 60.0;
        ctx.begin_frame(vec2(200.0, 200.0), 1.0, t, ev);
        f(ctx);
        ctx.end_frame();
    }

    #[test]
    fn topmost_layer_gets_the_click() {
        let mut c = Context::new();
        let (low, high) = (Id::new("low"), Id::new("high"));
        let mut got = (false, false);
        let mut run = |c: &mut Context, ev: &[Event]| {
            frame(c, ev, |c| {
                let a = c.layer(Id::new("a"), Order::Content);
                let b = c.layer(Id::new("b"), Order::Popup);
                let r = rect(0.0, 0.0, 100.0, 100.0);
                got.1 |= c.interact(high, r, r, b, Sense::Click).clicked;
                got.0 |= c.interact(low, r, r, a, Sense::Click).clicked;
            });
        };
        run(&mut c, &[Event::PointerMoved(vec2(10.0, 10.0))]);
        run(&mut c, &[Event::PointerDown]);
        run(&mut c, &[Event::PointerUp]);
        assert_eq!(got, (false, true));
    }

    #[test]
    fn tab_moves_focus_and_space_clicks() {
        let mut c = Context::new();
        let (a, b) = (Id::new("a"), Id::new("b"));
        let mut clicked = None;
        let mut run = |c: &mut Context, ev: &[Event]| {
            frame(c, ev, |c| {
                let l = c.layer(Id::new("l"), Order::Content);
                for id in [a, b] {
                    c.focusable(id);
                    if c.interact(id, rect(0.0, 0.0, 9.0, 9.0), Rect::EVERYTHING, l, Sense::Click).clicked {
                        clicked = Some(id);
                    }
                }
            });
        };
        run(&mut c, &[]);
        run(&mut c, &[Event::Key(Key::Tab)]);
        run(&mut c, &[Event::Key(Key::Tab)]);
        run(&mut c, &[Event::Key(Key::Space)]);
        assert_eq!(clicked, Some(b));
    }

    #[test]
    fn glass_flips_with_hysteresis() {
        let mut c = Context::new();
        c.theme.adaptive = true;
        let id = Id::new("g");
        let settle = |c: &mut Context, luma: f32| {
            let mut d = 0.0;
            for _ in 0..120 {
                c.apply_stats(&[(id.0, luma, 0.0)]);
                frame(c, &[], |c| d = c.backdrop(id, true).darkness);
            }
            d
        };
        assert_eq!(settle(&mut c, 0.9), 0.0);
        assert_eq!(settle(&mut c, 0.36), 0.0);
        assert_eq!(settle(&mut c, 0.1), 1.0);
        assert_eq!(settle(&mut c, 0.36), 1.0);
        assert_eq!(settle(&mut c, 0.6), 0.0);
    }

    #[test]
    fn morph_follows_its_view_and_travels_to_a_new_one() {
        let mut c = Context::new();
        let key = Id::new("cover");
        let (grid, detail) = (Id::new("grid"), Id::new("detail"));
        let small = rect(10.0, 10.0, 50.0, 50.0);
        let large = rect(100.0, 100.0, 200.0, 200.0);
        let mut shown = Rect::default();
        frame(&mut c, &[], |c| shown = c.morph(key, grid, small));
        assert_eq!(shown, small);
        // Same view, new place: follows at once, as when a list scrolls.
        let moved = small.translate(vec2(0.0, 30.0));
        frame(&mut c, &[], |c| shown = c.morph(key, grid, moved));
        assert_eq!(shown, moved);
        // Another view: travels there.
        frame(&mut c, &[], |c| shown = c.morph(key, detail, large));
        assert!(shown.width() < large.width() && shown.min.x < large.min.x, "{shown:?}");
        assert!(c.is_morphing(key));
        for _ in 0..120 {
            frame(&mut c, &[], |c| shown = c.morph(key, detail, large));
        }
        assert_eq!(shown, large);
        assert!(!c.is_morphing(key));
    }
}
