//! The list next to the picture: layers, filters, folders with their files,
//! and the memories. It has everything that the picture has, for a keyboard
//! and a screen reader too.

use rust_glass::accessibility::Role;
use rust_glass::context::Cursor;
use rust_glass::input::Key;
use rust_glass::prelude::*;

use super::layout::{Link, folder_links};
use super::scene::{self, Item, Known, Layer};
use super::{LAYERS, LINKS, State, Wish, link_counts, position};
use crate::here::{REGIONS, counted, number};
use crate::look;
use crate::words::{self, t, tf};

/// Rows of one kind; a search finds the rest.
const MOST_ROWS: usize = 200;

fn color(bytes: [u8; 3]) -> Color {
    let [r, g, b] = bytes.map(|v| f32::from(v) / 255.0);
    Color::rgb(r, g, b)
}

/// One line: a colored sign, a name, and something short at its end.
struct Row<'a> {
    item: Item,
    color: Color,
    name: &'a str,
    end: &'a str,
    /// Everything that is known about it, for a tooltip and a screen reader.
    about: &'a str,
    inset: f32,
    selected: bool,
    icon: Option<Icon>,
}

/// Rows in the order in which they are drawn, for the arrow keys.
#[derive(Default)]
struct Rows {
    ids: Vec<(Id, Item)>,
    focused: Option<usize>,
    pointed: Option<Item>,
}

impl Row<'_> {
    fn show(self, ui: &mut Ui, rows: &mut Rows) -> bool {
        const HEIGHT: f32 = 26.0;
        let id = Id::new("map row").with(format!("{:?}", self.item));
        let rect = ui.allocate(vec2(ui.available_width(), HEIGHT));
        let answer = ui.interact(id, rect, Sense::Click);
        ui.focusable(id);
        if let Some(node) = ui.access(id, Role::Button, rect) {
            node.label(self.name).selected(self.selected);
        }
        if answer.focused {
            rows.focused = Some(rows.ids.len());
        }
        rows.ids.push((id, self.item));
        if answer.hovered || ui.ctx.shows_focus(id) {
            rows.pointed = Some(self.item);
        }
        if answer.hovered {
            ui.ctx.cursor = Cursor::Pointer;
        }
        let shade = match (self.selected, answer.hovered) {
            (true, _) => 0.14,
            (_, true) => 0.07,
            _ => 0.0,
        };
        let plain = ui.surface.text_color();
        let small = TextStyle::new(11.5);
        let end = ui.layout_text(self.end, &small);
        let left = rect.min.x + 8.0 + self.inset;
        let room = rect.max.x - 10.0 - end.size.x - left - 16.0;
        let name = TextStyle::new(12.5).truncate(room.max(20.0));
        let name = ui.layout_text(self.name, &name);
        let middle = rect.center().y;
        let mut p = ui.painter();
        p.fill(rect, 8.0, Color::white(shade));
        match self.icon {
            Some(icon) => p.icon(vec2(left + 4.0, middle), 12.0, icon, plain.fade(0.7)),
            None => {
                let sign = Rect::from_center_size(vec2(left + 4.0, middle), Vec2::splat(8.0));
                p.fill(sign, 4.0, self.color);
            }
        }
        p.text(
            vec2(left + 14.0, middle - name.size.y * 0.5),
            &name,
            plain.fade(0.95),
        );
        let at = vec2(rect.max.x - 8.0 - end.size.x, middle - end.size.y * 0.5);
        p.text(at, &end, plain.fade(0.6));
        ui.focus_ring(id, rect, 8.0);
        let clicked = answer.clicked();
        if !self.about.is_empty() {
            answer.on_hover_text(ui, self.about);
        }
        clicked
    }
}

pub fn show(ui: &mut Ui, mine: &mut State, wishes: &mut Vec<Wish>) {
    let Some(known) = mine.known.clone() else {
        return;
    };
    ui.spacing = 8.0;
    look::title_text(ui, t("brain.title"));
    let mut layer = position(&LAYERS, &mine.wanted.layer);
    let names = [
        t("brain.layerMemory"),
        t("brain.layerCode"),
        t("brain.layerBoth"),
    ];
    let width = ui.available_width();
    if ui
        .add(Segmented::new(&mut layer, &names).width(width))
        .changed()
    {
        mine.wanted.layer = LAYERS[layer];
        wishes.push(Wish::Changed);
        // A folder that was open stays open, the whole brain needs its room.
        wishes.push(Wish::Frame);
    }
    let mut rows = Rows::default();
    ScrollArea::new().id("map list").show(ui, |ui| {
        ui.spacing = 8.0;
        figures(ui, &known);
        if look::small_button(ui, t("brain.addMemory")) {
            wishes.push(Wish::Add);
        }
        mine.search_field = None;
        if mine.wanted.layer != Layer::Memory {
            code(ui, mine, &known, &mut rows, wishes);
        }
        if mine.wanted.layer != Layer::Code {
            memory(ui, mine, &known, &mut rows, wishes);
        }
        look::small(ui, t("brain.navigatorNote"));
        look::small(ui, t("brain.navigatorAnatomy"));
    });
    arrows(ui, mine, &rows);
    if mine.pointed_row != rows.pointed {
        mine.pointed_row = rows.pointed;
        ui.ctx.request_repaint();
    }
}

/// Up and down go from row to row, right and left open and close a folder.
fn arrows(ui: &mut Ui, mine: &mut State, rows: &Rows) {
    let Some(at) = rows.focused else {
        return;
    };
    let last = rows.ids.len() - 1;
    let input = &mut ui.ctx.input;
    let ways = [
        (Key::Up, at.saturating_sub(1)),
        (Key::Down, (at + 1).min(last)),
        (Key::Home, 0),
        (Key::End, last),
    ];
    let next = ways.into_iter().find(|(key, _)| input.take_key(*key));
    let opens = input.take_key(Key::Right);
    let closes = input.take_key(Key::Left);
    if let Some((_, next)) = next {
        ui.ctx.set_focus(Some(rows.ids[next].0));
        ui.ctx.request_repaint();
    }
    if let (Item::Folder(folder), true) = (rows.ids[at].1, opens || closes) {
        if opens {
            mine.open_folders.insert(folder);
        } else {
            mine.open_folders.remove(&folder);
        }
        ui.ctx.request_repaint();
    }
}

fn figures(ui: &mut Ui, known: &Known) {
    let graph = &known.graph;
    let is_verified = |s: &str| s == "verified";
    let verified = graph.nodes.iter().filter(|n| is_verified(&n.status));
    let share = verified.count() as f64 / graph.nodes.len().max(1) as f64;
    let nodes = graph.total + graph.code.total_files;
    let edges = graph.edges.len() + graph.code.shown_edges;
    let text = format!(
        "{} {} · {} {} · {} {}",
        number(nodes as i64),
        t("brain.chip.nodes"),
        number(edges as i64),
        t("brain.chip.edges"),
        words::percent(share),
        t("brain.chip.verified"),
    );
    look::small(ui, &text);
}

/// A small sign that a press shows or hides something with.
fn switch(ui: &mut Ui, color: Color, name: &str, count: usize, is_on: bool) -> bool {
    const HEIGHT: f32 = 24.0;
    let text = format!("{name}  {}", number(count as i64));
    let laid = ui.layout_text(&text, &TextStyle::new(12.0));
    let answer = ui.allocate_response(vec2(laid.size.x + 28.0, HEIGHT), Sense::Click);
    ui.focusable(answer.id);
    if let Some(node) = ui.access(answer.id, Role::CheckBox, answer.rect) {
        node.label(name).toggled(is_on);
    }
    if answer.hovered {
        ui.ctx.cursor = Cursor::Pointer;
    }
    let plain = ui.surface.text_color();
    let rect = answer.rect;
    let sign = vec2(rect.min.x + 12.0, rect.center().y);
    let sign = Rect::from_center_size(sign, Vec2::splat(8.0));
    let mut p = ui.painter();
    let shade = if answer.hovered { 0.12 } else { 0.06 };
    p.fill(rect, HEIGHT / 2.0, Color::white(shade));
    if is_on {
        p.fill(sign, 4.0, color);
    } else {
        p.stroke(sign, 4.0, 1.2, color.fade(0.8));
    }
    let at = vec2(rect.min.x + 20.0, rect.center().y - laid.size.y * 0.5);
    p.text(at, &laid, plain.fade(if is_on { 0.95 } else { 0.5 }));
    ui.focus_ring(answer.id, rect, HEIGHT / 2.0);
    answer.clicked()
}

/// Lays small things next to each other, in as many lines as they need.
fn flowing(ui: &mut Ui, names: &[(Color, String, usize, bool)]) -> Option<usize> {
    const LETTER: f32 = 7.0;
    const AROUND: f32 = 48.0;
    let width = ui.available_width();
    let mut lines: Vec<Vec<usize>> = vec![Vec::new()];
    let mut used = 0.0;
    for (at, (_, name, ..)) in names.iter().enumerate() {
        let needed = name.chars().count() as f32 * LETTER + AROUND;
        if used + needed > width && used > 0.0 {
            lines.push(Vec::new());
            used = 0.0;
        }
        used += needed;
        if let Some(line) = lines.last_mut() {
            line.push(at);
        }
    }
    let mut pressed = None;
    for line in lines {
        ui.horizontal(|ui| {
            ui.spacing = 6.0;
            for at in line {
                let (color, name, count, is_on) = &names[at];
                if switch(ui, *color, name, *count, *is_on) {
                    pressed = Some(at);
                }
            }
        });
    }
    pressed
}

/// The memory as it was earlier: moved by hand, or played from its beginning.
fn time(ui: &mut Ui, mine: &mut State) {
    let Some((first, last)) = mine.times().filter(|(first, last)| last > first) else {
        return;
    };
    let until = mine.wanted.until;
    title(ui, t("brain.time"));
    look::small(
        ui,
        &until.map_or_else(|| t("brain.timeAll").to_string(), crate::when::when),
    );
    let mut part = until.map_or(1.0, |at| (at - first) as f32 / (last - first) as f32);
    let width = ui.available_width();
    let slider = ui.add(Slider::new(&mut part, 0.0..=1.0).width(width));
    ui.ctx.access_label(slider.id, t("brain.time"));
    if slider.changed() {
        mine.replay = None;
        mine.show_until(f64::from(part));
        ui.ctx.request_repaint();
    }
    let key = if mine.replay.is_some() {
        "brain.timeStop"
    } else {
        "brain.timePlay"
    };
    if look::small_button(ui, t(key)) {
        mine.replay = match mine.replay {
            Some(_) => None,
            None => Some(crate::when::now_ms()),
        };
        ui.ctx.request_repaint();
    }
}

fn title(ui: &mut Ui, text: &str) {
    let color = ui.surface.text_color().fade(0.9);
    let style = TextStyle::new(12.5).weight(Weight::Semibold);
    ui.styled_text(text, style, color);
}

fn memory(ui: &mut Ui, mine: &mut State, known: &Known, rows: &mut Rows, wishes: &mut Vec<Wish>) {
    let nodes = &known.graph.nodes;
    ui.separator();
    if nodes.is_empty() {
        look::note(ui, t("brain.memoryEmpty"));
        return;
    }
    title(ui, t("brain.legendTitle"));
    let mut counts = [0; 7];
    for memory in 0..nodes.len() {
        counts[known.region(memory)] += 1;
    }
    let hidden = &mut mine.wanted.hidden_regions;
    let regions: Vec<_> = REGIONS
        .iter()
        .enumerate()
        .map(|(at, (name, color))| {
            let name = words::named("region", name);
            (*color, name, counts[at], !hidden[at])
        })
        .collect();
    if let Some(at) = flowing(ui, &regions) {
        hidden[at] = !hidden[at];
        wishes.push(Wish::Changed);
    }
    if hidden.contains(&true) && look::small_button(ui, t("brain.legendShowAll")) {
        *hidden = [false; 7];
        wishes.push(Wish::Changed);
    }
    let width = ui.available_width();
    let hint = t("brain.searchPlaceholder");
    let field = TextEdit::new(&mut mine.query).search().hint(hint);
    let answer = ui.add(field.width(width));
    ui.ctx.access_label(answer.id, t("brain.searchAria"));
    mine.search_field.get_or_insert(answer.id);
    if answer.changed() {
        mine.typed = Some(crate::when::now_ms());
        ui.ctx.request_repaint();
    }

    time(ui, mine);

    let mut list: Vec<usize> = (0..nodes.len())
        .filter(|m| mine.wanted.shows_memory(known, *m))
        .filter(|m| mine.wanted.found.as_ref().is_none_or(|f| f.contains(m)))
        .collect();
    list.sort_by(|a, b| {
        let by_weight = nodes[*b].importance.total_cmp(&nodes[*a].importance);
        by_weight.then_with(|| nodes[*a].title.cmp(&nodes[*b].title))
    });
    let is_searched = mine.wanted.found.is_some();
    if is_searched && list.is_empty() {
        look::note(ui, &tf("brain.searchEmpty", &[&mine.query.trim()]));
        return;
    }
    title(ui, t("brain.memoryList"));
    ui.scope(|ui| {
        ui.spacing = 1.0;
        for memory in list.iter().take(MOST_ROWS) {
            let node = &nodes[*memory];
            let kind = words::named("kind", &node.kind);
            let status = words::named("status", &node.status);
            let item = Item::Memory(*memory);
            let row = Row {
                item,
                color: look::seen(REGIONS[known.region(*memory)].1),
                name: &node.title,
                end: &kind,
                about: &format!("{} · {kind} · {status}", node.title),
                inset: 0.0,
                selected: mine.wanted.chosen == Some(item),
                icon: None,
            };
            if row.show(ui, rows) {
                wishes.push(Wish::Choose(Some(item)));
            }
        }
    });
    if list.len() > MOST_ROWS || known.graph.shown < known.graph.total {
        let shown = list.len().min(MOST_ROWS) as i64;
        let total = known.graph.total as i64;
        let text = tf("brain.memoriesCapped", &[&number(shown), &number(total)]);
        look::small(ui, &text);
    }
}

fn code(ui: &mut Ui, mine: &mut State, known: &Known, rows: &mut Rows, wishes: &mut Vec<Wish>) {
    let data = &known.graph.code;
    ui.separator();
    if data.files.is_empty() {
        look::note(ui, t("brain.codeEmpty"));
        if look::small_button(ui, t("brain.codeIndexAction")) {
            wishes.push(Wish::CodeSettings);
        }
        return;
    }
    title(ui, t("brain.codeTitle"));
    let width = ui.available_width();
    let hint = t("brain.codeFilterPlaceholder");
    let field = TextEdit::new(&mut mine.wanted.path).search().hint(hint);
    let answer = ui.add(field.width(width));
    ui.ctx.access_label(answer.id, t("brain.codeFilterAria"));
    mine.search_field.get_or_insert(answer.id);
    if answer.changed() {
        wishes.push(Wish::Changed);
    }
    let langs: Vec<_> = known
        .langs
        .iter()
        .map(|(lang, count)| {
            let is_on = !mine.wanted.hidden_langs.contains(lang);
            (color(scene::lang_color(lang)), lang.clone(), *count, is_on)
        })
        .collect();
    if let Some(at) = flowing(ui, &langs) {
        let lang = &langs[at].1;
        if !mine.wanted.hidden_langs.remove(lang) {
            mine.wanted.hidden_langs.insert(lang.clone());
        }
        wishes.push(Wish::Changed);
    }
    if mine.wanted.layer == Layer::Code && mine.wanted.folder.is_some() {
        let answer = Button::new(t("brain.allModules")).small();
        if ui.add(answer.icon(Icon::ChevronLeft)).clicked() {
            wishes.push(Wish::Folder(None));
        }
    }
    let shown: Vec<bool> = (0..data.files.len())
        .map(|f| mine.wanted.shows_file(known, f))
        .collect();
    folders(ui, mine, known, &shown, rows, wishes);
    links(ui, mine, known, &shown, wishes);
}

fn folders(
    ui: &mut Ui,
    mine: &State,
    known: &Known,
    shown: &[bool],
    rows: &mut Rows,
    wishes: &mut Vec<Wish>,
) {
    let is_searched = !mine.wanted.path.trim().is_empty();
    let mut left = MOST_ROWS;
    let mut is_empty = true;
    ui.scope(|ui| {
        ui.spacing = 1.0;
        for (at, folder) in known.code.folders.iter().enumerate() {
            let files: Vec<usize> = folder.files.iter().copied().filter(|f| shown[*f]).collect();
            if files.is_empty() {
                continue;
            }
            is_empty = false;
            // With a search every folder with a hit is open; a press folds it.
            let is_open = mine.open_folders.contains(&at) != is_searched;
            let item = Item::Folder(at);
            let about = known.about_folder[at];
            let mut text = counted("brain.moduleFiles", files.len() as u64);
            if about > 0 {
                let memories = counted("brain.linkedMemories", about as u64);
                text = format!("{text} · {memories}");
            }
            let icon = if is_open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            };
            let row = Row {
                item,
                color: Color::WHITE,
                name: &folder.key,
                end: &number(files.len() as i64),
                about: &format!("{} · {text}", folder.key),
                inset: 0.0,
                selected: mine.wanted.layer == Layer::Code && mine.wanted.folder == Some(at),
                icon: Some(icon),
            };
            if row.show(ui, rows) {
                wishes.push(Wish::Unfold(at));
            }
            if !is_open {
                continue;
            }
            for file in files.iter().take(left) {
                file_row(ui, mine, known, *file, &folder.key, rows, wishes);
            }
            if files.len() > left {
                let texts = [number(left as i64), number(files.len() as i64)];
                look::small(ui, &tf("brain.listCapped", &[&texts[0], &texts[1]]));
            }
            left = left.saturating_sub(files.len());
        }
    });
    if is_empty {
        look::note(ui, t("brain.filteredEmptyTitle"));
        if look::small_button(ui, t("brain.clearFilters")) {
            wishes.push(Wish::ClearFilters);
        }
    }
}

fn file_row(
    ui: &mut Ui,
    mine: &State,
    known: &Known,
    file: usize,
    folder: &str,
    rows: &mut Rows,
    wishes: &mut Vec<Wish>,
) {
    let data = &known.graph.code.files[file];
    let in_folder = data.path.strip_prefix(folder);
    let in_folder = in_folder.map_or(data.path.as_str(), |p| p.trim_start_matches('/'));
    let item = Item::File(file);
    let mut about = format!(
        "{} · {} · {} · {}",
        data.path,
        data.lang,
        counted("code.lineCount", data.lines.max(0) as u64),
        counted("code.symbolCount", data.symbols.max(0) as u64),
    );
    let memories = known.about_file[file].len();
    if memories > 0 {
        about = format!(
            "{about} · {}",
            counted("brain.linkedMemories", memories as u64)
        );
    }
    let row = Row {
        item,
        color: color(scene::lang_color(&data.lang)),
        name: in_folder,
        end: &if data.degree > 0 {
            number(i64::from(data.degree))
        } else {
            String::new()
        },
        about: &about,
        inset: 14.0,
        selected: mine.wanted.chosen == Some(item),
        icon: None,
    };
    if row.show(ui, rows) {
        wishes.push(Wish::Choose(Some(item)));
    }
}

fn links(ui: &mut Ui, mine: &mut State, known: &Known, shown: &[bool], wishes: &mut Vec<Wish>) {
    let data = &known.graph.code;
    title(ui, t("brain.linksLabel"));
    let mut at = position(&LINKS, &mine.wanted.links);
    let names = [
        t("brain.linkModeHidden"),
        t("brain.linkModeSelected"),
        t("brain.linkModeAll"),
    ];
    let width = ui.available_width();
    let control = ui.add(Segmented::new(&mut at, &names).width(width));
    if control.changed() {
        mine.wanted.links = LINKS[at];
        wishes.push(Wish::Changed);
    }
    let is_shown = |l: &&Link| shown[l.from] && shown[l.to];
    let all = known.code.links.iter().filter(is_shown).count();
    let drawn = mine.scene.drawn_code_links();
    let texts = [number(drawn as i64), number(all as i64)];
    look::small(ui, &tf("brain.codeLinksShown", &[&texts[0], &texts[1]]));
    let (some, neighbors) = mine.scene.neighbors;
    if some < neighbors {
        let texts = [number(some as i64), number(neighbors as i64)];
        look::small(ui, &tf("brain.neighborsCapped", &[&texts[0], &texts[1]]));
    } else if at == 1 && mine.wanted.chosen.is_none() {
        look::small(ui, t("brain.linkHoverHint"));
    }
    if matches!(mine.wanted.chosen, Some(Item::File(_))) && at != 0 {
        ui.horizontal(|ui| {
            look::dot(ui, color(scene::USED_BY));
            look::small(ui, t("code.incoming"));
            look::dot(ui, color(scene::USES));
            look::small(ui, t("code.outgoing"));
        });
    }
    if let (Layer::Code, Some(folder), None) =
        (mine.wanted.layer, mine.wanted.folder, mine.wanted.chosen)
    {
        folder_uses(ui, known, folder, shown, wishes);
    }
    let texts = [
        number(data.total_symbols as i64),
        number(data.raw_edges as i64),
    ];
    look::small(ui, &tf("brain.codeRaw", &[&texts[0], &texts[1]]));
    if data.shown_files < data.total_files {
        let texts = [
            number(data.shown_files as i64),
            number(data.total_files as i64),
        ];
        look::small(ui, &tf("brain.codeCapped", &[&texts[0], &texts[1]]));
    }
    if data.shown_edges < data.total_edges {
        let texts = [
            number(data.shown_edges as i64),
            number(data.total_edges as i64),
        ];
        look::small(ui, &tf("brain.codeEdgesCapped", &[&texts[0], &texts[1]]));
    }
}

/// Which other folders the open one uses, and which use it.
fn folder_uses(ui: &mut Ui, known: &Known, folder: usize, shown: &[bool], wishes: &mut Vec<Wish>) {
    const MOST: usize = 8;
    let key = |at: usize| known.code.folders[at].key.as_str();
    look::strong(ui, &tf("brain.folderLinks", &[&key(folder)]));
    let all = folder_links(&known.code.links, &known.code.folder_of, |f| shown[f]);
    let mut is_empty = true;
    for (name, is_out) in [("brain.folderUses", true), ("brain.folderUsedBy", false)] {
        let own = |l: &&Link| folder == if is_out { l.from } else { l.to };
        let mut own: Vec<&Link> = all.iter().filter(own).collect();
        own.sort_by_key(|l| std::cmp::Reverse(l.count()));
        if own.is_empty() {
            continue;
        }
        is_empty = false;
        look::small(ui, t(name));
        for link in own.into_iter().take(MOST) {
            let other = if is_out { link.to } else { link.from };
            let why = match link.names.as_slice() {
                [] => String::new(),
                names => tf("code.linkMostly", &[&names.join(", ")]),
            };
            let sign = color(scene::relation_color(link.relation()));
            let counts = link_counts(link.calls, link.imports);
            if look::entry(ui, sign, key(other), &counts, &why) {
                wishes.push(Wish::Folder(Some(other)));
            }
        }
    }
    if is_empty {
        look::note(ui, t("brain.folderNoLinks"));
    }
}
