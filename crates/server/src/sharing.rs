//! Requests about shared projects and the people in them. These are the only
//! ones that somebody else than the owner may send.

use anyhow::Result;
use http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::acts::new_id;
use crate::landing::New;
use crate::manage;
use crate::people::{Caller, INVITATION_LIFE, clean_name};
use crate::projects::{Check, Project, Role, may_accept, title_of};
use crate::repo::{self, MAX_BUNDLE, is_object};
use crate::web::{Answer, App, data, error};

const MAX_MINUTES: u64 = 240;
const MAX_SCRIPT: usize = 4_000;
const MAX_READS: usize = 20;

fn ok(value: Value) -> Result<Answer> {
    Ok(data(StatusCode::OK, &value))
}

fn missing() -> Result<Answer> {
    Ok(error(StatusCode::NOT_FOUND, "not_found"))
}

fn wrong(code: &str) -> Result<Answer> {
    Ok(error(StatusCode::BAD_REQUEST, code))
}

fn conflict(code: &str) -> Result<Answer> {
    Ok(error(StatusCode::CONFLICT, code))
}

fn not_yours() -> Result<Answer> {
    Ok(error(StatusCode::FORBIDDEN, "not_for_you"))
}

fn number(text: &str) -> i64 {
    text.parse().unwrap_or(-1)
}

/// None if the request is about something else.
pub fn api(
    app: &App,
    method: &Method,
    path: &str,
    caller: &Caller,
    input: &Value,
) -> Option<Result<Answer>> {
    let parts: Vec<&str> = path.split('/').skip(2).collect();
    match parts.as_slice() {
        ["people", ..] if caller.person.is_some() => Some(not_yours()),
        ["people", rest @ ..] => Some(people(app, method, rest, input)),
        ["projects"] => Some(all(app, method, caller, input)),
        ["projects", id, rest @ ..] => Some(one(app, method, number(id), rest, caller, input)),
        _ => None,
    }
}

/// What else the computer of another person needs: to say who it is, to sign in
/// its browser, and to send the pieces of a change.
pub fn others(
    app: &App,
    method: &Method,
    path: &str,
    query: &str,
    caller: &Caller,
    body: &[u8],
) -> Result<Answer> {
    let parts: Vec<&str> = path.split('/').skip(2).collect();
    match (method.as_str(), parts.as_slice()) {
        ("GET", ["state"]) => ok(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "api": cortex_link::client::API,
            "person": caller.name,
            "thisDevice": caller.device,
            "language": "",
        })),
        ("POST", ["link"]) => {
            let life = std::time::Duration::from_secs(10 * 60);
            ok(json!({ "link": app.store.new_link_for(caller.person, life)? }))
        }
        // The number of an upload is a secret that only its sender knows.
        ("GET" | "PUT" | "DELETE", ["files", "upload", _]) => {
            manage::api(app, method, path, query, caller.device, body).unwrap_or_else(missing)
        }
        _ => not_yours(),
    }
}

fn people(app: &App, method: &Method, rest: &[&str], input: &Value) -> Result<Answer> {
    let store = &app.store;
    let invite = |person: i64| -> Result<Answer> {
        let address = input["address"]
            .as_str()
            .map(str::trim)
            .filter(|a| !a.is_empty());
        if address.is_some_and(|a| !cortex_link::pair::is_host(a)) {
            return wrong("address");
        }
        let link = store.new_link_for(Some(person), INVITATION_LIFE)?;
        let code = app.network.code_with(address, link)?.to_string();
        ok(json!({ "id": person, "code": code }))
    };
    match (method.as_str(), rest) {
        ("GET", []) => ok(json!({ "people": store.people()? })),
        ("POST", []) => {
            let Some(name) = clean_name(input["name"].as_str().unwrap_or_default()) else {
                return wrong("name");
            };
            let project = input["project"].as_i64();
            if let Some(project) = project
                && store.project(project)?.is_none()
            {
                return missing();
            }
            let Some(person) = store.add_person(&name)? else {
                return conflict("name_taken");
            };
            if let Some(project) = project {
                store.set_seat(project, person, Some(role_in(input).unwrap_or("member")))?;
            }
            invite(person)
        }
        ("POST", [id, "code"]) if store.is_person(number(id))? => invite(number(id)),
        ("DELETE", [id]) => {
            if store.remove_person(number(id))? {
                ok(json!({}))
            } else {
                missing()
            }
        }
        _ => missing(),
    }
}

fn role_in(input: &Value) -> Option<&str> {
    let role = input["role"].as_str();
    role.filter(|r| matches!(*r, "member" | "viewer"))
}

fn all(app: &App, method: &Method, caller: &Caller, input: &Value) -> Result<Answer> {
    let store = &app.store;
    match method.as_str() {
        "GET" => {
            let mut list = Vec::new();
            for project in store.projects()? {
                let Some(role) = store.role(project.id, caller)? else {
                    continue;
                };
                let changes = store.changes(&project, role, caller, None)?;
                let works = store.works(project.id)?;
                list.push(json!({
                    "id": project.id,
                    "name": project.name,
                    "role": role.name(),
                    "waiting": changes.iter().filter(|c| c["mayAccept"] == true).count(),
                    "doing": works.iter().filter(|w| w["state"] == "doing").count(),
                }));
            }
            ok(json!({ "projects": list, "problem": repo::problem() }))
        }
        "POST" if caller.person.is_none() => {
            if let Some(problem) = repo::problem() {
                return wrong(problem);
            }
            let Some(name) = clean_name(input["name"].as_str().unwrap_or_default()) else {
                return wrong("name");
            };
            match store.add_project(&name)? {
                Some(id) => {
                    app.landing.repo(id)?;
                    ok(json!({ "id": id }))
                }
                None => conflict("name_taken"),
            }
        }
        "POST" => not_yours(),
        _ => missing(),
    }
}

fn one(
    app: &App,
    method: &Method,
    id: i64,
    rest: &[&str],
    caller: &Caller,
    input: &Value,
) -> Result<Answer> {
    let store = &app.store;
    // Whoever has no place in it does not learn that it is there.
    let (Some(project), Some(role)) = (store.project(id)?, store.role(id, caller)?) else {
        return missing();
    };
    let text = |name: &str| input[name].as_str().unwrap_or_default();
    match (method.as_str(), rest) {
        ("GET", []) => return ok(app.landing.tell(&project, role, caller)?),
        ("POST", ["copy"]) => return copy(app, &project, caller, input),
        ("GET", ["changes", change]) => {
            let found = store.changes(&project, role, caller, Some(number(change)))?;
            let Some(mut found) = found.into_iter().next() else {
                return missing();
            };
            if let Some((diff, is_whole)) = app.landing.change_text(id, number(change))? {
                found["diff"] = json!(diff);
                found["whole"] = json!(is_whole);
            }
            return ok(found);
        }
        ("GET", _) => return missing(),
        // Who only looks can still say something.
        ("POST", ["talk"]) => {
            return match store.say(id, &caller.name, text("about"), text("text"))? {
                true => ok(json!({})),
                false => wrong("empty"),
            };
        }
        _ if role == Role::Viewer => return not_yours(),
        _ => {}
    }
    match (method.as_str(), rest) {
        ("POST", ["works"]) => match store.add_work(id, input)? {
            Some(work) => ok(json!({ "id": work })),
            None => wrong("empty"),
        },
        ("POST", ["works", work]) => match store.change_work(id, number(work), caller, input)? {
            Ok(overlaps) => ok(json!({ "overlaps": overlaps })),
            Err("not_found") => missing(),
            Err(code) => conflict(code),
        },
        ("POST", ["decisions"]) => match store.propose(id, caller, input)? {
            Some(decision) => {
                let title = title_of(text("title")).unwrap_or_default();
                store.notice("decision_proposed", &title, Some(id))?;
                ok(json!({ "id": decision }))
            }
            None => wrong("empty"),
        },
        ("POST", ["decisions", decision]) => {
            let decision = number(decision);
            let all = store.decisions(&project, role, caller)?;
            let Some(found) = all.iter().find(|d| d["id"] == decision) else {
                return missing();
            };
            let state = text("state");
            let may = match state {
                "accepted" | "refused" => found["mayAccept"] == true,
                "over" => role == Role::Owner,
                _ => return wrong("not_understood"),
            };
            if !may {
                return Ok(error(StatusCode::FORBIDDEN, "not_own"));
            }
            match store.decide_on(id, decision, state, &caller.name)? {
                true => ok(json!({})),
                false => conflict("not_open"),
            }
        }
        ("POST", ["upload"]) => upload(app, input),
        ("POST", ["changes"]) => change(app, &project, role, caller, input),
        ("POST", ["changes", change, "answer"]) => {
            let change = number(change);
            let found = store.changes(&project, role, caller, Some(change))?;
            let Some(found) = found.first() else {
                return missing();
            };
            if found["state"] != "waiting" {
                return conflict("not_open");
            }
            if found["mayAccept"] != true {
                return Ok(error(StatusCode::FORBIDDEN, "not_own"));
            }
            let accept = input["accept"] == true;
            let why = title_of(text("why")).unwrap_or_default();
            match app.landing.answer(change, accept, &caller.name, &why)? {
                true => ok(json!({})),
                false => conflict("not_open"),
            }
        }
        ("POST", ["changes", change, "undo"]) => undo(app, &project, role, caller, number(change)),
        ("DELETE", ["changes", change]) => {
            let change = number(change);
            let found = store.changes(&project, role, caller, Some(change))?;
            match found.first() {
                None => missing(),
                Some(c) if c["mayWithdraw"] != true => not_yours(),
                Some(_) if app.landing.withdraw(change)? => ok(json!({})),
                Some(_) => conflict("not_open"),
            }
        }
        _ if role != Role::Owner => not_yours(),
        ("POST", ["rules"]) => rules(app, &project, input),
        ("POST", ["seats"]) => {
            let person = input["person"].as_i64().unwrap_or(-1);
            if !store.is_person(person)? {
                return missing();
            }
            store.set_seat(id, person, role_in(input))?;
            ok(json!({}))
        }
        ("DELETE", []) => {
            // Its name again: this cannot be undone.
            if text("name") != project.name {
                return wrong("name");
            }
            app.landing.remove_project(id)?;
            ok(json!({}))
        }
        _ => missing(),
    }
}

/// A bundle of what the caller does not have yet.
fn copy(app: &App, project: &Project, caller: &Caller, input: &Value) -> Result<Answer> {
    let repo = app.landing.repo(project.id)?;
    let Some(tip) = repo.tip() else {
        return conflict("empty_project");
    };
    let have = input["have"].as_array().into_iter().flatten().take(50);
    let have: Vec<String> = have
        .filter_map(Value::as_str)
        .filter(|h| is_object(h))
        .map(str::to_string)
        .collect();
    app.landing.tidy_exchange()?;
    let path = app.landing.exchange()?.join(format!("out-{}", new_id()?));
    let ticket = match repo.bundle(&tip, &have, &path)? {
        true => Some(app.tickets.give(path, caller.device)?),
        false => None,
    };
    ok(json!({ "tip": tip, "ticket": ticket }))
}

fn upload(app: &App, input: &Value) -> Result<Answer> {
    let size = input["size"].as_u64().unwrap_or(0);
    if size == 0 || size > MAX_BUNDLE {
        return wrong("too_large");
    }
    let name = format!("in-{}", new_id()?);
    let folder = app.landing.exchange()?;
    match app
        .store
        .begin_upload(&app.files, &folder, &name, size, false)
    {
        Ok(begun) => {
            let mut begun = json!(begun);
            begun["name"] = json!(name);
            ok(begun)
        }
        Err(why) => Ok(error(StatusCode::INSUFFICIENT_STORAGE, why.code())),
    }
}

fn change(
    app: &App,
    project: &Project,
    role: Role,
    caller: &Caller,
    input: &Value,
) -> Result<Answer> {
    let Some(title) = title_of(input["title"].as_str().unwrap_or_default()) else {
        return wrong("empty");
    };
    let name = input["bundle"].as_str().unwrap_or_default();
    let code = name.strip_prefix("in-").unwrap_or_default();
    let path = app.landing.exchange()?.join(name);
    if !cortex_privd::run::is_id(code) || !path.is_file() {
        return missing();
    }
    let repo = app.landing.repo(project.id)?;
    let is_first = repo.tip().is_none();
    let taken = match is_first && role != Role::Owner {
        true => Err("empty_project"),
        false => repo
            .take(&path, role != Role::Owner)?
            .map_err(|bad| bad.code()),
    };
    let _ = std::fs::remove_file(&path);
    let head = match taken {
        Ok(head) => head,
        Err(code) => return wrong(code),
    };
    if repo.is_part_of_main(&head) {
        return conflict("nothing_new");
    }
    let new = New {
        project: project.id,
        caller,
        title: &title,
        work: input["work"].as_i64(),
        head: &head,
        undoes: None,
        // The project begins with it.
        accepted_by: is_first.then_some(""),
    };
    enter(app, &new, |id| repo.keep(id, &head))
}

fn enter(app: &App, new: &New, keep: impl Fn(i64) -> Result<()>) -> Result<Answer> {
    match app.store.add_change(new)? {
        Ok(id) => {
            keep(id)?;
            app.landing.go_on();
            ok(json!({ "id": id }))
        }
        Err(code) => Ok(error(StatusCode::TOO_MANY_REQUESTS, code)),
    }
}

/// Back to what was accepted before, so whoever may accept needs nobody else.
fn undo(app: &App, project: &Project, role: Role, caller: &Caller, id: i64) -> Result<Answer> {
    let found = app.store.changes(project, role, caller, Some(id))?;
    let Some(found) = found.first() else {
        return missing();
    };
    let landed = found["landed"].as_str().unwrap_or_default();
    if found["state"] != "landed" || !found["undoneBy"].is_null() {
        return conflict("not_open");
    }
    if !app.landing.repo(project.id)?.has_parent(landed) {
        return conflict("is_first");
    }
    let alone = may_accept(&project.rule, role, caller, Some(-1), -1) || project.rule == "check";
    let new = New {
        project: project.id,
        caller,
        title: found["title"].as_str().unwrap_or_default(),
        work: None,
        head: landed,
        undoes: Some(id),
        accepted_by: alone.then_some(&caller.name),
    };
    enter(app, &new, |_| Ok(()))
}

fn rules(app: &App, project: &Project, input: &Value) -> Result<Answer> {
    let rule = input["rule"].as_str().unwrap_or(&project.rule);
    let given = &input["check"];
    let old = &project.check;
    let reads = match given["reads"].as_array() {
        Some(list) => list
            .iter()
            .filter_map(|p| p.as_str())
            .map(str::to_string)
            .collect(),
        None => old.reads.clone(),
    };
    let check = Check {
        script: given["script"]
            .as_str()
            .unwrap_or(&old.script)
            .trim()
            .to_string(),
        minutes: given["minutes"]
            .as_u64()
            .unwrap_or(old.minutes)
            .clamp(1, MAX_MINUTES),
        network: given["network"].as_bool().unwrap_or(old.network),
        reads,
    };
    if !matches!(rule, "owner" | "other" | "check") {
        return wrong("not_understood");
    }
    if rule == "check" && check.script.is_empty() {
        return wrong("needs_check");
    }
    if check.script.len() > MAX_SCRIPT || check.reads.len() > MAX_READS {
        return wrong("too_large");
    }
    for path in &check.reads {
        let there = std::path::Path::new(path);
        // The shelter names it to systemd, which has signs of its own.
        let plain = !path.contains(['"', '\\', ':', '\n']);
        if !plain || !there.is_absolute() || app.files.real(there).is_err() {
            return Ok(data(
                StatusCode::BAD_REQUEST,
                &json!({ "error": "no_folder", "detail": path }),
            ));
        }
    }
    let has_check = !check.script.is_empty();
    app.store.set_rules(project.id, rule, &check)?;
    app.landing.go_on();
    let problem = if has_check {
        app.landing.shelter().err()
    } else {
        None
    };
    ok(json!({ "problem": problem }))
}
