//! The owner's mailboxes: what came in, what the model thought of it, and
//! drafts, which only a button here sends.

use std::sync::Arc;

use rust_glass::input::Key;
use rust_glass::prelude::*;
use serde_json::{Value, json};

use super::news::{state_color, thought};
use crate::look;
use crate::shell::{Shell, ask_server};
use crate::value::{Read, exact};
use crate::when::when;
use crate::words::{self, t, tf};

const PAGE: usize = 100;

/// What is written now.
#[derive(Default, Clone)]
struct Letter {
    /// None until it was saved.
    id: Option<i64>,
    source: i64,
    to: String,
    cc: String,
    subject: String,
    text: String,
    answers: Option<i64>,
    /// The title of the message that it answers.
    answered: String,
    /// It may have gone out already.
    again: bool,
}

#[derive(Default)]
struct NewBox {
    address: String,
    password: String,
    imap: String,
    smtp: String,
    user: String,
    reads: bool,
}

#[derive(Default)]
pub struct State {
    found: Option<Arc<Value>>,
    letters: Vec<Arc<Value>>,
    whole: bool,
    /// Which messages are listed.
    source: Option<i64>,
    search: String,
    typed: String,
    letter: Option<Arc<Value>>,
    pub open_box: Option<i64>,
    new: NewBox,
    password: String,
    writes: Option<Letter>,
}

pub fn load(shell: &mut Shell, more: bool) {
    let mine = &shell.there.mail;
    let last = mine.letters.last().filter(|_| more).map(|i| i.whole("id"));
    let mut wanted = json!({ "kind": "mail", "source": mine.source, "search": mine.search });
    if let Some(last) = last {
        wanted["before"] = last.into();
    }
    shell.with_server(
        move |client| {
            let found = ask_server(client, "GET", "/api/mail", &Value::Null)?;
            Ok((found, ask_server(client, "POST", "/api/items", &wanted)?))
        },
        move |shell, found| match found {
            Ok((found, items)) => {
                let mine = &mut shell.there.mail;
                mine.found = Some(Arc::new(found));
                if !more {
                    mine.letters.clear();
                }
                let items = items.list("items");
                mine.whole = items.len() < PAGE;
                mine.letters.extend(items.iter().cloned().map(Arc::new));
            }
            Err(why) => shell.say(why.words()),
        },
    );
}

fn list(shell: &mut Shell, source: Option<i64>, search: String) {
    let mine = &mut shell.there.mail;
    mine.source = source;
    mine.typed.clone_from(&search);
    mine.search = search;
    mine.letter = None;
    load(shell, false);
}

pub fn open_letter(shell: &mut Shell, id: i64) {
    let path = format!("/api/items/{id}");
    shell.call("GET", path, Value::Null, |shell, item| {
        let mine = &mut shell.there.mail;
        let id = item.whole("id");
        if let Some(listed) = mine.letters.iter_mut().find(|i| i.whole("id") == id) {
            Arc::make_mut(listed)["seen"] = true.into();
        }
        mine.letter = Some(Arc::new(item));
    });
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    let Some(found) = shell.there.mail.found.clone() else {
        look::waits(ui);
        return;
    };
    let boxes = found.list("mailboxes");
    if !boxes.is_empty() {
        if shell.there.mail.writes.is_some() {
            editor(ui, shell, boxes);
        }
        letters(ui, shell, boxes);
        drafts(ui, shell, found.list("drafts"));
    }
    mailboxes(ui, shell, boxes);
}

fn time_of(item: &Value) -> String {
    let at = item["publishedAt"].as_i64();
    when(at.unwrap_or(item.whole("foundAt")))
}

fn letters(ui: &mut Ui, shell: &mut Shell, boxes: &[Value]) {
    let source = shell.there.mail.source;
    let from = boxes.iter().find(|s| Some(s.whole("id")) == source);
    look::section(ui, from.map_or(t("mail"), |s| s.text("title")), |ui| {
        ui.horizontal(|ui| {
            if shell.there.mail.writes.is_none() && look::main_button(ui, t("writeMail")) {
                shell.there.mail.writes = Some(Letter {
                    source: source.unwrap_or(boxes[0].whole("id")),
                    ..Letter::default()
                });
            }
            if from.is_some() && look::small_button(ui, t("allMail")) {
                list(shell, None, String::new());
            }
            if look::small_button(ui, t("markSeen")) {
                let input = json!({ "kind": "mail", "source": source });
                shell.call("POST", "/api/items/seen", input, |shell, _| {
                    load(shell, false)
                });
            }
            let field = Fill::new().min(160.0).show(ui, |ui| {
                let typed = &mut shell.there.mail.typed;
                let width = ui.available_width();
                let field = TextEdit::new(typed).width(width);
                ui.add(field.search().hint(t("searchMail")))
            });
            ui.ctx.access_label(field.id, t("searchMail"));
            if field.focused && ui.ctx.input.key(Key::Enter) {
                let words = shell.there.mail.typed.trim().to_string();
                list(shell, source, words);
            }
        });
        // One that a notice led to may not be in the list.
        let open = shell.there.mail.letter.clone();
        let mut shown = shell.there.mail.letters.clone();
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
            let id = Id::new("letter").with(item.whole("id"));
            let open = open
                .as_deref()
                .filter(|o| o.whole("id") == item.whole("id"));
            ui.scope_id(id, |ui| {
                ui.spacing = 6.0;
                letter_row(ui, shell, item, open);
            });
        }
        if !shown.is_empty() && !shell.there.mail.whole && look::small_button(ui, t("olderNews")) {
            load(shell, true);
        }
    });
}

fn letter_row(ui: &mut Ui, shell: &mut Shell, item: &Value, open: Option<&Value>) {
    let id = item.whole("id");
    let done = item.text("noteState") == "done";
    let title = match item.text("title") {
        "" => t("noTitle"),
        title => title,
    };
    let important = done && item["note"].whole("importance") >= 3;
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
            let (author, to) = (item.text("author"), item.text("sourceTitle"));
            look::small(ui, &format!("{author} · {to} · {}", time_of(item)));
        },
        |ui| {
            if look::small_button(ui, t(if open.is_some() { "close" } else { "open" })) {
                if open.is_some() {
                    shell.there.mail.letter = None;
                } else {
                    open_letter(shell, id);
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
        if !item.text("address").is_empty() && look::main_button(ui, t("answerMail")) {
            shell.there.mail.writes = Some(answer(open));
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

fn answer(item: &Value) -> Letter {
    let title = item.text("title");
    let small = title.to_lowercase();
    let is_answer = ["re:", "ynt:", "yan:"].iter().any(|s| small.starts_with(s));
    let quoted: Vec<String> = item
        .text("text")
        .lines()
        .map(|l| format!("> {l}"))
        .collect();
    Letter {
        source: item.whole("source"),
        to: item.text("address").replace("mailto:", ""),
        subject: if is_answer {
            title.to_string()
        } else {
            format!("Re: {title}")
        },
        text: format!(
            "\n\n{}, {}:\n{}",
            item.text("author"),
            time_of(item),
            quoted.join("\n")
        ),
        answers: Some(item.whole("id")),
        answered: title.to_string(),
        ..Letter::default()
    }
}

fn editor(ui: &mut Ui, shell: &mut Shell, boxes: &[Value]) {
    let Some(mut letter) = shell.there.mail.writes.take() else {
        return;
    };
    let mut keep = true;
    look::section(ui, t("writeMail"), |ui| {
        if !letter.answered.is_empty() {
            look::note(ui, &tf("answersTo", &[&letter.answered]));
        }
        let names: Vec<&str> = boxes.iter().map(|b| b.text("title")).collect();
        let is_from = |b: &Value| b.whole("id") == letter.source;
        let mut from = boxes.iter().position(is_from).unwrap_or(0);
        look::choose(ui, t("mailFrom"), &mut from, &names);
        letter.source = boxes[from].whole("id");
        look::field(ui, t("mailTo"), &mut letter.to, "");
        look::field(ui, t("mailCc"), &mut letter.cc, "");
        look::field(ui, t("mailSubject"), &mut letter.subject, "");
        look::area(ui, t("mailBody"), &mut letter.text, 12);
        ui.horizontal(|ui| {
            if look::main_button(ui, t("sendMail")) {
                let to = [letter.to.trim(), letter.cc.trim()];
                let to: Vec<&str> = to.into_iter().filter(|a| !a.is_empty()).collect();
                if !to.is_empty() {
                    let sent = letter.clone();
                    let question = tf("confirmSend", &[&to.join(", ")]);
                    shell.confirm(question, t("sendMail"), move |shell| {
                        save(shell, &sent, true);
                    });
                }
            }
            if look::small_button(ui, t("saveDraft")) {
                save(shell, &letter, false);
            }
            keep = !look::small_button(ui, t("cancel"));
        });
    });
    if keep {
        shell.there.mail.writes = Some(letter);
    }
}

fn save(shell: &mut Shell, letter: &Letter, sends: bool) {
    let input = json!({
        "id": letter.id, "source": letter.source, "to": letter.to, "cc": letter.cc,
        "subject": letter.subject, "text": letter.text, "answers": letter.answers,
    });
    let again = letter.again;
    shell.call("POST", "/api/drafts", input, move |shell, made| {
        shell.there.mail.writes = None;
        if !sends {
            shell.say(t("saved"));
            return load(shell, false);
        }
        let path = format!("/api/drafts/{}/send", made.whole("id"));
        let input = json!({ "again": again });
        shell.call_or("POST", path, input, |shell, sent| {
            shell.say(match sent {
                Ok(_) => t("mailSent").to_string(),
                Err(why) => why.words(),
            });
            load(shell, false);
        });
    });
}

fn drafts(ui: &mut Ui, shell: &mut Shell, drafts: &[Value]) {
    look::section(ui, t("drafts"), |ui| {
        look::note(ui, t("draftText"));
        if drafts.is_empty() {
            look::note(ui, t("noDrafts"));
        }
        for draft in drafts {
            ui.separator();
            let id = Id::new("draft").with(draft.whole("id"));
            ui.scope_id(id, |ui| {
                ui.spacing = 6.0;
                draft_row(ui, shell, draft);
            });
        }
    });
}

fn draft_row(ui: &mut Ui, shell: &mut Shell, draft: &Value) {
    let id = draft.whole("id");
    let state = draft.text("state");
    let mut about = vec![
        draft.text("to").to_string(),
        words::named("draftStates", state),
    ];
    if draft.is("byAgent") {
        about.push(t("draftByAgent").into());
    }
    let at = draft["sentAt"].as_i64();
    about.push(when(at.unwrap_or(draft.whole("at"))));
    look::line(
        ui,
        |ui| {
            look::strong(
                ui,
                match draft.text("subject") {
                    "" => t("noTitle"),
                    title => title,
                },
            );
            look::small(ui, &about.join(" · "));
        },
        |ui| {
            let waits = matches!(state, "draft" | "failed" | "unknown");
            if waits && look::small_button(ui, t("open")) {
                shell.there.mail.writes = Some(Letter {
                    id: Some(id),
                    source: draft.whole("source"),
                    to: draft.text("to").into(),
                    cc: draft.text("cc").into(),
                    subject: draft.text("subject").into(),
                    text: draft.text("text").into(),
                    answers: None,
                    answered: draft.text("answers").into(),
                    again: state == "unknown",
                });
            }
            if state != "sending" && look::danger_button(ui, t("remove")) {
                let path = format!("/api/drafts/{id}");
                shell.call("DELETE", path, Value::Null, |shell, _| load(shell, false));
            }
        },
    );
    let problem = draft.text("problem");
    if !problem.is_empty() {
        look::wrong(ui, &words::named("sourceProblems", problem));
    }
    if state == "unknown" {
        look::wrong(ui, t("dailyErrors.mail_unknown"));
    }
    ui.label(exact(draft.text("text")).trim());
}

fn mailboxes(ui: &mut Ui, shell: &mut Shell, boxes: &[Value]) {
    look::section(ui, t("mailboxes"), |ui| {
        look::note(ui, t("mailText"));
        if boxes.is_empty() {
            look::note(ui, t("noMailboxes"));
        }
        for one in boxes {
            let id = Id::new("mailbox").with(one.whole("id"));
            ui.scope_id(id, |ui| {
                ui.spacing = 6.0;
                box_row(ui, shell, one);
            });
            ui.separator();
        }
        let new = &mut shell.there.mail.new;
        look::field(ui, t("mailAddress"), &mut new.address, "ada@example.com");
        look::key_field(ui, t("mailPassword"), &mut new.password);
        look::note(ui, t("mailPasswordText"));
        look::folded(ui, t("mailServers"), |ui| {
            let hint = "imap.example.com:993";
            look::field(ui, t("imapServer"), &mut new.imap, hint);
            let hint = "smtp.example.com:465";
            look::field(ui, t("smtpServer"), &mut new.smtp, hint);
            look::field(ui, t("mailUser"), &mut new.user, "");
        });
        ui.add(Toggle::new(&mut new.reads).label(t("mailReads")));
        look::note(ui, t("mailReadsText"));
        if look::main_button(ui, t("addMailbox")) {
            let new = &shell.there.mail.new;
            let input = json!({
                "address": new.address, "password": new.password, "imap": new.imap,
                "smtp": new.smtp, "user": new.user, "reads": new.reads,
            });
            shell.say(t("lookingThere"));
            shell.call("POST", "/api/mail", input, |shell, _| {
                let new = std::mem::take(&mut shell.there.mail.new);
                shell.say(tf("sourceAdded", &[&new.address]));
                load(shell, false);
            });
        }
    });
}

fn change(shell: &mut Shell, id: i64, body: Value) {
    let path = format!("/api/sources/{id}");
    shell.call("POST", path, body, |shell, _| load(shell, false));
}

fn box_row(ui: &mut Ui, shell: &mut Shell, one: &Value) {
    let id = one.whole("id");
    let state = one.text("state");
    let open = shell.there.mail.open_box == Some(id);
    let mut about = vec![words::named("sourceStates", state)];
    if let Some(at) = one["okAt"].as_i64() {
        about.push(tf("lastWorked", &[&when(at)]));
    }
    if one.whole("unseen") > 0 {
        about.push(tf("unseen", &[&one.whole("unseen")]));
    }
    look::line(
        ui,
        |ui| {
            ui.horizontal(|ui| {
                look::dot(ui, state_color(state));
                look::strong(ui, one.text("title"));
            });
            look::small(ui, &about.join(" · "));
        },
        |ui| {
            if look::small_button(ui, t(if open { "close" } else { "app.more" })) {
                shell.there.mail.open_box = (!open).then_some(id);
                shell.there.mail.password.clear();
            }
        },
    );
    let read = &one["lastRead"];
    if !read.is_null() {
        let at = when(read.whole("at"));
        look::note(ui, &tf("lastRead", &[&read.text("title"), &at]));
    }
    let problem = one.text("problem");
    if !problem.is_empty() {
        look::wrong(ui, &words::named("sourceProblems", problem));
    }
    if open {
        box_actions(ui, shell, one);
    }
}

fn box_actions(ui: &mut Ui, shell: &mut Shell, one: &Value) {
    let id = one.whole("id");
    let on = one.is("on");
    ui.horizontal(|ui| {
        if on && look::small_button(ui, t("checkNow")) {
            let path = format!("/api/sources/{id}/check");
            shell.call("POST", path, json!({}), |shell, _| load(shell, false));
        }
        if look::small_button(ui, t("itsMail")) {
            list(shell, Some(id), String::new());
        }
        if look::turn_button(ui, on) {
            change(shell, id, json!({ "on": !on }));
        }
        if look::danger_button(ui, t("remove")) {
            let question = tf("removeMailbox", &[&one.text("title")]);
            shell.confirm(question, t("remove"), move |shell| {
                let path = format!("/api/sources/{id}");
                shell.call("DELETE", path, Value::Null, move |shell, _| {
                    let mine = &mut shell.there.mail;
                    mine.source = mine.source.filter(|s| *s != id);
                    mine.writes = None;
                    load(shell, false);
                });
            });
        }
    });
    let mut reads = one.is("reads");
    let toggle = ui.add(Toggle::new(&mut reads).label(t("mailReads")));
    if toggle.changed() {
        change(shell, id, json!({ "reads": reads }));
    }
    look::note(ui, t("mailReadsText"));
    look::folded(ui, t("changePassword"), |ui| {
        look::key_field(ui, t("mailPassword"), &mut shell.there.mail.password);
        if look::small_button(ui, t("save")) {
            let input = json!({ "password": shell.there.mail.password });
            let path = format!("/api/mail/{id}/password");
            shell.call("POST", path, input, |shell, _| {
                shell.there.mail.password.clear();
                shell.say(t("saved"));
                load(shell, false);
            });
        }
    });
}
