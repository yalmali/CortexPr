//! What is known about the chosen memory or file, next to the picture.

use rust_glass::prelude::*;

use super::layout::Link;
use super::scene::{self, Item, Known, Layer};
use super::{State, Wish, link_counts, link_names, load_chosen, world};
use crate::here::{REGIONS, counted, memory, number};
use crate::look;
use crate::shell::Shell;
use crate::words::{self, t, tf};

/// Files that are linked, before one asks for more.
const FEW: usize = 12;

pub fn show(ctx: &mut Context, rect: Rect, shell: &mut Shell, wishes: &mut Vec<Wish>) {
    let mine = &shell.here.pages.map;
    let (Some(known), Some(item)) = (mine.known.clone(), mine.wanted.chosen) else {
        return;
    };
    let panel = Panel::new("map inspector", rect).corner(20.0).padding(16.0);
    panel.show(ctx, |ui| {
        ui.spacing = 10.0;
        look::line(
            ui,
            |ui| {
                let name = match item {
                    Item::File(_) => t("code.inspector"),
                    _ => t("detail.inspector"),
                };
                look::small(ui, name);
            },
            |ui| {
                let locate = ui.add(Button::icon_only(Icon::Location).small());
                ui.ctx.access_label(locate.id, t("brain.locate"));
                if locate.on_hover_text(ui, t("brain.locate")).clicked() {
                    wishes.push(Wish::Frame);
                }
                let close = ui.add(Button::icon_only(Icon::Close).small());
                ui.ctx.access_label(close.id, t("common.close"));
                if close.clicked() {
                    wishes.push(Wish::Choose(None));
                }
            },
        );
        let area = Id::new("map inspector").with(format!("{item:?}"));
        ui.scope_id(area, |ui| {
            ScrollArea::new().id("about").show(ui, |ui| {
                ui.spacing = 10.0;
                match item {
                    Item::File(at) => file(ui, shell, &known, at, wishes),
                    _ => one_memory(ui, shell),
                }
                ui.collapsing(t("brain.whyTitle"), |ui| {
                    why(ui, &shell.here.pages.map, &known, item, wishes);
                });
            });
        });
    });
}

fn one_memory(ui: &mut Ui, shell: &mut Shell) {
    let mut again = false;
    let found = shell.here.pages.map.detail.draw(ui, &mut again);
    if let Some(found) = found {
        memory::detail(ui, shell, &found);
    }
    if again {
        load_chosen(shell);
    }
}

fn file(ui: &mut Ui, shell: &mut Shell, known: &Known, at: usize, wishes: &mut Vec<Wish>) {
    let file = &known.graph.code.files[at];
    let amount = |key, n: i64| counted(key, n.max(0) as u64);
    ui.horizontal(|ui| {
        let [r, g, b] = scene::lang_color(&file.lang).map(|v| f32::from(v) / 255.0);
        look::dot(ui, Color::rgb(r, g, b));
        look::small(ui, &file.lang);
    });
    look::title_text(ui, &file.path);
    let parts = [
        amount("code.lineCount", file.lines),
        amount("code.symbolCount", file.symbols),
        amount("code.tokenCount", file.tokens),
    ];
    look::small(ui, &parts.join(" · "));
    if look::small_button(ui, t("code.openInCode")) {
        wishes.push(Wish::CodeSettings);
    }

    ui.separator();
    look::strong(ui, t("code.outline"));
    let mut again = false;
    let mine = &shell.here.pages.map;
    if let Some(text) = mine.outline.draw(ui, &mut again) {
        outline(ui, &text);
    }
    if again {
        load_chosen(shell);
    }

    let mine = &mut shell.here.pages.map;
    let links = &known.code.links;
    let uses: Vec<&Link> = links.iter().filter(|l| l.from == at).collect();
    let users: Vec<&Link> = links.iter().filter(|l| l.to == at).collect();
    if uses.is_empty() && users.is_empty() {
        look::note(ui, t("code.noDeps"));
    }
    let mut open = (mine.all_uses, mine.all_users);
    linked(ui, known, "code.outgoing", uses, true, &mut open.0, wishes);
    linked(
        ui,
        known,
        "code.incoming",
        users,
        false,
        &mut open.1,
        wishes,
    );
    (mine.all_uses, mine.all_users) = open;

    ui.separator();
    look::strong(ui, t("code.memories"));
    let about = &known.about_file[at];
    if about.is_empty() {
        look::note(ui, t("code.noMemories"));
    }
    for at in about {
        let node = &known.graph.nodes[*at];
        let kind = words::named("kind", &node.kind);
        let status = words::named("status", &node.status);
        let color = look::seen(REGIONS[known.region(*at)].1);
        if look::entry(ui, color, &node.title, &format!("{kind} · {status}"), "") {
            wishes.push(Wish::Choose(Some(Item::Memory(*at))));
        }
    }
}

/// The names in the file, as the core wrote them, and how many are left out.
fn outline(ui: &mut Ui, text: &str) {
    let mut lines: Vec<&str> = text.trim().lines().collect();
    if lines.is_empty() || lines[0].to_lowercase().starts_with("no indexed symbols") {
        look::note(ui, t("code.noSymbols"));
        return;
    }
    let more = |line: &str| -> Option<u64> {
        let count = line.trim().strip_prefix('…')?;
        count.split_whitespace().next()?.parse().ok()
    };
    let more = lines.last().and_then(|line| more(line));
    if more.is_some() {
        lines.pop();
    }
    look::pre(ui, "outline", &lines.join("\n"));
    if let Some(more) = more {
        look::small(ui, &counted("code.outlineNotShown", more));
    }
}

fn linked(
    ui: &mut Ui,
    known: &Known,
    name: &str,
    mut links: Vec<&Link>,
    is_out: bool,
    all: &mut bool,
    wishes: &mut Vec<Wish>,
) {
    if links.is_empty() {
        return;
    }
    links.sort_by_key(|l| std::cmp::Reverse(l.count()));
    ui.separator();
    look::strong(ui, &format!("{} ({})", t(name), number(links.len() as i64)));
    let most = if *all { links.len() } else { FEW };
    for link in links.iter().take(most) {
        let other = if is_out { link.to } else { link.from };
        let file = &known.graph.code.files[other];
        let [r, g, b] = scene::lang_color(&file.lang).map(|v| f32::from(v) / 255.0);
        let mut why = link_names(&link.names, link.name_count);
        if link.imports == 0 {
            let guess = t("code.linkByName");
            why = if why.is_empty() {
                guess.to_string()
            } else {
                format!("{why} · {guess}")
            };
        }
        let counts = link_counts(link.calls, link.imports);
        if look::entry(ui, Color::rgb(r, g, b), &file.path, &counts, &why) {
            wishes.push(Wish::Choose(Some(Item::File(other))));
        }
    }
    if links.len() > FEW {
        let text = if *all {
            t("code.showFewerNeighbors").to_string()
        } else {
            tf("code.more", &[&number((links.len() - FEW) as i64)])
        };
        if look::small_button(ui, &text) {
            *all = !*all;
        }
    }
}

/// Where it is drawn, and why there.
fn why(ui: &mut Ui, mine: &State, known: &Known, item: Item, wishes: &mut Vec<Wish>) {
    let drawn = mine
        .scene
        .at
        .get(&item)
        .map(|at| mine.scene.nodes[*at].spot);
    let (region, folder, spot, own) = match item {
        Item::Memory(at) => {
            let region = words::named("region", REGIONS[known.region(at)].0);
            let file = known.graph.nodes[at].file_path.clone();
            (Some(region), file, known.memory_spots[at], Layer::Memory)
        }
        Item::File(at) => {
            let folder = &known.code.folders[known.code.folder_of[at]];
            (None, Some(folder.key.clone()), folder.spot, Layer::Code)
        }
        Item::Folder(_) => return,
    };
    let spot = drawn.unwrap_or(spot);
    let mut lines = Vec::new();
    if let Some(region) = region {
        lines.push((t("brain.whyRegion"), region));
    }
    let folder = folder.unwrap_or_else(|| "–".into());
    lines.push((t("brain.whyFolder"), folder));
    let [x, y, z] = spot.map(|v| words::decimal(f64::from(v), 2));
    lines.push((t("brain.whyRendered"), format!("{x} / {y} / {z}")));
    let point = world::nearest_point(spot) + 1;
    lines.push((t("brain.whySlot"), format!("#{point}")));
    for (name, value) in lines {
        look::small(ui, &format!("{name}: {value}"));
    }
    look::small(ui, t("brain.whyLayers"));
    ui.horizontal(|ui| {
        let own_name = if own == Layer::Memory {
            "brain.layerMemory"
        } else {
            "brain.layerCode"
        };
        for (layer, name) in [(own, own_name), (Layer::Both, "brain.layerBoth")] {
            let is_open = mine.wanted.layer == layer;
            if ui
                .add(Button::new(t(name)).small().selected(is_open))
                .clicked()
            {
                wishes.push(Wish::ViewIn(layer));
            }
        }
    });
}
