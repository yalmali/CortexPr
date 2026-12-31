//! Search and jump from every page, and the list of keys.

use cortex_core::api::{SearchLite, search_lite};
use cortex_core::documents::DocumentHit;
use rust_glass::input::Key;
use rust_glass::prelude::*;

use super::{memory, settings};
use crate::look;
use crate::shell::{HERE, Page, Shell};
use crate::words::{self, t};

const FOUND: usize = 6;
const DOCUMENTS: usize = 4;
/// Wait for the end of a word before searching.
const PAUSE_MS: i64 = 160;

#[derive(Default)]
pub struct State {
    pub open: bool,
    /// The list of keys.
    pub keys: bool,
    /// A part of a file: its place and its text.
    section: (String, String),
    section_open: bool,
    text: String,
    at: usize,
    /// When something was typed that was not searched for yet.
    typed: Option<i64>,
    /// Raised with each search, so that a late answer is dropped.
    asked: u64,
    memories: Vec<SearchLite>,
    documents: Vec<DocumentHit>,
    wrong: String,
}

#[derive(Clone)]
enum Goal {
    Page(Page),
    Tab(&'static str),
    Memory(String),
    Document(DocumentHit),
}

const TABS: [&str; 6] = [
    "palette.settingsGeneral",
    "palette.settingsFeatures",
    "palette.settingsSkills",
    "palette.settingsCode",
    "palette.settingsExtensions",
    "palette.settingsRolling",
];

/// Keys that work on every page. Called after the page is drawn, as only then
/// it is known whether somebody types.
pub fn shortcuts(ctx: &mut Context, shell: &mut Shell) {
    if ctx.input.modifiers.command && ctx.input.key_once(Key::Char('k')) {
        let is_open = shell.here.palette.open;
        if is_open || !shell.is_covered() {
            open(shell, !is_open);
        }
    } else if ctx.ime_area.is_none() && !shell.is_covered() && ctx.input.key_once(Key::Char('?')) {
        shell.here.palette.keys = true;
    }
}

fn open(shell: &mut Shell, open: bool) {
    let mine = &mut shell.here.palette;
    mine.asked += 1;
    let asked = mine.asked;
    *mine = State {
        open,
        asked,
        ..Default::default()
    };
}

fn search(shell: &mut Shell) {
    let mine = &mut shell.here.palette;
    mine.typed = None;
    mine.asked += 1;
    let (asked, text) = (mine.asked, mine.text.trim().to_string());
    if text.is_empty() {
        mine.memories.clear();
        mine.documents.clear();
        return;
    }
    shell.with_project_or(
        "search_memories",
        move |store, project| {
            let memories = search_lite(store, project, &text, None, FOUND)?;
            Ok((memories, store.search_documents(project, &text, DOCUMENTS)?))
        },
        move |shell, result| {
            let mine = &mut shell.here.palette;
            if mine.asked != asked {
                return;
            }
            mine.wrong.clear();
            match result {
                Ok(found) => (mine.memories, mine.documents) = found,
                Err(why) => {
                    mine.wrong = format!("{} {}", t("palette.searchFailed"), super::problem(&why))
                }
            }
        },
    );
}

fn go(shell: &mut Shell, goal: &Goal) {
    open(shell, false);
    match goal {
        Goal::Page(page) => shell.show(*page),
        Goal::Tab(name) => settings::go(shell, name),
        Goal::Memory(id) => memory::open(shell, id),
        Goal::Document(hit) => read(shell, hit.clone()),
    }
}

fn read(shell: &mut Shell, hit: DocumentHit) {
    let place = format!("{}:{}-{}", hit.file_path, hit.start_line, hit.end_line);
    shell.with_project_or(
        "code_read",
        move |store, project| {
            let (from, to) = (Some(hit.start_line), Some(hit.end_line));
            store.read_code_lines(project, &hit.file_path, from, to)
        },
        |shell, result| match result {
            Ok(block) => {
                shell.here.palette.section = (place, block.body);
                shell.here.palette.section_open = true;
            }
            Err(why) => shell.say(super::problem(&why)),
        },
    );
}

/// Every way that fits what was typed.
fn goals(shell: &Shell) -> Vec<(Goal, Icon, String)> {
    let mine = &shell.here.palette;
    let wanted = mine.text.trim().to_lowercase();
    let pages = HERE
        .iter()
        .map(|(page, icon, key)| (Goal::Page(*page), *icon, t(key)));
    let tabs = settings::TABS.iter().zip(TABS);
    let tabs = tabs.map(|(name, key)| (Goal::Tab(name), Icon::Sliders, t(key)));
    let ways = pages
        .chain(tabs)
        .map(|(goal, icon, text)| (goal, icon, text.to_string()));
    let ways = ways.filter(|(.., text)| text.to_lowercase().contains(&wanted));
    let memories = mine.memories.iter().map(|hit| {
        let kind = words::named("kind", hit.node.kind.as_str());
        let text = format!("{} · {kind}", hit.node.title);
        (Goal::Memory(hit.node.id.clone()), Icon::Search, text)
    });
    let documents = mine.documents.iter().map(|hit| {
        let title = if hit.title.is_empty() {
            &hit.excerpt
        } else {
            &hit.title
        };
        let text = format!("{title} · {}", hit.file_path);
        (Goal::Document(hit.clone()), Icon::Copy, text)
    });
    // Memories are what one searches for; the pages stand in the menu anyway.
    if wanted.is_empty() {
        ways.collect()
    } else {
        memories.chain(documents).chain(ways).collect()
    }
}

pub fn show(ctx: &mut Context, shell: &mut Shell) {
    keys(ctx, shell);
    let now = crate::when::now_ms();
    if let Some(typed) = shell.here.palette.typed {
        let left = typed + PAUSE_MS - now;
        if left <= 0 {
            search(shell);
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(left as u64));
        }
    }
    let goals = goals(shell);
    let height = (ctx.screen.height() - 260.0).clamp(120.0, 460.0);
    let mut chosen = None;
    let mine = &mut shell.here.palette;
    modal(ctx, Id::new("palette"), &mut mine.open, 560.0, |ui| {
        let width = ui.available_width();
        let hint = t("palette.placeholder");
        let edit = TextEdit::new(&mut mine.text)
            .search()
            .hint(hint)
            .width(width);
        let field = ui.add(edit);
        ui.ctx.access_label(field.id, t("palette.title"));
        ui.ctx.set_focus(Some(field.id));
        if field.changed() {
            mine.at = 0;
            mine.typed = Some(now);
        }
        let last = goals.len().saturating_sub(1);
        if ui.ctx.input.key_once(Key::Down) {
            mine.at += 1;
        }
        if ui.ctx.input.key_once(Key::Up) {
            mine.at = mine.at.saturating_sub(1);
        }
        mine.at = mine.at.min(last);
        if ui.ctx.input.key_once(Key::Enter) {
            chosen = goals.get(mine.at).map(|(goal, ..)| goal.clone());
        }
        if !mine.wrong.is_empty() {
            look::wrong(ui, &mine.wrong);
        }
        if goals.is_empty() {
            look::note(ui, t("palette.noResults"));
        }
        ScrollArea::new().id("goals").height(height).show(ui, |ui| {
            ui.spacing = 2.0;
            for (at, (goal, icon, text)) in goals.iter().enumerate() {
                if look::row(ui, *icon, text, at == mine.at) {
                    chosen = Some(goal.clone());
                }
            }
        });
        look::small(ui, t("palette.hint"));
    });
    if let Some(goal) = chosen {
        go(shell, &goal);
    }
    let mine = &mut shell.here.palette;
    let (place, text) = &mine.section;
    modal(
        ctx,
        Id::new("section"),
        &mut mine.section_open,
        720.0,
        |ui| {
            look::title_text(ui, place);
            look::pre(ui, "section", text);
        },
    );
}

fn keys(ctx: &mut Context, shell: &mut Shell) {
    let groups: [(&str, &[(&str, &str)]); 3] = [
        (
            "shortcuts.everywhere",
            &[
                ("Ctrl K", "shortcuts.palette"),
                ("?", "shortcuts.help"),
                ("Esc", "shortcuts.close"),
            ],
        ),
        (
            "nav.brain",
            &[("/", "shortcuts.mapSearch"), ("+  -", "shortcuts.mapZoom")],
        ),
        (
            "truth.review.title",
            &[
                ("J  K", "shortcuts.reviewMove"),
                ("A", "truth.review.approve"),
                ("R", "truth.review.reject"),
                ("L", "truth.review.later"),
            ],
        ),
    ];
    modal(
        ctx,
        Id::new("keys"),
        &mut shell.here.palette.keys,
        420.0,
        |ui| {
            look::title_text(ui, t("shortcuts.title"));
            for (title, keys) in groups {
                look::strong(ui, t(title));
                for (key, text) in keys {
                    look::line(
                        ui,
                        |ui| {
                            look::note(ui, t(text));
                        },
                        |ui| look::strong(ui, key),
                    );
                }
            }
        },
    );
}
