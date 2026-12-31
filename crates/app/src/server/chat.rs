//! Conversations with the model of the server, and with its agent.

use std::sync::Arc;
use std::time::Duration;

use rust_glass::input::Key;
use rust_glass::prelude::*;
use rust_glass::widgets::scroll::{scroll_offset, set_scroll_offset};
use serde_json::{Value, json};

use super::agent;
use crate::look;
use crate::shell::{Page, Shell, ask_server};
use crate::value::Read;
use crate::words::{self, count, t, tf};

#[derive(Default)]
pub struct State {
    list: Arc<Value>,
    /// The open chat; None for a new one.
    pub open: Option<Arc<Value>>,
    pub draft: String,
    /// A new chat is one of the agent, unless the owner only wants to talk.
    only_talks: bool,
    /// Its place in the list of projects, after "none".
    project: usize,
    /// Raised with each chat that is opened, so that only one is followed.
    following: u64,
    /// The end of the text stays in view while the answer grows.
    at_end: bool,
    deepest: f32,
    focus: bool,
}

pub fn load_list(shell: &mut Shell) {
    shell.call("GET", "/api/chats", Value::Null, |shell, found| {
        shell.there.chat.list = Arc::new(found);
    });
}

/// Open a chat from another page.
pub fn go_to(shell: &mut Shell, id: i64) {
    shell.page = Page::Chat;
    open(shell, Some(id));
}

pub fn open(shell: &mut Shell, id: Option<i64>) {
    shell.there.chat.following += 1;
    let Some(id) = id else {
        shell.there.chat.open = None;
        shell.there.chat.focus = true;
        return;
    };
    let path = format!("/api/chats/{id}");
    shell.call("GET", path, Value::Null, |shell, chat| {
        let mine = &mut shell.there.chat;
        let last = |c: &Value| c.list("messages").last().map(|m| m.whole("id"));
        if mine.open.as_deref().and_then(last) != last(&chat) {
            mine.at_end = true;
        }
        mine.open = Some(Arc::new(chat));
        mine.following += 1;
        follow(shell, mine_turn(shell), 0);
    });
}

fn mine_turn(shell: &Shell) -> u64 {
    shell.there.chat.following
}

/// Bring what the server has written since, until the answer has ended.
fn follow(shell: &mut Shell, turn: u64, failures: u64) {
    let Some(chat) = shell.there.chat.open.clone() else {
        return;
    };
    let Some(last) = chat.list("messages").last() else {
        return;
    };
    if last.text("state") != "running" {
        return;
    }
    let (id, from) = (last.whole("id"), last.text("text").len());
    shell.with_server(
        move |client| {
            std::thread::sleep(Duration::from_millis(300 * (failures + 1)));
            let path = format!("/api/messages/{id}/{from}");
            ask_server(client, "GET", &path, &Value::Null)
        },
        move |shell, answer| {
            if mine_turn(shell) != turn {
                return;
            }
            let news = match answer {
                Ok(news) => news,
                // The computer may have slept; give up after a while.
                Err(why) if why.code == "gone" && failures < 10 => {
                    return follow(shell, turn, failures + 1);
                }
                Err(why) => return shell.say(why.words()),
            };
            take_news(shell, &news);
            if news.text("state") == "running" {
                follow(shell, turn, 0);
            } else {
                let id = shell.there.chat.open.as_ref().map(|c| c.whole("id"));
                open(shell, id);
                load_list(shell);
            }
        },
    );
}

fn take_news(shell: &mut Shell, news: &Value) {
    let waits = |v: &Value| {
        v.list("actions")
            .iter()
            .any(|a| a.text("state") == "waiting")
    };
    let Some(chat) = &mut shell.there.chat.open else {
        return;
    };
    let chat = Arc::make_mut(chat);
    let Some(last) = chat["messages"].as_array_mut().and_then(|m| m.last_mut()) else {
        return;
    };
    let asks = waits(news) && !waits(last);
    let text = format!("{}{}", last.text("text"), news.text("text"));
    last["text"] = text.into();
    for name in ["state", "error", "actions", "output"] {
        last[name] = news[name].clone();
    }
    if asks {
        shell.say(t("waitsForYou"));
        load_list(shell);
    }
}

fn send(shell: &mut Shell) {
    let mine = &shell.there.chat;
    let text = mine.draft.trim().to_string();
    if text.is_empty() || is_running(shell) {
        return;
    }
    let projects = shell.state.as_ref().map_or(&[][..], |s| s.list("projects"));
    let project = mine.project.checked_sub(1).and_then(|i| projects.get(i));
    let input = json!({
        "chat": mine.open.as_ref().map(|c| c.whole("id")),
        "project": project.map_or("", |p| p.text("id")),
        "agent": !mine.only_talks,
        "text": text,
    });
    shell.call("POST", "/api/chats", input, |shell, sent| {
        shell.there.chat.draft.clear();
        load_list(shell);
        open(shell, Some(sent.whole("chat")));
    });
}

fn is_running(shell: &Shell) -> bool {
    let chat = shell.there.chat.open.as_ref();
    let last = chat.and_then(|c| c.list("messages").last());
    last.is_some_and(|m| m.text("state") == "running")
}

pub fn show(ctx: &mut Context, rect: Rect, shell: &mut Shell) {
    const LIST: f32 = 210.0;
    const NARROW: f32 = 640.0;
    let has_model = shell.state.as_ref().is_some_and(|s| !s["model"].is_null());
    let mut talk = rect.shrink2(vec2(12.0, 12.0));
    let chats = shell.there.chat.list.clone();
    let has_chats = !chats.list("chats").is_empty();
    let is_narrow = rect.width() <= NARROW;
    if has_chats && !is_narrow {
        let list = Rect {
            min: talk.min,
            max: vec2(talk.min.x + LIST, talk.max.y),
        };
        talk.min.x = list.max.x + 12.0;
        region(ctx, "chats", list, |ui| chat_list(ui, shell, &chats));
    }
    region(ctx, "talk", talk, |ui| {
        if has_chats && is_narrow {
            chat_choice(ui, shell, &chats);
        }
        if !has_model && shell.there.chat.open.is_none() {
            look::section(ui, t("noModelTitle"), |ui| {
                ui.label(t("noModelText"));
                if look::main_button(ui, t("connect")) {
                    shell.show(Page::Server);
                }
            });
            return;
        }
        ui.bottom(|ui| {
            if has_model {
                composer(ui, shell);
            } else if look::main_button(ui, t("connect")) {
                shell.show(Page::Server);
            }
        });
        match shell.there.chat.open.clone() {
            Some(chat) => conversation(ui, shell, &chat),
            None => beginning(ui, shell),
        }
    });
}

/// The name of a chat in a list: who gave the task, and whether it waits.
fn listed(chat: &Value) -> String {
    let mut title = chat.text("title").to_string();
    if !chat.text("taskBy").is_empty() {
        title = format!("{} · {title}", tf("taskFrom", &[&chat.text("taskBy")]));
    }
    if chat.is("waits") {
        title = format!("{} {title}", t("waitsShort"));
    }
    title
}

/// The list of chats where there is no room for one.
fn chat_choice(ui: &mut Ui, shell: &mut Shell, chats: &Value) {
    let chats = chats.list("chats");
    let names: Vec<String> = chats.iter().map(listed).collect();
    let mut options = vec![t("newChat")];
    options.extend(names.iter().map(String::as_str));
    let now = shell.there.chat.open.as_ref().map(|c| c.whole("id"));
    let at = now.and_then(|id| chats.iter().position(|c| c.whole("id") == id));
    let mut at = at.map_or(0, |at| at + 1);
    let width = ui.available_width();
    if ComboBox::new(&mut at, &options).width(width).show(ui) {
        open(shell, at.checked_sub(1).map(|at| chats[at].whole("id")));
    }
}

fn chat_list(ui: &mut Ui, shell: &mut Shell, chats: &Value) {
    ui.spacing = 6.0;
    let width = ui.available_width();
    let new = Button::new(t("newChat")).icon(Icon::Plus).width(width);
    if ui.add(new).clicked() {
        open(shell, None);
    }
    let now = shell.there.chat.open.as_ref().map(|c| c.whole("id"));
    ScrollArea::new().id("chats").show(ui, |ui| {
        ui.spacing = 2.0;
        for chat in chats.list("chats") {
            let id = chat.whole("id");
            let icon = if chat.is("waits") {
                Icon::Bell
            } else {
                Icon::Compose
            };
            if look::row(ui, icon, &listed(chat), now == Some(id)) {
                open(shell, Some(id));
            }
        }
    });
}

fn composer(ui: &mut Ui, shell: &mut Shell) {
    super::files::transfers(ui, shell);
    let id = Id::new("draft focus");
    let typing: bool = ui.ctx.get(id);
    // Enter sends; with Shift it begins a new line.
    let sends = typing
        && !ui.ctx.input.modifiers.shift
        && ui.ctx.input.preedit.is_none()
        && ui.ctx.input.key_once(Key::Enter)
        && ui.ctx.input.take_key(Key::Enter);
    let running = is_running(shell);
    ui.horizontal(|ui| {
        Fill::new().show(ui, |ui| {
            let width = ui.available_width();
            let field = TextEdit::new(&mut shell.there.chat.draft).width(width);
            let field = ui.add(field.hint(t("write")).rows(3));
            ui.ctx.access_label(field.id, t("write"));
            ui.ctx.set(id, field.focused);
            if std::mem::take(&mut shell.there.chat.focus) {
                ui.ctx.set_focus(Some(field.id));
            }
        });
        if look::small_button(ui, t("app.sendFiles")) {
            super::files::send_with_message(shell);
        }
        if running {
            if look::small_button(ui, t("stopAnswer")) {
                stop(shell);
            }
        } else if look::main_button(ui, t("send")) || sends {
            send(shell);
        }
    });
}

fn stop(shell: &mut Shell) {
    let chat = shell.there.chat.open.as_ref();
    let last = chat.and_then(|c| c.list("messages").last());
    let Some(id) = last.map(|m| m.whole("id")) else {
        return;
    };
    let path = format!("/api/messages/{id}/stop");
    shell.call_or("POST", path, Value::Null, |shell, answer| {
        // It may have ended in the same moment.
        if let Err(why) = answer
            && why.code != "not_found"
        {
            shell.say(why.words());
        }
    });
}

fn beginning(ui: &mut Ui, shell: &mut Shell) {
    let Some(state) = shell.state.clone() else {
        return;
    };
    let model = &state["model"];
    look::section(ui, t("ask"), |ui| {
        let key = if model.is("far") {
            "askText"
        } else {
            "askText.no"
        };
        ui.label(&tf(key, &[&model.text("name")]));
        let mut works = !shell.there.chat.only_talks;
        ui.add(Toggle::new(&mut works).label(t("agentChoice")));
        shell.there.chat.only_talks = !works;
        look::note(ui, t("agentChoiceText"));
        let projects = state.list("projects");
        if projects.is_empty() {
            return;
        }
        let mut names = vec![t("noProject")];
        names.extend(projects.iter().map(|p| p.text("name")));
        let chosen = &mut shell.there.chat.project;
        look::choose(ui, t("projectLabel"), chosen, &names);
        look::note(ui, t("projectText"));
    });
}

fn conversation(ui: &mut Ui, shell: &mut Shell, chat: &Value) {
    let id = chat.whole("id");
    look::line(
        ui,
        |ui| {
            look::title_text(ui, chat.text("title"));
            let mut about = Vec::new();
            if !chat.text("taskBy").is_empty() {
                about.push(tf("taskFrom", &[&chat.text("taskBy")]));
            }
            if chat.is("agent") {
                about.push(t("withAgent").to_string());
            }
            if !chat.text("project").is_empty() {
                about.push(tf("withProject", &[&chat.text("project")]));
            }
            if !about.is_empty() {
                look::small(ui, &about.join(" · "));
            }
        },
        |ui| {
            if look::danger_button(ui, t("deleteChat")) {
                shell.confirm(t("sureDelete"), t("deleteChat"), move |shell| {
                    let path = format!("/api/chats/{id}");
                    shell.call("DELETE", path, Value::Null, |shell, _| {
                        load_list(shell);
                        open(shell, None);
                    });
                });
            }
        },
    );
    let view = ui.available_height();
    if shell.there.chat.at_end {
        let deepest = shell.there.chat.deepest;
        set_scroll_offset(ui, "log", vec2(0.0, deepest));
    }
    let mut height = 0.0;
    ScrollArea::new()
        .id("log")
        .fade(10.0, 10.0)
        .insets(8.0, 12.0)
        .show(ui, |ui| {
            ui.spacing = 12.0;
            if chat.is("leftOut") {
                look::note(ui, t("leftOut"));
            }
            for message in chat.list("messages") {
                let key = Id::new("message").with(message.whole("id"));
                ui.scope_id(key, |ui| show_message(ui, shell, chat, message));
            }
            height = ui.used().height() + 20.0;
        });
    let deepest = (height - view).max(0.0);
    let grown = (deepest - shell.there.chat.deepest).abs() > 0.5;
    let offset = scroll_offset(ui, "log").y;
    if !grown {
        // The wheel decides whether the end is followed.
        shell.there.chat.at_end = offset >= deepest - 30.0;
    } else {
        shell.there.chat.deepest = deepest;
        ui.ctx.request_relayout();
    }
}

fn show_message(ui: &mut Ui, shell: &mut Shell, chat: &Value, message: &Value) {
    let text = message.text("text");
    if message.text("role") == "user" {
        let width = (ui.available_width() * 0.8).min(620.0);
        let indent = ui.available_width() - width;
        ui.horizontal(|ui| {
            ui.space(indent);
            ui.vertical(width, |ui| {
                look::panel(ui, |ui| {
                    ui.label(text);
                });
            });
        });
        return;
    }
    let actions = message.list("actions");
    let mut from = 0;
    for action in actions {
        let to = usize::try_from(action.whole("place")).unwrap_or(0);
        written(ui, text.get(from..to).unwrap_or_default());
        agent::card(
            ui,
            shell,
            action,
            message.text("output"),
            Some(chat.whole("id")),
        );
        from = to;
    }
    written(ui, text.get(from..).unwrap_or_default());
    let works = |a: &Value| matches!(a.text("state"), "waiting" | "running");
    let state = message.text("state");
    if state == "running" {
        if !actions.iter().any(works) && (chat.is("agent") || text.is_empty()) {
            ui.horizontal(|ui| {
                ui.spinner();
                look::note(ui, t("waiting"));
            });
        }
        return;
    }
    let end = match state {
        "cut" => Some("cut"),
        "stopped" => Some("halted"),
        "failed" => Some("answerFailed"),
        _ => None,
    };
    if let Some(end) = end {
        look::wrong(ui, t(end));
        if !message.text("error").is_empty() {
            look::small(ui, &words::named("answerErrors", message.text("error")));
        }
    }
    let sources = message.list("sources");
    if !sources.is_empty() {
        let title = count("sources", sources.len() as u64);
        ui.collapsing(&title, |ui| {
            for source in sources.iter().filter_map(Value::as_str) {
                look::small(ui, &format!("• {source}"));
            }
        });
    }
    if !text.is_empty()
        && ui
            .add(Button::new(t("copy")).icon(Icon::Copy).small().plain())
            .clicked()
    {
        shell.copies.push(text.to_string());
    }
}

/// Text of the model as paragraphs and code. Never links or pictures: a text
/// could use them to send something out.
fn written(ui: &mut Ui, text: &str) {
    for (i, part) in split_code(text).into_iter().enumerate() {
        if i % 2 == 0 {
            if !part.trim().is_empty() {
                ui.label(part.trim());
            }
        } else {
            look::pre(ui, "code", part);
        }
    }
}

/// Paragraphs and code in turn, beginning with a paragraph.
fn split_code(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut from = 0;
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if line.starts_with("```") {
            parts.push(&text[from..at]);
            from = at + line.len();
        }
        at += line.len();
    }
    parts.push(&text[from..]);
    parts
}

#[cfg(test)]
mod tests {
    #[test]
    fn code_is_told_from_text() {
        let parts = super::split_code("a\n```rust\nlet x;\n```\nb ``` c");
        assert_eq!(parts, ["a\n", "let x;\n", "b ``` c"]);
        // An answer that is still being written.
        assert_eq!(super::split_code("```\nx"), ["", "x"]);
    }
}
