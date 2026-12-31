//! What the server wants to tell, and where else it says so.

use std::sync::Arc;
use std::time::Duration;

use rust_glass::prelude::*;
use serde_json::{Value, json};

use crate::look;
use crate::shell::{Page, Shell, ask_server};
use crate::value::Read;
use crate::when::when;
use crate::words::{self, t, tf};

const EVERY: Duration = Duration::from_secs(15);

#[derive(Default)]
pub struct State {
    pub found: Option<Arc<Value>>,
    /// Typed, but not saved yet.
    address: Option<String>,
    /// The newest one that was already said.
    told: Option<i64>,
}

impl State {
    pub fn unseen(&self) -> usize {
        let list = self.found.as_ref().map_or(&[][..], |f| f.list("notices"));
        list.iter().filter(|n| !n.is("seen")).count()
    }
}

fn text(notice: &Value) -> String {
    let detail = notice.text("detail");
    let key = format!("noticeKinds.{}", notice.text("kind"));
    match words::find(&key) {
        Some(_) => tf(&key, &[&detail, &when(notice.whole("target"))]),
        None => detail.to_string(),
    }
}

pub fn load(shell: &mut Shell) {
    shell.call_or("GET", "/api/notices", Value::Null, take);
}

fn take(shell: &mut Shell, answer: Result<Value, crate::shell::Refused>) {
    let Ok(found) = answer else { return };
    let mine = &mut shell.there.notices;
    let newest = found.list("notices").first().map_or(0, |n| n.whole("id"));
    let told = mine.told.unwrap_or(newest);
    let news = found.list("notices").iter();
    let news = news.filter(|n| n.whole("id") > told && !n.is("seen"));
    let news = news.map(text).next();
    mine.told = Some(told.max(newest));
    mine.found = Some(Arc::new(found));
    if let Some(news) = news {
        shell.say(news);
    }
}

/// Ask now and then while the window is open.
pub fn watch(shell: &mut Shell) {
    let first = shell.there.notices.found.is_none();
    shell.with_server(
        move |client| {
            if !first {
                std::thread::sleep(EVERY);
            }
            ask_server(client, "GET", "/api/notices", &Value::Null)
        },
        |shell, answer| {
            if shell.state.is_none() {
                return;
            }
            let failed = answer.is_err();
            take(shell, answer);
            if failed && shell.there.notices.found.is_none() {
                shell.there.notices.found = Some(Arc::new(json!({ "notices": [] })));
            }
            watch(shell);
        },
    );
}

/// Where a notice leads.
fn open(shell: &mut Shell, notice: &Value) {
    let target = notice.whole("target");
    match notice.text("kind") {
        "news_important" => {
            shell.show(Page::News);
            super::news::open_item(shell, target);
        }
        "mail_important" => {
            shell.show(Page::Mail);
            super::mail::open_letter(shell, target);
        }
        "mail_broken" => {
            shell.there.mail.open_box = Some(target);
            shell.show(Page::Mail);
        }
        "tools_new" | "tools_broken" => {
            shell.there.tools.open = Some(target);
            shell.show(Page::Programs);
        }
        "draft" => shell.show(Page::Mail),
        "source_broken" => {
            shell.there.news.open_source = Some(target);
            shell.show(Page::News);
        }
        "update_failed" => shell.show(Page::Server),
        "event_soon" | "job_missed" => shell.show(Page::Calendar),
        "change_waits" | "change_failed" | "decision_proposed" => {
            shell.there.projects.wanted = Some(target);
            shell.show(Page::Projects);
        }
        _ if target > 0 => super::chat::go_to(shell, target),
        "job_failed" => shell.show(Page::Calendar),
        _ => shell.show(Page::News),
    }
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    let Some(found) = shell.there.notices.found.clone() else {
        look::waits(ui);
        return;
    };
    let list = found.list("notices");
    let unseen = shell.there.notices.unseen();
    let mut seen = false;
    look::card(
        ui,
        t("notices"),
        |ui| {
            seen = unseen > 0 && look::small_button(ui, t("markSeen"));
        },
        |ui| {
            if list.is_empty() {
                look::note(ui, t("noNotices"));
            }
            for notice in list {
                ui.separator();
                look::line(
                    ui,
                    |ui| {
                        if notice.is("seen") {
                            ui.label(&text(notice));
                        } else {
                            look::strong(ui, &text(notice));
                        }
                        look::small(ui, &when(notice.whole("at")));
                    },
                    |ui| {
                        if notice.text("kind") != "proposed" {
                            if look::small_button(ui, t("open")) {
                                open(shell, notice);
                            }
                            return;
                        }
                        // A proposal is a feed or a job; which, cannot be known here.
                        if look::small_button(ui, t("news")) {
                            shell.show(Page::News);
                        }
                        if look::small_button(ui, t("jobs")) {
                            shell.show(Page::Calendar);
                        }
                    },
                );
            }
        },
    );
    if seen {
        let last = json!({ "last": list[0].whole("id") });
        shell.call("POST", "/api/notices/seen", last, |shell, _| load(shell));
    }
    look::section(ui, t("app.phone"), |ui| {
        look::note(ui, t("signText"));
        let saved = found.text("address").to_string();
        let mut address = shell.there.notices.address.clone().unwrap_or(saved);
        if look::field(ui, t("signAddress"), &mut address, "https://ntfy.sh/…") {
            shell.there.notices.address = Some(address.clone());
        }
        if !found.text("problem").is_empty() {
            look::wrong(ui, &tf("signProblem", &[&found.text("problem")]));
        }
        if look::small_button(ui, t("save")) {
            let address = address.trim().to_string();
            let input = json!({ "address": address });
            shell.call("POST", "/api/notices/address", input, move |shell, _| {
                shell.there.notices.address = None;
                shell.say(t(if address.is_empty() {
                    "saved"
                } else {
                    "signSent"
                }));
                load(shell);
            });
        }
    });
}
