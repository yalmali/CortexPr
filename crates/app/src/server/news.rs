//! Feeds and other calendars, whether they work, and what the model thought
//! of what it read there.

use std::path::Path;
use std::sync::Arc;

use rust_glass::input::Key;
use rust_glass::prelude::*;
use serde_json::{Value, json};

use crate::look;
use crate::pick;
use crate::shell::{Shell, ask_server};
use crate::value::{Read, exact};
use crate::when::when;
use crate::words::{self, duration, t, tf};

/// So many entries come at once.
const PAGE: usize = 100;

#[derive(Default)]
pub struct State {
    sources: Option<Arc<Value>>,
    items: Vec<Arc<Value>>,
    whole: bool,
    /// Which entries are listed.
    source: Option<i64>,
    search: String,
    typed: String,
    item: Option<Arc<Value>>,
    pub open_source: Option<i64>,
    address: String,
    interests: String,
    most: String,
}

pub fn load(shell: &mut Shell, more: bool) {
    let mine = &shell.there.news;
    let last = mine.items.last().filter(|_| more).map(|i| i.whole("id"));
    let mut wanted = json!({ "source": mine.source, "search": mine.search });
    if let Some(last) = last {
        wanted["before"] = last.into();
    }
    shell.with_server(
        move |client| {
            let sources = ask_server(client, "GET", "/api/sources", &Value::Null)?;
            Ok((sources, ask_server(client, "POST", "/api/items", &wanted)?))
        },
        move |shell, found| match found {
            Ok((sources, items)) => {
                let mine = &mut shell.there.news;
                if mine.sources.is_none() {
                    mine.interests = sources.text("interests").to_string();
                    mine.most = sources.whole("most").to_string();
                }
                mine.sources = Some(Arc::new(sources));
                if !more {
                    mine.items.clear();
                }
                let items = items.list("items");
                mine.whole = items.len() < PAGE;
                mine.items.extend(items.iter().cloned().map(Arc::new));
            }
            Err(why) => shell.say(why.words()),
        },
    );
}

fn list(shell: &mut Shell, source: Option<i64>, search: String) {
    let mine = &mut shell.there.news;
    mine.source = source;
    mine.typed.clone_from(&search);
    mine.search = search;
    mine.item = None;
    load(shell, false);
}

pub fn open_item(shell: &mut Shell, id: i64) {
    let path = format!("/api/items/{id}");
    shell.call("GET", path, Value::Null, |shell, item| {
        let mine = &mut shell.there.news;
        let id = item.whole("id");
        if let Some(listed) = mine.items.iter_mut().find(|i| i.whole("id") == id) {
            Arc::make_mut(listed)["seen"] = true.into();
        }
        mine.item = Some(Arc::new(item));
    });
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    let Some(sources) = shell.there.news.sources.clone() else {
        look::waits(ui);
        return;
    };
    let sources = sources.list("sources");
    if sources.iter().any(|s| s.text("kind") == "feed") {
        items(ui, shell, sources);
    }
    connections(ui, shell, sources);
    reading(ui, shell);
}

fn items(ui: &mut Ui, shell: &mut Shell, sources: &[Value]) {
    let source = shell.there.news.source;
    let from = sources.iter().find(|s| Some(s.whole("id")) == source);
    look::section(ui, from.map_or(t("news"), |s| s.text("title")), |ui| {
        ui.horizontal(|ui| {
            if from.is_some() && look::small_button(ui, t("allNews")) {
                list(shell, None, String::new());
            }
            if look::small_button(ui, t("markSeen")) {
                let input = json!({ "source": source });
                shell.call("POST", "/api/items/seen", input, |shell, _| {
                    load(shell, false)
                });
            }
            let field = Fill::new().min(160.0).show(ui, |ui| {
                let typed = &mut shell.there.news.typed;
                let width = ui.available_width();
                ui.add(
                    TextEdit::new(typed)
                        .width(width)
                        .search()
                        .hint(t("searchNews")),
                )
            });
            ui.ctx.access_label(field.id, t("searchNews"));
            if field.focused && ui.ctx.input.key(Key::Enter) {
                let words = shell.there.news.typed.trim().to_string();
                list(shell, source, words);
            }
        });
        // An entry that a notice led to may not be in the list.
        let open = shell.there.news.item.clone();
        let mut shown = shell.there.news.items.clone();
        if let Some(open) = &open
            && !shown.iter().any(|i| i.whole("id") == open.whole("id"))
        {
            shown.insert(0, open.clone());
        }
        if shown.is_empty() {
            look::note(ui, t("noNews"));
        }
        for item in &shown {
            ui.separator();
            let id = Id::new("item").with(item.whole("id"));
            let open = open
                .as_deref()
                .filter(|o| o.whole("id") == item.whole("id"));
            ui.scope_id(id, |ui| {
                ui.spacing = 6.0;
                item_row(ui, shell, item, open);
            });
        }
        if !shown.is_empty() && !shell.there.news.whole && look::small_button(ui, t("olderNews")) {
            load(shell, true);
        }
    });
}

fn item_row(ui: &mut Ui, shell: &mut Shell, item: &Value, open: Option<&Value>) {
    let id = item.whole("id");
    let done = item.text("noteState") == "done";
    let title = match item.text("title") {
        "" => t("noTitle"),
        title => title,
    };
    let important = done && item["note"].whole("importance") >= 3;
    let at = item["publishedAt"]
        .as_i64()
        .unwrap_or(item.whole("foundAt"));
    look::line(
        ui,
        |ui| {
            let mark = if important { "! " } else { "" };
            let text = format!("{mark}{title}");
            if item.is("seen") {
                ui.label(&text);
            } else {
                look::strong(ui, &text);
            }
            look::small(ui, &format!("{} · {}", item.text("sourceTitle"), when(at)));
        },
        |ui| {
            if look::small_button(ui, t(if open.is_some() { "close" } else { "open" })) {
                if open.is_some() {
                    shell.there.news.item = None;
                } else {
                    open_item(shell, id);
                }
            }
        },
    );
    if open.is_some() || done {
        thought(ui, item);
    }
    let Some(open) = open else { return };
    let text = open.text("text");
    ui.label(if text.is_empty() { t("textGone") } else { text });
    ui.horizontal(|ui| {
        let address = item.text("address");
        // Other kinds of addresses could start a program.
        let is_page = address.starts_with("https://") || address.starts_with("http://");
        if is_page && look::small_button(ui, t("openPage")) {
            shell.opens.push(address.to_string());
        }
        if !text.is_empty() && item.text("noteState") != "waiting" {
            let button = if done { "readAgain" } else { "letRead" };
            if look::small_button(ui, t(button)) {
                let path = format!("/api/items/{id}/read");
                shell.call("POST", path, json!({}), |shell, _| {
                    shell.say(t("willRead"));
                    load(shell, false);
                });
            }
        }
    });
}

/// What the model wrote about an entry.
pub fn thought(ui: &mut Ui, item: &Value) {
    match item.text("noteState") {
        "waiting" => {
            look::note(ui, t("willRead"));
        }
        "failed" => look::wrong(ui, t("noNote")),
        "done" => {
            let note = &item["note"];
            look::panel(ui, |ui| {
                ui.spacing = 4.0;
                let read = tf(
                    "readBy",
                    &[&item.text("model"), &when(item.whole("noteAt"))],
                );
                look::small(ui, &read);
                ui.label(note.text("summary"));
                for (name, label) in [("why", "whyLabel"), ("doubt", "doubtLabel")] {
                    if !note.text(name).is_empty() {
                        ui.label(&format!("{} {}", t(label), note.text(name)));
                    }
                }
                let importance = format!("importance.{}", note.whole("importance"));
                look::small(ui, words::find(&importance).unwrap_or_default());
            });
        }
        _ => {}
    }
}

fn connections(ui: &mut Ui, shell: &mut Shell, sources: &[Value]) {
    look::section(ui, t("connections"), |ui| {
        if sources.is_empty() {
            look::note(ui, t("noSources"));
        }
        for source in sources {
            let id = Id::new("source").with(source.whole("id"));
            ui.scope_id(id, |ui| {
                ui.spacing = 6.0;
                source_row(ui, shell, source);
            });
            ui.separator();
        }
        look::field(
            ui,
            t("sourceAddress"),
            &mut shell.there.news.address,
            "example.com",
        );
        ui.horizontal(|ui| {
            if look::main_button(ui, t("addSource")) {
                shell.say(t("lookingThere"));
                let input = json!({ "address": shell.there.news.address, "reads": true });
                shell.call("POST", "/api/sources", input, |shell, _| {
                    let address = std::mem::take(&mut shell.there.news.address);
                    shell.say(tf("sourceAdded", &[&address]));
                    load(shell, false);
                });
            }
            if look::small_button(ui, t("importList")) {
                shell.pick_file(t("importList"), |shell, file| import(shell, &file));
            }
            if look::small_button(ui, t("exportList")) {
                shell.call("GET", "/api/sources/opml", Value::Null, |shell, found| {
                    pick::save_text(shell, "cortex.opml", found.text("text"));
                });
            }
        });
    });
}

fn import(shell: &mut Shell, file: &Path) {
    const LARGEST: u64 = 4 << 20;
    let fits = std::fs::metadata(file).is_ok_and(|m| m.len() <= LARGEST);
    let text = std::fs::read_to_string(file).ok().filter(|_| fits);
    let Some(text) = text else {
        return shell.say(t("dailyErrors.no_list"));
    };
    let input = json!({ "text": text, "reads": false });
    shell.call("POST", "/api/sources/opml", input, |shell, done| {
        let (added, known) = (done.whole("added"), done.whole("known"));
        shell.say(tf("imported", &[&added, &known]));
        load(shell, false);
    });
}

fn change(shell: &mut Shell, id: i64, body: Value) {
    let path = format!("/api/sources/{id}");
    shell.call("POST", path, body, |shell, _| load(shell, false));
}

pub fn state_color(state: &str) -> Color {
    match state {
        "works" => look::GREEN,
        "quiet" | "shaky" => look::AMBER,
        "broken" => look::RED,
        _ => Color::white(0.35),
    }
}

fn source_row(ui: &mut Ui, shell: &mut Shell, source: &Value) {
    let id = source.whole("id");
    let state = source.text("state");
    let waits = state == "proposed";
    let open = shell.there.news.open_source == Some(id);
    let mut about = vec![words::named("sourceStates", state)];
    if let Some(at) = source["okAt"].as_i64() {
        about.push(tf("lastWorked", &[&when(at)]));
    }
    if source.whole("unseen") > 0 {
        about.push(tf("unseen", &[&source.whole("unseen")]));
    }
    look::line(
        ui,
        |ui| {
            ui.horizontal(|ui| {
                look::dot(ui, state_color(state));
                look::strong(ui, source.text("title"));
            });
            look::small(ui, &about.join(" · "));
        },
        |ui| {
            if waits && look::main_button(ui, t("turnOn")) {
                change(shell, id, json!({ "on": true }));
            }
            if look::small_button(ui, t(if open { "close" } else { "app.more" })) {
                shell.there.news.open_source = (!open).then_some(id);
            }
        },
    );
    let read = &source["lastRead"];
    if !read.is_null() {
        look::note(
            ui,
            &tf("lastRead", &[&read.text("title"), &when(read.whole("at"))]),
        );
    }
    let problem = source.text("problem");
    if !problem.is_empty() {
        look::wrong(ui, &words::named("sourceProblems", problem));
    }
    if open || waits {
        look::small(ui, &exact(source.text("address")));
    }
    if open {
        source_actions(ui, shell, source);
    }
}

fn source_actions(ui: &mut Ui, shell: &mut Shell, source: &Value) {
    let id = source.whole("id");
    let on = source.is("on");
    let is_feed = source.text("kind") == "feed";
    ui.horizontal(|ui| {
        if on && look::small_button(ui, t("checkNow")) {
            let path = format!("/api/sources/{id}/check");
            shell.call("POST", path, json!({}), |shell, _| load(shell, false));
        }
        if is_feed && look::small_button(ui, t("itsNews")) {
            list(shell, Some(id), String::new());
        }
        if look::turn_button(ui, on) {
            change(shell, id, json!({ "on": !on }));
        }
        if look::danger_button(ui, t("remove")) {
            let question = tf("removeSource", &[&source.text("title")]);
            shell.confirm(question, t("remove"), move |shell| {
                let path = format!("/api/sources/{id}");
                shell.call("DELETE", path, Value::Null, move |shell, _| {
                    if shell.there.news.source == Some(id) {
                        shell.there.news.source = None;
                    }
                    load(shell, false);
                });
            });
        }
    });
    let mut minutes = vec![15, 60, 180, 720, 1440];
    let every = source.count("every");
    if !minutes.contains(&every) {
        minutes.push(every);
    }
    let names: Vec<String> = minutes
        .iter()
        .map(|m| tf("everyTime", &[&duration(m * 60)]))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut chosen = minutes.iter().position(|m| *m == every).unwrap_or(0);
    if look::choose(ui, t("howOften"), &mut chosen, &names) {
        change(shell, id, json!({ "every": minutes[chosen] }));
    }
    let mut reads = source.is("reads");
    if is_feed
        && ui
            .add(Toggle::new(&mut reads).label(t("modelReads")))
            .changed()
    {
        change(shell, id, json!({ "reads": reads }));
    }
}

fn reading(ui: &mut Ui, shell: &mut Shell) {
    let has_model = shell.state.as_ref().is_some_and(|s| {
        ["model", "newsModel", "mailModel"]
            .iter()
            .any(|m| !s[*m].is_null())
    });
    look::section(ui, t("reading"), |ui| {
        ui.label(t(if has_model {
            "readingText"
        } else {
            "readingNoModel"
        }));
        let mine = &mut shell.there.news;
        look::area(ui, t("interests"), &mut mine.interests, 3);
        look::field(ui, t("mostRead"), &mut mine.most, "0");
        if look::main_button(ui, t("save")) {
            let most = mine.most.trim().parse::<u32>().unwrap_or(0);
            let input = json!({ "interests": mine.interests, "most": most });
            shell.call("POST", "/api/sources/reading", input, |shell, _| {
                shell.say(t("saved"));
            });
        }
    });
}
