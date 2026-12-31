//! What the computer of the server does, and its services, logs and updates.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use cortex_link::client::Client;
use cortex_link::files::encode;
use rust_glass::prelude::*;
use serde_json::{Value, json};

use crate::look;
use crate::shell::{Page, Refused, Shell, ask_server};
use crate::value::Read;
use crate::when::when;
use crate::words::{decimal, duration, percent, size, t, tf};

const EVERY: Duration = Duration::from_secs(3);

type Answer = Result<Arc<Value>, Refused>;

#[derive(Default)]
pub struct State {
    now: Option<Arc<Value>>,
    watching: bool,
    /// Lists that are only read when somebody opens them.
    lists: HashMap<&'static str, Option<Answer>>,
    /// Service whose log is shown, and whether it is one of the user.
    service: Option<(String, bool)>,
    errors: bool,
    show_log: bool,
    desk: Option<Arc<Value>>,
    /// The desktop is asked, or something is changed there.
    desk_waits: bool,
    clipboard: bool,
    sound: bool,
    /// Port of this computer where a browser finds the desktop.
    desk_port: Option<u16>,
}

/// Read again while the page is open, and only then.
pub fn watch(shell: &mut Shell) {
    if std::mem::replace(&mut shell.there.machine.watching, true) {
        return;
    }
    shell.there.machine.desk = None;
    shell.there.machine.desk_waits = false;
    read(shell, true);
}

fn read(shell: &mut Shell, at_once: bool) {
    shell.with_server(
        move |client| {
            if !at_once {
                std::thread::sleep(EVERY);
            }
            ask_server(client, "GET", "/api/machine", &Value::Null)
        },
        |shell, found| {
            match found {
                Ok(found) => shell.there.machine.now = Some(Arc::new(found)),
                Err(why) if shell.there.machine.now.is_none() => shell.say(why.words()),
                Err(_) => {}
            }
            if shell.page == Page::Machine {
                read(shell, false);
            } else {
                shell.there.machine.watching = false;
            }
        },
    );
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    match shell.there.machine.now.clone() {
        Some(now) => numbers(ui, &now),
        None => look::waits(ui),
    }
    look::section(ui, t("desk.title"), |ui| desktop(ui, shell));
    list(ui, shell, "services", t("services"), services);
    let log = t("log");
    if std::mem::take(&mut shell.there.machine.show_log) {
        shell.there.machine.lists.remove("log");
    }
    list(ui, shell, "log", log, log_lines);
    list(ui, shell, "updates", t("updates"), updates);
    list(ui, shell, "ports", t("ports"), ports);
}

fn numbers(ui: &mut Ui, now: &Value) {
    let attention = now.list("attention");
    look::panel(ui, |ui| {
        if attention.is_empty() {
            ui.horizontal(|ui| {
                look::dot(ui, look::GREEN);
                look::strong(ui, t("allWell"));
            });
            return;
        }
        look::title_text(ui, t("attention"));
        for wanted in attention {
            let key = format!("attentions.{}", wanted.text("code"));
            look::wrong(ui, &tf(&key, &[&wanted.text("detail")]));
        }
    });
    look::section(ui, now.text("name"), |ui| {
        let since = tf("since", &[&duration(now.count("upSeconds"))]);
        look::note(ui, &format!("{} · {since}", now.text("system")));
        let busy = now.real("busy") / 100.0;
        let mut text = percent(busy);
        if let Some(warm) = now["temperature"].as_f64() {
            text = format!("{text} · {} °C", decimal(warm, 0));
        }
        look::measure(ui, t("processor"), busy, &text);
        for (title, used, all) in [
            ("memory", "memoryUsed", "memory"),
            ("swap", "swapUsed", "swap"),
        ] {
            let (used, all) = (now.count(used), now.count(all));
            if all > 0 {
                let text = format!("{} / {}", size(used), size(all));
                look::measure(ui, t(title), used as f64 / all as f64, &text);
            }
        }
        for disk in now.list("disks") {
            let (free, all) = (disk.count("free"), disk.count("size").max(1));
            let title = tf("disk", &[&disk.text("folder")]);
            let text = tf("freeSpace", &[&size(free)]);
            look::measure(ui, &title, 1.0 - free as f64 / all as f64, &text);
        }
        let (received, sent) = (size(now.count("received")), size(now.count("sent")));
        look::note(ui, &tf("traffic", &[&received, &sent]));
    });
    look::section(ui, t("processes"), |ui| {
        ui.spacing = 6.0;
        for process in now.list("processes") {
            let share = percent(process.real("busy") / 100.0);
            let memory = size(process.count("memory"));
            row(ui, process.text("name"), &format!("{share} · {memory}"));
        }
    });
}

fn load_desk(shell: &mut Shell, at_once: bool) {
    shell.there.machine.desk_waits = true;
    let read = move |client: &Client| {
        if !at_once {
            std::thread::sleep(EVERY);
        }
        ask_server(client, "GET", "/api/desk", &Value::Null)
    };
    shell.with_server(read, |shell, found| match found {
        Ok(found) => know_desk(shell, found),
        // `watch` lets it be asked again.
        Err(why) => shell.say(why.words()),
    });
}

fn know_desk(shell: &mut Shell, found: Value) {
    let is_fetching = found.is("fetching");
    shell.there.machine.desk = Some(Arc::new(found));
    shell.there.machine.desk_waits = false;
    if is_fetching {
        load_desk(shell, false);
    }
}

fn change_desk(shell: &mut Shell, what: &'static str) {
    let mine = &mut shell.there.machine;
    mine.desk_waits = true;
    let input = json!({ "do": what, "clipboard": mine.clipboard, "sound": mine.sound });
    shell.call_or("POST", "/api/desk", input, |shell, found| match found {
        Ok(found) => know_desk(shell, found),
        Err(why) => {
            shell.there.machine.desk_waits = false;
            shell.say(why.words());
        }
    });
}

fn open_desk(shell: &mut Shell, control: bool) {
    let port = shell.there.machine.desk_port;
    shell.with_server(
        move |client| Ok(client.show_desk(control, port)),
        |shell, shown| match shown {
            Ok(Ok((page, port))) => {
                shell.there.machine.desk_port = Some(port);
                shell.opens.push(page);
                load_desk(shell, true);
            }
            Ok(Err(why)) => shell.say(tf("error.unknown", &[&why])),
            Err(why) => shell.say(why.words()),
        },
    );
}

/// The remote desktop, a program of its own that not every server has.
fn desktop(ui: &mut Ui, shell: &mut Shell) {
    look::note(ui, t("desk.about"));
    let Some(desk) = shell.there.machine.desk.clone() else {
        if !shell.there.machine.desk_waits {
            load_desk(shell, true);
        }
        ui.spinner();
        return;
    };
    if !desk.is("program") {
        look::note(ui, t("desk.missing"));
        return;
    }
    if desk["ready"].is_null() {
        look::note(ui, t("desk.fetchText"));
        if !desk.text("problem").is_empty() {
            look::wrong(ui, desk.text("problem"));
        }
    }
    if shell.there.machine.desk_waits {
        look::note(ui, t("desk.busy"));
        return;
    }
    if desk["ready"].is_null() {
        if look::main_button(ui, t("desk.fetch")) {
            change_desk(shell, "get");
        }
        return;
    }
    if !desk.is("on") {
        let mine = &mut shell.there.machine;
        ui.add(Toggle::new(&mut mine.clipboard).label(t("desk.clipboard")));
        ui.add(Toggle::new(&mut mine.sound).label(t("desk.sound")));
        if look::main_button(ui, t("desk.start")) {
            change_desk(shell, "on");
        }
        return;
    }
    if !desk.list("guests").iter().any(|g| g.is("control")) {
        look::note(ui, t("desk.size"));
    }
    for guest in desk.list("guests") {
        let may = if guest.is("control") {
            "desk.uses"
        } else {
            "desk.sees"
        };
        look::small(ui, &tf(may, &[&guest.text("name")]));
    }
    ui.horizontal(|ui| {
        if look::main_button(ui, t("desk.use")) {
            open_desk(shell, true);
        }
        if look::small_button(ui, t("desk.look")) {
            open_desk(shell, false);
        }
        if look::danger_button(ui, t("desk.stop")) {
            shell.confirm(t("desk.sure"), t("desk.stop"), |shell| {
                change_desk(shell, "off");
            });
        }
    });
}

fn row(ui: &mut Ui, left: &str, right: &str) {
    look::line(
        ui,
        |ui| {
            ui.label(left);
        },
        |ui| {
            look::small(ui, right);
        },
    );
}

/// A list that opens on wish; read again each time it is opened.
fn list(
    ui: &mut Ui,
    shell: &mut Shell,
    name: &'static str,
    title: &str,
    rows: fn(&mut Ui, &mut Shell, &Value),
) {
    let open = look::folded(ui, title, |ui| {
        ui.spacing = 8.0;
        match shell.there.machine.lists.get(name).cloned() {
            None => {
                shell.there.machine.lists.insert(name, None);
                load(shell, name);
            }
            Some(None) => {
                ui.spinner();
            }
            Some(Some(Ok(found))) => rows(ui, shell, &found),
            Some(Some(Err(why))) if why.code == "no_tool" => {
                look::note(ui, t("noTool"));
            }
            Some(Some(Err(why))) => look::wrong(ui, &why.words()),
        }
    });
    let known = shell.there.machine.lists.get(name);
    if !open && matches!(known, Some(Some(_))) {
        shell.there.machine.lists.remove(name);
    }
}

fn load(shell: &mut Shell, name: &'static str) {
    let mine = &shell.there.machine;
    let query = match (&mine.service, mine.errors) {
        _ if name != "log" => String::new(),
        (Some((service, own)), _) => format!("?service={}&own={own}", encode(service)),
        (None, true) => "?errors=true".into(),
        (None, false) => String::new(),
    };
    let path = format!("/api/machine/{name}{query}");
    shell.call_or("GET", path, Value::Null, move |shell, found| {
        let lists = &mut shell.there.machine.lists;
        lists.insert(name, Some(found.map(Arc::new)));
    });
}

fn log_of(shell: &mut Shell, service: Option<(String, bool)>, errors: bool) {
    let mine = &mut shell.there.machine;
    mine.service = service;
    mine.errors = errors;
    mine.show_log = true;
}

fn services(ui: &mut Ui, shell: &mut Shell, found: &Value) {
    let list = found.list("services");
    let running = list.iter().filter(|s| s.text("active") == "active").count();
    look::note(ui, &tf("serviceCount", &[&list.len(), &running]));
    for (i, service) in list.iter().enumerate() {
        ui.scope_id(Id::new("service").with(i), |ui| {
            let name = service.text("name");
            let active = service.text("active");
            let color = match active {
                "active" => look::GREEN,
                "failed" => look::RED,
                _ => Color::white(0.35),
            };
            look::line(
                ui,
                |ui| {
                    ui.horizontal(|ui| {
                        look::dot(ui, color);
                        ui.label(name.trim_end_matches(".service"));
                    });
                    let detail = service.text("detail");
                    look::small(
                        ui,
                        &format!("{} · {active} ({detail})", service.text("text")),
                    );
                },
                |ui| {
                    if look::small_button(ui, t("log")) {
                        let service = Some((name.to_string(), service.is("own")));
                        log_of(shell, service, false);
                        shell.say(t("app.logBelow"));
                    }
                },
            );
        });
    }
}

fn log_lines(ui: &mut Ui, shell: &mut Shell, found: &Value) {
    let service = shell.there.machine.service.clone();
    let errors = shell.there.machine.errors;
    match &service {
        Some((name, _)) => look::strong(ui, &tf("logOf", &[name])),
        None => look::strong(ui, t(if errors { "onlyErrors" } else { "newestFirst" })),
    }
    ui.horizontal(|ui| {
        if (service.is_some() || errors) && look::small_button(ui, t("wholeLog")) {
            log_of(shell, None, false);
        }
        if !errors && look::small_button(ui, t("onlyErrors")) {
            log_of(shell, None, true);
        }
    });
    if found.is("limited") {
        look::note(ui, t("logLimited"));
    }
    let lines = found.list("lines");
    if lines.is_empty() {
        look::note(ui, t("logEmpty"));
        return;
    }
    let text: Vec<String> = lines
        .iter()
        .map(|line| {
            // The mark is there for those who do not see the color.
            let mark = if line.whole("level") <= 3 { "! " } else { "  " };
            let (at, from) = (when(line.whole("at")), line.text("from"));
            format!(
                "{mark}{at}  {from}: {}",
                line.text("text").replace('\n', " ")
            )
        })
        .collect();
    look::colored(ui, "log lines", &text.join("\n"), |line| {
        line.starts_with("! ").then_some(look::RED)
    });
}

fn updates(ui: &mut Ui, _: &mut Shell, found: &Value) {
    let packages = found.list("packages");
    let manager = found.text("manager");
    if packages.is_empty() {
        look::note(ui, &tf("noUpdates", &[&manager]));
    } else {
        look::note(ui, &tf("updateCount", &[&packages.len(), &manager]));
    }
    if found.is("restart") {
        look::wrong(ui, &tf("attentions.restart", &[]));
    }
    let lines: Vec<String> = packages
        .iter()
        .map(|p| {
            let part = |i: usize| p[i].as_str().unwrap_or_default();
            format!("{}  {}", part(0), part(1))
        })
        .collect();
    if !lines.is_empty() {
        look::pre(ui, "updates", &lines.join("\n"));
    }
}

fn ports(ui: &mut Ui, _: &mut Shell, found: &Value) {
    for port in found.list("ports") {
        let program = match port.text("program") {
            "" => t("unknownProgram"),
            program => program,
        };
        let left = format!("{} {} · {program}", port.text("kind"), port.whole("port"));
        row(
            ui,
            &left,
            t(if port.is("outside") {
                "outside"
            } else {
                "onlyHere"
            }),
        );
    }
}
