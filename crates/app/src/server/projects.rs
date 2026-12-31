//! Projects that several people and agents develop together.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use rust_glass::prelude::*;
use serde_json::{Value, json};

use crate::look;
use crate::shell::{Page, Shell, ask_server};
use crate::value::{Read, exact};
use crate::when::when;
use crate::words::{self, count, t, tf};

/// Name of the agent of the server, as the server writes it.
const SERVER_AGENT: &str = "Server agent";
const RULES: [&str; 3] = ["owner", "other", "check"];
const ROLES: [&str; 3] = ["member", "viewer", "none"];

#[derive(Default)]
pub struct State {
    list: Option<Arc<Value>>,
    /// The open project with everything in it.
    open: Option<Arc<Value>>,
    people: Option<Arc<Value>>,
    /// A project that another page leads to.
    pub wanted: Option<i64>,
    watching: bool,
    typed: Typed,
    /// Name and code of a person who was invited.
    invited: Option<(String, String)>,
    rules: Option<Rules>,
    /// Text of the changes that were opened; None while it is on its way.
    changes: HashMap<i64, Option<Arc<Value>>>,
}

#[derive(Default)]
struct Typed {
    work: String,
    decision: String,
    talk: String,
    person: String,
}

struct Rules {
    rule: usize,
    script: String,
    minutes: String,
    network: bool,
    reads: String,
}

fn is_owner(shell: &Shell) -> bool {
    shell.state.as_ref().is_some_and(|s| s["person"].is_null())
}

fn own_name(shell: &Shell) -> String {
    let state = shell.state.as_ref();
    state
        .map(|s| s.text("person").to_string())
        .unwrap_or_default()
}

/// Who did something, for the one who looks.
fn who_is(shell: &Shell, name: &str) -> String {
    match name {
        SERVER_AGENT => t("serverAgent").into(),
        name if name == own_name(shell) => t("you").into(),
        "" => t("theOwner").into(),
        name => name.into(),
    }
}

/// Read the list and one project: the given one, the open one or the first.
pub fn load(shell: &mut Shell, id: Option<i64>) {
    read(shell, id, Duration::ZERO);
    if !std::mem::replace(&mut shell.there.projects.watching, true) {
        watch(shell);
    }
}

fn read(shell: &mut Shell, id: Option<i64>, wait: Duration) {
    let mine = &mut shell.there.projects;
    let open = mine.open.as_ref().map(|p| p["project"].whole("id"));
    let wanted = id.or(mine.wanted.take()).or(open);
    let owner = is_owner(shell);
    shell.with_server(
        move |client| {
            std::thread::sleep(wait);
            let get = |path: &str| ask_server(client, "GET", path, &Value::Null);
            let list = get("/api/projects")?;
            let projects = list.list("projects");
            let found = projects.iter().find(|p| Some(p.whole("id")) == wanted);
            let open = match found.or(projects.first()) {
                Some(p) => Some(get(&format!("/api/projects/{}", p.whole("id")))?),
                None => None,
            };
            let people = if owner {
                get("/api/people")?
            } else {
                json!({ "people": [] })
            };
            Ok((list, open, people))
        },
        |shell, found| {
            let watched = shell.there.projects.watching;
            match found {
                Ok((list, open, people)) => {
                    let mine = &mut shell.there.projects;
                    mine.list = Some(Arc::new(list));
                    mine.open = open.map(Arc::new);
                    mine.people = Some(Arc::new(people));
                }
                Err(why) if !watched || shell.there.projects.list.is_none() => {
                    shell.say(why.words());
                }
                Err(_) => {}
            }
        },
    );
}

/// Others work here at the same time.
fn watch(shell: &mut Shell) {
    const BUSY: Duration = Duration::from_secs(1);
    const QUIET: Duration = Duration::from_secs(8);
    let open = shell.there.projects.open.as_ref();
    let changes = open.map_or(&[][..], |p| p.list("changes"));
    let moves = changes
        .iter()
        .any(|c| matches!(c.text("state"), "queued" | "running"));
    let wait = if moves { BUSY } else { QUIET };
    shell.with_server(
        move |_| {
            std::thread::sleep(wait);
            Ok(())
        },
        |shell, _: Result<(), _>| {
            if shell.page == Page::Projects {
                read(shell, None, Duration::ZERO);
                watch(shell);
            } else {
                shell.there.projects.watching = false;
            }
        },
    );
}

/// Change something in the open project and show it.
fn step(shell: &mut Shell, method: &'static str, path: &str, body: Value) {
    let Some(open) = &shell.there.projects.open else {
        return;
    };
    let path = format!("/api/projects/{}{path}", open["project"].whole("id"));
    shell.call(method, path, body, |shell, _| {
        read(shell, None, Duration::ZERO)
    });
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    let Some(list) = shell.there.projects.list.clone() else {
        look::waits(ui);
        return;
    };
    let owner = is_owner(shell);
    let problem = list.text("problem");
    if !problem.is_empty() {
        look::panel(ui, |ui| {
            look::wrong(ui, &words::named("projectErrors", problem))
        });
    }
    let Some(open) = shell.there.projects.open.clone() else {
        look::section(ui, t("projects"), |ui| {
            ui.label(t(if owner { "projectsText" } else { "noSeat" }));
            if owner {
                ui.label(t("howToShare"));
                look::copy_box(ui, "cortex server project share");
            }
        });
        return;
    };
    head(ui, shell, &list, &open, owner);
    needs_you(ui, shell, &open);
    works(ui, shell, &open, owner);
    changes(ui, shell, &open);
    decisions(ui, shell, &open);
    talk(ui, shell, &open);
    if owner {
        people(ui, shell, &open);
        rules(ui, shell, &open);
    }
}

fn head(ui: &mut Ui, shell: &mut Shell, list: &Value, open: &Value, owner: bool) {
    let name = open["project"].text("name");
    let id = open["project"].whole("id");
    look::section(ui, name, |ui| {
        let projects = list.list("projects");
        if projects.len() > 1 {
            let names: Vec<&str> = projects.iter().map(|p| p.text("name")).collect();
            let mut chosen = projects
                .iter()
                .position(|p| p.whole("id") == id)
                .unwrap_or(0);
            if look::choose(ui, t("otherProject"), &mut chosen, &names) {
                let mine = &mut shell.there.projects;
                mine.typed = Typed::default();
                mine.invited = None;
                mine.rules = None;
                mine.changes.clear();
                read(shell, Some(projects[chosen].whole("id")), Duration::ZERO);
            }
        }
        let mut here = vec![t("theOwner").to_string()];
        here.extend(open.list("seats").iter().map(|seat| {
            let name = seat.text("name");
            if seat.text("role") == "viewer" {
                tf("looksOn", &[&name])
            } else {
                name.to_string()
            }
        }));
        ui.label(&tf("whoIsHere", &[&here.join(", ")]));
        if open.text("role") != "viewer" {
            ui.collapsing(t("howToWork"), |ui| {
                ui.label(t("howToGet"));
                look::copy_box(ui, &format!("cortex server project get \"{name}\""));
                ui.label(t("howToSend"));
                let example = t("exampleTitle");
                look::copy_box(ui, &format!("cortex server project send \"{example}\""));
            });
        }
        if owner {
            ui.collapsing(t("shareAnother"), |ui| {
                ui.label(t("howToShare"));
                look::copy_box(ui, "cortex server project share");
            });
        }
    });
}

fn needs_you(ui: &mut Ui, shell: &mut Shell, open: &Value) {
    let changes = open.list("changes").iter().filter(|c| c.is("mayAccept"));
    let decisions = open.list("decisions").iter();
    let decisions = decisions.filter(|d| d.is("mayAccept") && d.text("state") == "proposed");
    let (changes, decisions) = (changes.collect::<Vec<_>>(), decisions.collect::<Vec<_>>());
    if changes.is_empty() && decisions.is_empty() {
        return;
    }
    look::section(ui, t("needsYou"), |ui| {
        rows(ui, "change", &changes, |ui, c| {
            change_row(ui, shell, open, c)
        });
        rows(ui, "decision", &decisions, |ui, d| {
            decision_row(ui, shell, d)
        });
    });
}

/// Each row has a name of its own, so that what is open stays open when
/// something else comes in.
fn rows(ui: &mut Ui, kind: &str, list: &[&Value], mut f: impl FnMut(&mut Ui, &Value)) {
    for value in list {
        ui.separator();
        ui.scope_id(Id::new(kind).with(value.whole("id")), |ui| {
            ui.spacing = 6.0;
            f(ui, value);
        });
    }
}

fn change_state(shell: &Shell, open: &Value, change: &Value) -> String {
    let undone = change["undoneBy"].as_i64();
    let undoing = open
        .list("changes")
        .iter()
        .find(|c| Some(c.whole("id")) == undone);
    if undoing.is_some_and(|u| u.text("state") != "landed") {
        return t("isUndone").into();
    }
    let checked = change.is("checked");
    match change.text("state") {
        "landed" if undone.is_some() => t("wasUndone").into(),
        "landed" => t(if checked { "cameInChecked" } else { "cameIn" }).into(),
        "waiting" => t(if checked { "checkPassed" } else { "notChecked" }).into(),
        "failed" => {
            let why = words::find(&format!("changeFailed.{}", change.text("why")));
            why.unwrap_or_else(|| t("changeFailed.server_failed"))
                .into()
        }
        "refused" => {
            let by = tf("wasRefused", &[&who_is(shell, change.text("acceptedBy"))]);
            match change.text("why") {
                "" => by,
                why => format!("{by}: {why}"),
            }
        }
        "conflict" => tf("collided", &[&files(change)]),
        state => words::named("changeStates", state),
    }
}

fn files(change: &Value) -> String {
    let names = change.list("files").iter().map(|f| f.text("path"));
    names.collect::<Vec<_>>().join(", ")
}

fn change_row(ui: &mut Ui, shell: &mut Shell, open: &Value, change: &Value) {
    let id = change.whole("id");
    let state = change.text("state");
    let failed = matches!(state, "failed" | "conflict" | "refused");
    let title = change.text("title");
    let at = change["endedAt"].as_i64().unwrap_or(change.whole("at"));
    if change["undoes"].is_null() {
        look::strong(ui, title);
    } else {
        look::strong(ui, &tf("undoOf", &[&title]));
    }
    let who = who_is(shell, change.text("who"));
    look::small(ui, &format!("{who} · {}", when(at)));
    let text = change_state(shell, open, change);
    if failed {
        look::wrong(ui, &text);
        if !change.text("output").is_empty() {
            ui.collapsing(t("checkOutput"), |ui| {
                look::pre(ui, "output", &exact(change.text("output")));
            });
        }
    } else {
        ui.label(&text);
    }
    let files = change.list("files").len() as u64;
    if files > 0 {
        ui.collapsing(&count("whatChanged", files), |ui| {
            changed(ui, shell, open, id)
        });
    }
    let may_undo = state == "landed"
        && change["undoneBy"].is_null()
        && !change.is("isFirst")
        && open.text("role") != "viewer";
    ui.horizontal(|ui| {
        if change.is("mayAccept") {
            let path = format!("/changes/{id}/answer");
            if look::main_button(ui, t("accept")) {
                step(shell, "POST", &path, json!({ "accept": true, "why": "" }));
            }
            if look::small_button(ui, t("refuse")) {
                shell.prompt(t("whyRefused"), "", t("refuse"), move |shell, why| {
                    step(shell, "POST", &path, json!({ "accept": false, "why": why }));
                });
            }
        } else if change.is("mayWithdraw") && look::small_button(ui, t("takeBack")) {
            step(shell, "DELETE", &format!("/changes/{id}"), json!({}));
        }
        if may_undo && look::small_button(ui, t("undoChange")) {
            let question = tf("undoChangeSure", &[&title]);
            shell.confirm(question, t("undoChange"), move |shell| {
                step(shell, "POST", &format!("/changes/{id}/undo"), json!({}));
            });
        }
    });
}

/// Lines that came and went, told by a sign, too, not only by the color.
fn changed(ui: &mut Ui, shell: &mut Shell, open: &Value, id: i64) {
    let known = shell.there.projects.changes.get(&id).cloned();
    match known {
        Some(Some(text)) => {
            look::colored(ui, "diff", &exact(text.text("diff")), |line| {
                let about = ["+++", "---", "diff ", "index ", "@"];
                if about.iter().any(|a| line.starts_with(a)) {
                    Some(look::SKY)
                } else if line.starts_with('+') {
                    Some(look::GREEN)
                } else {
                    line.starts_with('-').then_some(look::RED)
                }
            });
            if text["whole"] == false {
                look::note(ui, t("changeCut"));
            }
        }
        Some(None) => {
            ui.spinner();
        }
        None => {
            shell.there.projects.changes.insert(id, None);
            let project = open["project"].whole("id");
            let path = format!("/api/projects/{project}/changes/{id}");
            shell.call_or("GET", path, Value::Null, move |shell, found| match found {
                Ok(found) => {
                    let known = &mut shell.there.projects.changes;
                    known.insert(id, Some(Arc::new(found)));
                }
                Err(why) => shell.say(why.words()),
            });
        }
    }
}

fn decision_row(ui: &mut Ui, shell: &mut Shell, decision: &Value) {
    look::strong(ui, decision.text("title"));
    let who = who_is(shell, decision.text("who"));
    look::small(ui, &tf("proposedBy", &[&who]));
    if !decision.text("text").is_empty() {
        ui.label(decision.text("text"));
    }
    let state = decision.text("state");
    let mut answer = None;
    ui.horizontal(|ui| {
        if state == "proposed" && decision.is("mayAccept") {
            if look::main_button(ui, t("accept")) {
                answer = Some("accepted");
            }
            if look::small_button(ui, t("refuse")) {
                answer = Some("refused");
            }
        }
        if state == "accepted" && is_owner(shell) && look::small_button(ui, t("noLonger")) {
            answer = Some("over");
        }
    });
    if let Some(answer) = answer {
        let path = format!("/decisions/{}", decision.whole("id"));
        step(shell, "POST", &path, json!({ "state": answer }));
    }
}

/// One line that is typed, and a button that sends it.
fn sender(ui: &mut Ui, title: &str, text: &mut String, button: &str) -> Option<String> {
    use rust_glass::input::Key;
    look::small(ui, title);
    let mut send = false;
    ui.horizontal(|ui| {
        let field = Fill::new().show(ui, |ui| {
            let width = ui.available_width();
            ui.add(TextEdit::new(text).width(width))
        });
        ui.ctx.access_label(field.id, title);
        send = field.focused && ui.ctx.input.key(Key::Enter);
        send |= look::small_button(ui, button);
    });
    let typed = text.trim().to_string();
    if !send || typed.is_empty() {
        return None;
    }
    text.clear();
    Some(typed)
}

fn works(ui: &mut Ui, shell: &mut Shell, open: &Value, owner: bool) {
    let in_state = |state| {
        open.list("works")
            .iter()
            .filter(move |w| w.text("state") == state)
    };
    let list: Vec<&Value> = in_state("doing").chain(in_state("open")).collect();
    let may = open.text("role") != "viewer";
    look::section(ui, t("works"), |ui| {
        if list.is_empty() {
            look::note(ui, t("noWorks"));
        }
        rows(ui, "work", &list, |ui, work| {
            work_row(ui, shell, work, may, owner)
        });
        if may {
            let typed = &mut shell.there.projects.typed.work;
            if let Some(title) = sender(ui, t("newWork"), typed, t("addWork")) {
                step(shell, "POST", "/works", json!({ "title": title }));
            }
        }
    });
}

fn work_row(ui: &mut Ui, shell: &mut Shell, work: &Value, may: bool, owner: bool) {
    let doing = work.text("state") == "doing";
    let mine = owner || work.text("who") == own_name(shell);
    let mut about = if doing {
        tf("isAtIt", &[&who_is(shell, work.text("who"))])
    } else {
        t("nobodyYet").to_string()
    };
    let paths: Vec<&str> = work
        .list("paths")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    if !paths.is_empty() {
        about = format!("{about} · {}", paths.join(", "));
    }
    look::strong(ui, work.text("title"));
    look::small(ui, &about);
    if !work.text("doneWhen").is_empty() {
        ui.label(&tf("doneWhen", &[&work.text("doneWhen")]));
    }
    if !work.text("note").is_empty() {
        ui.label(work.text("note"));
    }
    if !may {
        return;
    }
    let mut state = None;
    ui.horizontal(|ui| {
        if !doing {
            if look::small_button(ui, t("takeWork")) {
                state = Some("doing");
            }
            if look::danger_button(ui, t("remove")) {
                state = Some("dropped");
            }
        } else if mine {
            if look::small_button(ui, t("workDone")) {
                state = Some("done");
            }
            if look::small_button(ui, t("giveBack")) {
                state = Some("open");
            }
        }
    });
    if let Some(state) = state {
        let path = format!("/works/{}", work.whole("id"));
        step(shell, "POST", &path, json!({ "state": state }));
    }
}

fn changes(ui: &mut Ui, shell: &mut Shell, open: &Value) {
    const SHOWN: usize = 8;
    let moves = |c: &&Value| matches!(c.text("state"), "queued" | "running" | "waiting");
    let all = open.list("changes").iter();
    let (under_way, ended): (Vec<&Value>, Vec<&Value>) = all.partition(moves);
    let under_way: Vec<&Value> = under_way
        .into_iter()
        .filter(|c| !c.is("mayAccept"))
        .collect();
    look::section(ui, t("changes"), |ui| {
        rows(ui, "change", &under_way, |ui, c| {
            change_row(ui, shell, open, c)
        });
        if ended.is_empty() {
            look::note(ui, t("noChanges"));
        }
        let (new, old) = ended.split_at(ended.len().min(SHOWN));
        rows(ui, "change", new, |ui, c| change_row(ui, shell, open, c));
        if !old.is_empty() {
            ui.collapsing(t("older"), |ui| {
                rows(ui, "change", old, |ui, c| change_row(ui, shell, open, c));
            });
        }
    });
}

fn decisions(ui: &mut Ui, shell: &mut Shell, open: &Value) {
    let list = open.list("decisions").iter();
    let hold: Vec<&Value> = list
        .clone()
        .filter(|d| d.text("state") == "accepted")
        .collect();
    let wait: Vec<&Value> = list
        .filter(|d| d.text("state") == "proposed" && !d.is("mayAccept"))
        .collect();
    look::section(ui, t("decided"), |ui| {
        look::note(ui, t("decidedText"));
        rows(ui, "decision", &hold, |ui, d| decision_row(ui, shell, d));
        if !wait.is_empty() {
            ui.collapsing(&tf("stillProposed", &[&wait.len()]), |ui| {
                rows(ui, "decision", &wait, |ui, d| decision_row(ui, shell, d));
            });
        }
        if open.text("role") != "viewer" {
            let typed = &mut shell.there.projects.typed.decision;
            if let Some(title) = sender(ui, t("newDecision"), typed, t("propose")) {
                step(shell, "POST", "/decisions", json!({ "title": title }));
            }
        }
    });
}

fn talk(ui: &mut Ui, shell: &mut Shell, open: &Value) {
    const SHOWN: usize = 20;
    let all = open.list("talk");
    let last: Vec<&Value> = all.iter().skip(all.len().saturating_sub(SHOWN)).collect();
    look::section(ui, t("talk"), |ui| {
        for message in last {
            ui.separator();
            let who = who_is(shell, message.text("who"));
            look::small(ui, &format!("{who} · {}", when(message.whole("at"))));
            ui.label(message.text("text"));
        }
        let typed = &mut shell.there.projects.typed.talk;
        if let Some(text) = sender(ui, t("yourMessage"), typed, t("sayIt")) {
            step(shell, "POST", "/talk", json!({ "text": text }));
        }
    });
}

fn invite(shell: &mut Shell, path: String, name: String, body: Value) {
    shell.call("POST", path, body, move |shell, made| {
        let code = made.text("code").to_string();
        shell.there.projects.invited = Some((name, code));
        read(shell, None, Duration::ZERO);
    });
}

fn people(ui: &mut Ui, shell: &mut Shell, open: &Value) {
    let id = open["project"].whole("id");
    let all = shell.there.projects.people.clone();
    let all: Vec<&Value> = all
        .as_ref()
        .map_or(&[][..], |p| p.list("people"))
        .iter()
        .collect();
    look::section(ui, t("people"), |ui| {
        look::note(ui, t("peopleText"));
        if let Some((name, code)) = &shell.there.projects.invited {
            ui.label(&tf("inviteText", &[name]));
            look::copy_box(ui, &format!("cortex server connect {code}"));
        }
        rows(ui, "person", &all, |ui, person| {
            person_row(ui, shell, person, id)
        });
        let typed = &mut shell.there.projects.typed.person;
        if let Some(name) = sender(ui, t("personName"), typed, t("invite")) {
            let body = json!({ "name": name, "project": id, "role": "member" });
            invite(shell, "/api/people".into(), name, body);
        }
    });
}

fn person_row(ui: &mut Ui, shell: &mut Shell, person: &Value, project: i64) {
    let id = person.whole("id");
    let name = person.text("name").to_string();
    look::strong(ui, &name);
    let devices = &person["devices"];
    if devices.as_i64() == Some(0) || devices.as_array().is_some_and(Vec::is_empty) {
        look::small(ui, t("notJoined"));
    } else if let Some(at) = person["lastSeen"].as_i64() {
        look::small(ui, &tf("lastSeen", &[&when(at)]));
    }
    let seats = person.list("seats");
    let seat = seats.iter().find(|s| s.whole("project") == project);
    let role = seat.map_or("none", |s| s.text("role"));
    let mut chosen = ROLES.iter().position(|r| *r == role).unwrap_or(2);
    let names = ROLES.map(|r| words::find(&format!("roles.{r}")).unwrap_or(r));
    if look::choose(ui, t("roleIn"), &mut chosen, &names) {
        let body = json!({ "person": id, "role": ROLES[chosen] });
        step(shell, "POST", "/seats", body);
    }
    ui.horizontal(|ui| {
        if look::small_button(ui, t("newCode")) {
            invite(
                shell,
                format!("/api/people/{id}/code"),
                name.clone(),
                json!({}),
            );
        }
        if look::danger_button(ui, t("removePerson")) {
            let question = tf("removePersonSure", &[&name]);
            shell.confirm(question, t("removePerson"), move |shell| {
                let path = format!("/api/people/{id}");
                shell.call("DELETE", path, Value::Null, |shell, _| {
                    read(shell, None, Duration::ZERO);
                });
            });
        }
    });
}

impl Rules {
    fn of(project: &Value) -> Self {
        let check = &project["check"];
        let rule = RULES.iter().position(|r| *r == project.text("rule"));
        let reads: Vec<&str> = check
            .list("reads")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        Self {
            rule: rule.unwrap_or(0),
            script: check.text("script").to_string(),
            minutes: check.whole("minutes").to_string(),
            network: check.is("network"),
            reads: reads.join("\n"),
        }
    }

    fn body(&self) -> Value {
        let reads = self.reads.lines().map(str::trim).filter(|l| !l.is_empty());
        json!({
            "rule": RULES[self.rule],
            "check": {
                "script": self.script,
                "minutes": self.minutes.trim().parse().unwrap_or(10),
                "network": self.network,
                "reads": reads.collect::<Vec<_>>(),
            },
        })
    }
}

fn rules(ui: &mut Ui, shell: &mut Shell, open: &Value) {
    let project = &open["project"];
    let path = format!("/api/projects/{}", project.whole("id"));
    let form = shell
        .there
        .projects
        .rules
        .get_or_insert_with(|| Rules::of(project));
    let mut save = false;
    let mut delete = false;
    look::section(ui, t("rules"), |ui| {
        let names = RULES.map(|r| words::find(&format!("ruleNames.{r}")).unwrap_or(r));
        look::choose(ui, t("whoAccepts"), &mut form.rule, &names);
        look::area(ui, t("checkCommand"), &mut form.script, 2);
        look::note(ui, t("checkText"));
        ui.collapsing(t("checkMore"), |ui| {
            look::field(ui, t("checkMinutes"), &mut form.minutes, "10");
            ui.add(Toggle::new(&mut form.network).label(t("checkNetwork")));
            look::area(ui, t("checkReads"), &mut form.reads, 3);
        });
        ui.horizontal(|ui| {
            save = look::main_button(ui, t("save"));
            delete = look::danger_button(ui, t("deleteProject"));
        });
    });
    if save {
        let body = form.body();
        shell.call("POST", format!("{path}/rules"), body, |shell, done| {
            shell.there.projects.rules = None;
            let problem = !done.text("problem").is_empty();
            shell.say(t(if problem { "noShelter" } else { "saved" }));
            read(shell, None, Duration::ZERO);
        });
    }
    if delete {
        let question = tf("deleteProjectSure", &[&project.text("name")]);
        shell.prompt(question, "", t("deleteProject"), move |shell, name| {
            shell.call("DELETE", path, json!({ "name": name }), |shell, _| {
                shell.there.projects.open = None;
                shell.there.projects.rules = None;
                read(shell, None, Duration::ZERO);
            });
        });
    }
}
