//! The memory as a brain that can be turned, with the project's code in it.
//! Everything in the picture also stands in the list next to it.

mod canvas;
mod inspector;
mod layout;
mod list;
mod raster;
mod scene;
mod world;

use std::collections::BTreeSet;
use std::sync::Arc;

use cortex_core::api::{NodeDetail, graph_data_with_code, node_detail, search_lite};
use rust_glass::input::Key;
use rust_glass::prelude::*;

use super::{Found, number, start};
use crate::look;
use crate::shell::{Page, Shell};
use crate::words::{t, tf};
use scene::{Item, Known, Layer, Links, Scene, Wanted};

pub use canvas::Picture;

/// Files that a search for memories shows at most.
const MOST_FOUND: usize = 200;
const PAUSE_MS: i64 = 160;
/// How long the replay of the memory takes, however old it is.
const REPLAY_MS: i64 = 10_000;

pub struct State {
    read: Found<Known>,
    /// What is on the screen now, from `read`.
    known: Option<Arc<Known>>,
    wanted: Wanted,
    scene: Scene,
    /// Raised with each change of the scene or of how it looks.
    version: u64,
    is_old: bool,

    look: canvas::Look,
    /// Where the picture was drawn last.
    rect: Rect,
    /// Where the look is moving to.
    goal: Option<canvas::Look>,
    rotates: bool,
    xray: bool,
    labels: bool,
    /// What the pointer is on, in the picture and in the list.
    pointed: Option<Item>,
    pointed_row: Option<Item>,

    open_folders: BTreeSet<usize>,
    /// When the replay of the memory began.
    replay: Option<i64>,
    query: String,
    typed: Option<i64>,
    /// Raised with each search, so that a late answer is dropped.
    asked: u64,
    search_field: Option<Id>,
    /// In a narrow window the list lies over the picture when asked for.
    list_open: bool,

    detail: Found<NodeDetail>,
    outline: Found<String>,
    all_uses: bool,
    all_users: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            read: Found::default(),
            known: None,
            wanted: Wanted::default(),
            scene: Scene::default(),
            version: 0,
            is_old: true,
            look: canvas::Look::default(),
            rect: Rect::from_min_size(Vec2::ZERO, Vec2::ZERO),
            goal: None,
            rotates: false,
            xray: false,
            labels: true,
            pointed: None,
            pointed_row: None,
            open_folders: BTreeSet::new(),
            replay: None,
            query: String::new(),
            typed: None,
            asked: 0,
            search_field: None,
            list_open: false,
            detail: Found::default(),
            outline: Found::default(),
            all_uses: false,
            all_users: false,
        }
    }
}

/// What was pressed while the page was drawn; done after it.
enum Wish {
    Choose(Option<Item>),
    /// Pressed in the picture: a folder opens in place when memories are
    /// shown too.
    Pick(Item),
    Folder(Option<usize>),
    /// A folder of the list: open or close it there, and open it in the
    /// picture of the code.
    Unfold(usize),
    ViewIn(Layer),
    Changed,
    ClearFilters,
    Frame,
    Add,
    CodeSettings,
}

const LAYERS: [Layer; 3] = [Layer::Memory, Layer::Code, Layer::Both];
const LINKS: [Links; 3] = [Links::Off, Links::Chosen, Links::All];

fn position<T: PartialEq>(list: &[T], wanted: &T) -> usize {
    list.iter().position(|v| v == wanted).unwrap_or(0)
}

pub fn load(shell: &mut Shell) {
    if shell.here.pages.map.known.is_none() {
        let kept = |name: &str, usual: usize| {
            let kept = shell.kept(name).as_u64();
            kept.map_or(usual, |at| (at as usize).min(2))
        };
        let (layer, links) = (kept("map_layer", 2), kept("map_links", 1));
        let mine = &mut shell.here.pages.map;
        mine.wanted.layer = LAYERS[layer];
        mine.wanted.links = LINKS[links];
    }
    shell.read(
        "graph_data",
        |p| &mut p.map.read,
        |store, project| Ok(Known::new(graph_data_with_code(store, project, true)?)),
    );
    load_chosen(shell);
}

/// What stands next to the picture about the chosen item.
fn load_chosen(shell: &mut Shell) {
    let mine = &shell.here.pages.map;
    let (Some(known), Some(item)) = (&mine.known, mine.wanted.chosen) else {
        return;
    };
    match item {
        Item::Memory(at) => {
            let id = known.graph.nodes[at].id.clone();
            shell.read(
                "node_detail",
                |p| &mut p.map.detail,
                move |store, project| node_detail(store, project, &id),
            );
        }
        Item::File(at) => {
            const SYMBOLS: usize = 200;
            let path = known.graph.code.files[at].path.clone();
            shell.read(
                "code_outline",
                |p| &mut p.map.outline,
                move |store, project| {
                    super::code::refresh(store, project)?;
                    store.code_outline(project, Some(&path), SYMBOLS)
                },
            );
        }
        Item::Folder(_) => {}
    }
}

pub fn images_lost(shell: &mut Shell) {
    shell.here.picture = Picture::default();
}

/// Take what was read, and find what was chosen in it again.
fn renew(mine: &mut State) {
    let Some(new) = mine.read.get() else {
        return;
    };
    if let Some(old) = &mine.known {
        if Arc::ptr_eq(old, &new) {
            return;
        }
        let find = |item| new.find(old, item);
        let folder = |at: usize| match find(Item::Folder(at)) {
            Some(Item::Folder(at)) => Some(at),
            _ => None,
        };
        mine.wanted.chosen = mine.wanted.chosen.and_then(find);
        mine.wanted.folder = mine.wanted.folder.and_then(folder);
        mine.open_folders = mine
            .open_folders
            .iter()
            .filter_map(|f| folder(*f))
            .collect();
        if mine.wanted.found.take().is_some() {
            mine.typed = Some(0);
        }
    }
    mine.pointed = None;
    mine.pointed_row = None;
    mine.known = Some(new);
    mine.is_old = true;
}

fn choose(shell: &mut Shell, item: Option<Item>) {
    let mine = &mut shell.here.pages.map;
    let Some(known) = mine.known.clone() else {
        return;
    };
    mine.is_old = true;
    match item {
        None => {
            // From one file back to its folder.
            let was_file = matches!(mine.wanted.chosen, Some(Item::File(_)));
            mine.wanted.chosen = None;
            if was_file && mine.wanted.layer == Layer::Code {
                mine.frame();
            }
            return;
        }
        Some(Item::Folder(at)) => {
            mine.wanted.layer = Layer::Code;
            mine.wanted.folder = Some(at);
            mine.wanted.chosen = None;
            mine.open_folders.insert(at);
            mine.frame();
            return;
        }
        Some(Item::File(at)) => {
            let file = &known.graph.code.files[at];
            let folder = known.code.folder_of[at];
            mine.wanted.layer = Layer::Code;
            mine.wanted.folder = Some(folder);
            mine.open_folders.insert(folder);
            mine.wanted.hidden_langs.remove(&file.lang);
            if !mine.wanted.shows_file(&known, at) {
                mine.wanted.path.clear();
            }
            mine.outline = Found::default();
            (mine.all_uses, mine.all_users) = (false, false);
        }
        Some(Item::Memory(at)) => {
            if mine.wanted.layer == Layer::Code {
                mine.wanted.layer = Layer::Both;
            }
            mine.wanted.hidden_regions[known.region(at)] = false;
            if !mine.wanted.shows_memory(&known, at) {
                mine.wanted.until = None;
            }
            mine.detail = Found::default();
        }
    }
    mine.wanted.chosen = item;
    // Next to folders the whole brain stays in view.
    if mine.wanted.layer != Layer::Both {
        mine.frame();
    }
    load_chosen(shell);
}

impl State {
    /// Look at what is open: a file, a folder, a memory or the whole brain.
    fn frame(&mut self) {
        let Some(known) = &self.known else {
            return;
        };
        let wanted = &self.wanted;
        let (target, radius) = match (wanted.layer, wanted.chosen, wanted.folder) {
            (Layer::Code, Some(Item::File(_)), _) => (layout::MIDDLE, 0.62),
            (Layer::Code, _, Some(folder)) => (known.code.folders[folder].spot, 0.42),
            (Layer::Memory | Layer::Both, Some(Item::Memory(at)), _) => {
                (known.memory_spots[at], 0.45)
            }
            (Layer::Both, Some(Item::File(_)), _) => {
                let at = wanted.chosen.and_then(|item| self.scene.at.get(&item));
                let spot = at.map_or(world::CENTER, |at| self.scene.nodes[*at].spot);
                (spot, 0.45)
            }
            _ => (world::CENTER, canvas::WHOLE),
        };
        self.goal = Some(canvas::Look {
            target,
            radius,
            ..self.look
        });
    }

    fn is_empty(&self) -> bool {
        let known = self.known.as_ref();
        known.is_some_and(|k| k.graph.nodes.is_empty() && k.graph.code.files.is_empty())
    }
}

fn search(shell: &mut Shell) {
    let mine = &mut shell.here.pages.map;
    mine.typed = None;
    mine.asked += 1;
    let (asked, text) = (mine.asked, mine.query.trim().to_string());
    if text.is_empty() {
        mine.wanted.found = None;
        mine.is_old = true;
        return;
    }
    shell.with_project_or(
        "search_memories",
        move |store, project| search_lite(store, project, &text, None, MOST_FOUND),
        move |shell, result| {
            let mine = &mut shell.here.pages.map;
            if mine.asked != asked {
                return;
            }
            match result {
                Ok(hits) => {
                    let Some(known) = &mine.known else {
                        return;
                    };
                    let at = |id: &String| known.memory_at.get(id).copied();
                    mine.wanted.found = Some(hits.iter().filter_map(|h| at(&h.node.id)).collect());
                    mine.is_old = true;
                }
                Err(why) => {
                    shell.say(format!(
                        "{}: {}",
                        t("brain.searchError"),
                        super::problem(&why)
                    ));
                }
            }
        },
    );
}

fn fulfil(shell: &mut Shell, wish: Wish) {
    let mine = &mut shell.here.pages.map;
    match wish {
        Wish::Choose(item) => choose(shell, item),
        Wish::Pick(Item::Folder(at)) if mine.wanted.layer == Layer::Both => {
            mine.open_folders.insert(at);
        }
        Wish::Pick(item) => choose(shell, Some(item)),
        Wish::Folder(None) => {
            mine.wanted.folder = None;
            mine.wanted.chosen = None;
            mine.is_old = true;
            mine.frame();
        }
        Wish::Folder(Some(at)) => choose(shell, Some(Item::Folder(at))),
        Wish::Unfold(at) => {
            let was_there = mine.open_folders.remove(&at);
            if !was_there {
                mine.open_folders.insert(at);
            }
            let is_searched = !mine.wanted.path.trim().is_empty();
            let has_file = matches!(mine.wanted.chosen, Some(Item::File(_)));
            if mine.wanted.layer != Layer::Code || is_searched || has_file {
                return;
            }
            if !was_there {
                choose(shell, Some(Item::Folder(at)));
            } else if mine.wanted.folder == Some(at) {
                fulfil(shell, Wish::Folder(None));
            }
        }
        Wish::ViewIn(layer) => {
            mine.wanted.layer = layer;
            mine.rebuild();
            mine.frame();
            keep(shell);
        }
        Wish::Changed => {
            mine.is_old = true;
            keep(shell);
        }
        Wish::ClearFilters => {
            mine.wanted.hidden_regions = [false; 7];
            mine.wanted.hidden_langs.clear();
            mine.wanted.path.clear();
            mine.wanted.until = None;
            mine.replay = None;
            mine.is_old = true;
        }
        Wish::Frame => mine.frame(),
        Wish::Add => super::memory::add(shell),
        Wish::CodeSettings => super::settings::go(shell, "code"),
    }
}

fn keep(shell: &mut Shell) {
    let wanted = &shell.here.pages.map.wanted;
    let layer = position(&LAYERS, &wanted.layer);
    let links = position(&LINKS, &wanted.links);
    if shell.kept("map_layer").as_u64() != Some(layer as u64) {
        shell.keep("map_layer", layer.into());
    }
    if shell.kept("map_links").as_u64() != Some(links as u64) {
        shell.keep("map_links", links.into());
    }
}

impl State {
    /// First and last time at which a memory was made.
    fn times(&self) -> Option<(i64, i64)> {
        let made = self.known.as_ref()?.graph.nodes.iter();
        let made = made.map(|n| n.created_at);
        Some((made.clone().min()?, made.max()?))
    }

    /// Shows the memory as it was at this part of its life, 1 is today.
    fn show_until(&mut self, part: f64) {
        let Some((first, last)) = self.times() else {
            return;
        };
        let until = first + ((last - first) as f64 * part) as i64;
        let until = (part < 1.0).then_some(until);
        if self.wanted.until != until {
            self.wanted.until = until;
            self.is_old = true;
        }
    }

    /// One step of the replay; tells whether it still runs.
    fn replays(&mut self) -> bool {
        let Some(began) = self.replay else {
            return false;
        };
        let part = (crate::when::now_ms() - began).max(0) as f64 / REPLAY_MS as f64;
        self.show_until(part);
        if part >= 1.0 {
            self.replay = None;
        }
        self.replay.is_some()
    }

    fn rebuild(&mut self) {
        let Some(known) = &self.known else {
            return;
        };
        let wanted = &mut self.wanted;
        // Something that a filter hides is not open any more.
        let is_shown = match wanted.chosen {
            Some(Item::File(at)) => wanted.shows_file(known, at),
            Some(Item::Memory(at)) => wanted.shows_memory(known, at),
            _ => true,
        };
        if !is_shown {
            wanted.chosen = None;
        }
        self.scene = Scene::new(known, wanted);
        self.version += 1;
        self.is_old = false;
        if self
            .pointed
            .is_some_and(|p| !self.scene.at.contains_key(&p))
        {
            self.pointed = None;
        }
    }
}

const LIST: f32 = 292.0;
const INSPECTOR: f32 = 340.0;
/// The least width of the picture next to the list or the inspector.
const ROOM: f32 = 420.0;

pub fn show(ctx: &mut Context, rect: Rect, shell: &mut Shell) {
    let mine = &mut shell.here.pages.map;
    renew(mine);
    if let Some(typed) = mine.typed {
        let left = typed + PAUSE_MS - crate::when::now_ms();
        if left <= 0 {
            search(shell);
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(left as u64));
        }
    }
    let mine = &mut shell.here.pages.map;
    if mine.known.is_none() || mine.is_empty() {
        crate::shell::scrolls(ctx, rect, Page::Map, |ui| nothing(ui, shell));
        return;
    }
    if mine.replays() {
        ctx.request_repaint_after(std::time::Duration::from_millis(REPLAY_MS as u64 / 100));
    }
    if mine.is_old {
        mine.rebuild();
    }

    let mut wishes = Vec::new();
    let mut inner = rect.shrink(12.0);
    inner.min.x = rect.min.x;
    let has_inspector = matches!(mine.wanted.chosen, Some(Item::File(_) | Item::Memory(_)));
    let mut free = inner.width();
    let inspector_beside = has_inspector && free - INSPECTOR >= ROOM;
    if inspector_beside {
        free -= INSPECTOR;
    }
    // Without room for both, what was chosen takes the place of the list.
    let list_beside = free - LIST >= ROOM && has_inspector == inspector_beside;
    let show_list = list_beside || (mine.list_open && !has_inspector);
    if !show_list {
        mine.pointed_row = None;
        mine.search_field = None;
    }
    let mut picture = inner;
    if list_beside {
        picture.min.x += LIST + 12.0;
    }
    if inspector_beside {
        picture.max.x -= INSPECTOR + 12.0;
    }

    if show_list {
        let mut side = inner;
        side.max.x = side.min.x + LIST;
        Panel::new("map list", side)
            .corner(20.0)
            .padding(14.0)
            .show(ctx, |ui| list::show(ui, mine, &mut wishes));
    }
    let is_covered = shell.is_covered();
    let state = &mut shell.here;
    canvas::show(
        ctx,
        picture,
        &mut state.pages.map,
        &mut state.picture,
        &mut wishes,
        !list_beside && !has_inspector,
    );
    if has_inspector {
        let mut side = inner;
        side.min.x = side.max.x - INSPECTOR.min(inner.width());
        inspector::show(ctx, side, shell, &mut wishes);
    }
    if !is_covered && ctx.ime_area.is_none() {
        keys(ctx, &mut shell.here.pages.map, &mut wishes);
    }
    for wish in wishes {
        fulfil(shell, wish);
        ctx.request_repaint();
    }
}

fn keys(ctx: &mut Context, mine: &mut State, wishes: &mut Vec<Wish>) {
    if ctx.input.modifiers.command {
        return;
    }
    if ctx.input.take_key(Key::Char('/')) && mine.search_field.is_some() {
        ctx.set_focus(mine.search_field);
    }
    for (key, by) in [('+', 1.0 / canvas::ZOOM), ('-', canvas::ZOOM)] {
        if ctx.input.take_key(Key::Char(key)) {
            mine.zoom(by);
        }
    }
    if ctx.input.key_once(Key::Escape) {
        if mine.wanted.chosen.is_some() {
            wishes.push(Wish::Choose(None));
        } else if mine.wanted.layer == Layer::Code && mine.wanted.folder.is_some() {
            wishes.push(Wish::Folder(None));
        }
    }
}

/// While it is read, when that failed, and when there is nothing yet.
fn nothing(ui: &mut Ui, shell: &mut Shell) {
    super::heading(ui, t("brain.title"), t("brain.subtitle"));
    let mine = &shell.here.pages.map;
    if mine.known.is_none() {
        let mut again = false;
        mine.read.draw(ui, &mut again);
        if again {
            load(shell);
        }
        return;
    }
    look::section(ui, t("brain.emptyTitle"), |ui| {
        look::note(ui, t("brain.emptyDesc"));
        ui.horizontal(|ui| {
            if look::main_button(ui, t("brain.addMemory")) {
                super::memory::add(shell);
            }
            if look::small_button(ui, t("brain.codeIndexAction")) {
                super::settings::go(shell, "code");
            }
            if look::small_button(ui, t("brain.emptyDemo")) {
                start::demo(shell);
            }
            if look::small_button(ui, t("nav.connect")) {
                shell.show(Page::Tools);
            }
        });
    });
}

/// "6 calls · 1 import"
fn link_counts(calls: u32, imports: u32) -> String {
    let part = |key, n: u32| (n > 0).then(|| super::counted(key, u64::from(n)));
    let parts = [
        part("code.callCount", calls),
        part("code.importCount", imports),
    ];
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    parts.join(" · ")
}

/// Which functions make a link; empty when it is only an import.
fn link_names(names: &[String], count: usize) -> String {
    let listed = names.join(", ");
    match count.saturating_sub(names.len()) {
        _ if names.is_empty() => String::new(),
        0 => tf("code.linkCalls", &[&listed]),
        more => tf("code.linkCallsMore", &[&listed, &number(more as i64)]),
    }
}

/// Where in the window a memory with this title is drawn.
#[cfg(test)]
pub fn place_of(shell: &Shell, title: &str) -> Option<Vec2> {
    let mine = &shell.here.pages.map;
    let node = mine.scene.nodes.iter().find(|n| n.name == title)?;
    let [x, y, _] = mine.view().place(node.spot)?;
    Some(mine.rect.min + vec2(x, y))
}
