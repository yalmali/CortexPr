//! Requests about news, the calendar, jobs and notices.

use anyhow::Result;
use http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::calendar::{self, Event};
use crate::jobs::Plan;
use crate::mail::{Sent, Written};
use crate::sources::{Change, From, NotAdded, said};
use crate::tools::{self, NewConnection, Use};
use crate::web::{Answer, App, data, error, refusal};

fn ok(value: Value) -> Result<Answer> {
    Ok(data(StatusCode::OK, &value))
}

fn missing() -> Result<Answer> {
    Ok(error(StatusCode::NOT_FOUND, "not_found"))
}

fn wrong(code: &str) -> Result<Answer> {
    Ok(error(StatusCode::BAD_REQUEST, code))
}

fn done(is_done: bool) -> Result<Answer> {
    if is_done { ok(json!({})) } else { missing() }
}

/// None if the request is about something else.
pub fn api(app: &App, method: &Method, path: &str, input: &Value) -> Option<Result<Answer>> {
    let parts: Vec<&str> = path.split('/').skip(2).collect();
    let (what, rest) = parts.split_first()?;
    match *what {
        "notices" => Some(notices(app, method, rest, input)),
        "sources" => Some(sources(app, method, rest, input)),
        "items" => Some(items(app, method, rest, input)),
        "mail" => Some(mail(app, method, rest, input)),
        "connections" => Some(connections(app, method, rest, input)),
        "skills" => Some(skills(app, method, rest, input)),
        "packs" => Some(packs(app, method, rest, input)),
        "medical" => Some(health(app, method, rest, input)),
        "drafts" => Some(drafts(app, method, rest, input)),
        "events" => Some(events(app, method, rest, input)),
        "jobs" => Some(jobs(app, method, rest, input)),
        "language" if method == Method::POST => Some(
            app.store
                .set_language(input["language"].as_str().unwrap_or_default())
                .and_then(|()| ok(json!({}))),
        ),
        _ => None,
    }
}

fn number(text: &str) -> i64 {
    text.parse().unwrap_or(-1)
}

fn notices(app: &App, method: &Method, rest: &[&str], input: &Value) -> Result<Answer> {
    let store = &app.store;
    match (method.as_str(), rest) {
        ("GET", []) => {
            let (address, problem) = store.notice_address()?;
            ok(json!({
                "notices": store.notices()?, "address": address, "problem": problem,
            }))
        }
        ("POST", ["seen"]) => {
            store.see_notices(input["last"].as_i64().unwrap_or(0))?;
            ok(json!({}))
        }
        ("POST", ["address"]) => {
            let address = input["address"].as_str().unwrap_or_default();
            match store.set_notice_address(address)? {
                Ok(()) => ok(json!({})),
                Err(e) => Ok(unreachable(&said(&e))),
            }
        }
        _ => missing(),
    }
}

fn unreachable(why: &str) -> Answer {
    let value = json!({ "error": "unreachable", "detail": why });
    data(StatusCode::BAD_REQUEST, &value)
}

fn added(added: std::result::Result<i64, NotAdded>) -> Result<Answer> {
    match added {
        Ok(id) => ok(json!({ "id": id })),
        Err(NotAdded::NoFeed) => wrong("no_feed"),
        Err(NotAdded::Exists) => Ok(error(StatusCode::CONFLICT, "exists_already")),
        Err(NotAdded::TooMany) => wrong("too_many_sources"),
        Err(NotAdded::Unreachable(why)) if why.starts_with("mail_") => wrong(&why),
        Err(NotAdded::Unreachable(why)) => Ok(unreachable(&why)),
    }
}

/// Mailboxes. A password goes in here and never out again.
fn mail(app: &App, method: &Method, rest: &[&str], input: &Value) -> Result<Answer> {
    let store = &app.store;
    let text = |name: &str| input[name].as_str().unwrap_or_default().trim();
    match (method.as_str(), rest) {
        ("GET", []) => {
            let mut sources = store.sources()?;
            sources.retain(|s| s.kind == "mail");
            ok(json!({ "mailboxes": sources, "drafts": store.drafts()? }))
        }
        ("POST", []) => added(store.add_mailbox(
            text("address"),
            text("password"),
            [text("imap"), text("smtp"), text("user")],
            input["reads"] == true,
        )?),
        ("POST", [id, "password"]) => {
            match store.set_mail_password(number(id), text("password"))? {
                Some(Ok(())) => ok(json!({})),
                Some(Err(why)) => added(Err(NotAdded::Unreachable(why))),
                None => missing(),
            }
        }
        _ => missing(),
    }
}

/// Programs with tools. Secrets go in here and never out again.
fn connections(app: &App, method: &Method, rest: &[&str], input: &Value) -> Result<Answer> {
    let (store, acts) = (&app.store, &app.chats.acts);
    let text = |name: &str| input[name].as_str().unwrap_or_default().trim().to_string();
    let told = |id: i64| match store.connection(id)? {
        Some(connection) => ok(json!(connection)),
        None => missing(),
    };
    let add = |new: &NewConnection| match store.add_connection(new)? {
        Ok(id) => {
            acts.check_connection(id)?;
            Ok(Ok(id))
        }
        Err(why) => anyhow::Ok(Err(why)),
    };
    match (method.as_str(), rest) {
        ("GET", []) => ok(json!({ "connections": store.connections()? })),
        ("POST", []) => {
            let secrets = input["secrets"].as_object().into_iter().flatten();
            let secrets = secrets.map(|(n, v)| (n.clone(), v.as_str().unwrap_or("").to_string()));
            let folders = input["folders"].as_array().into_iter().flatten();
            let new = NewConnection {
                name: text("name"),
                command: text("command"),
                url: text("url"),
                secrets: secrets.collect(),
                network: input["network"] != false,
                folders: folders
                    .filter_map(|f| f.as_str().map(str::to_string))
                    .collect(),
            };
            match add(&new)? {
                Ok(id) => told(id),
                Err("exists_already") => Ok(error(StatusCode::CONFLICT, "exists_already")),
                Err(why) => wrong(why),
            }
        }
        ("POST", ["list"]) => {
            let Some(all) = tools::read_list(&text("text")) else {
                return wrong("tools_list");
            };
            let (mut added, mut refused) = (Vec::new(), Vec::new());
            for new in all {
                match add(&new)? {
                    Ok(_) => added.push(new.name),
                    Err(why) => refused.push(json!({ "name": new.name, "error": why })),
                }
            }
            ok(json!({ "added": added, "refused": refused }))
        }
        ("GET", [id]) => told(number(id)),
        ("POST", [id]) => done(acts.change_connection(number(id), input)?),
        ("POST", [id, "check"]) => {
            acts.check_connection(number(id))?;
            told(number(id))
        }
        ("POST", [id, "secret"]) => {
            done(acts.set_connection_secret(number(id), &text("name"), &text("secret"))?)
        }
        ("POST", [id, "tools"]) => {
            let Ok(how) = serde_json::from_value::<Use>(input["use"].clone()) else {
                return wrong("not_understood");
            };
            done(store.decide_tool(number(id), &text("tool"), how)?)
        }
        ("DELETE", [id]) => done(acts.remove_connection(number(id))?),
        _ => missing(),
    }
}

fn skills(app: &App, method: &Method, rest: &[&str], input: &Value) -> Result<Answer> {
    let store = &app.store;
    match (method.as_str(), rest) {
        ("GET", []) => ok(json!({ "skills": store.skills()? })),
        ("POST", []) => {
            let names = input["names"].as_array().map(|names| {
                let names = names.iter().filter_map(|n| n.as_str());
                names.map(str::to_string).collect::<Vec<_>>()
            });
            let place = input["place"].as_str().unwrap_or_default().trim();
            match app.chats.acts.add_skills(place, names.as_deref()) {
                Ok((added, found)) => ok(json!({ "added": added, "found": found })),
                Err(e) => Ok(unreachable(&format!("{e:#}"))),
            }
        }
        ("GET", [id]) => match store.read_skill(number(id))? {
            Some(skill) => ok(skill),
            None => missing(),
        },
        ("POST", [id]) => {
            let accept = input["accept"] == true;
            done(store.change_skill(number(id), input["on"].as_bool(), accept)?)
        }
        ("DELETE", [id]) => done(store.remove_skill(number(id))?),
        _ => missing(),
    }
}

/// Features of others. The first request only shows what is in one; the second
/// names what was seen.
fn packs(app: &App, method: &Method, rest: &[&str], input: &Value) -> Result<Answer> {
    let acts = &app.chats.acts;
    let place = input["place"].as_str().unwrap_or_default().trim();
    let said = |done: Result<Value>| match done {
        Ok(value) => ok(value),
        Err(e) => Ok(unreachable(&format!("{e:#}"))),
    };
    match (method.as_str(), rest) {
        ("GET", []) => ok(json!({ "packs": app.store.packs()? })),
        ("POST", []) => said(match input["mark"].as_str() {
            Some(mark) => acts.add_pack(place, mark).map(|id| json!({ "id": id })),
            None => acts.show_pack(place).map(|shown| json!(shown)),
        }),
        ("POST", [id, "screens", screen]) => {
            let screen = screen.parse().unwrap_or(usize::MAX);
            match acts.show_screen(number(id), screen, &input["input"]) {
                Ok(None) => missing(),
                Ok(Some(shown)) => ok(shown),
                Err(e) => Ok(unreachable(&format!("{e:#}"))),
            }
        }
        ("DELETE", [id]) => done(acts.remove_pack(number(id))?),
        _ => missing(),
    }
}

/// The health data of the owner. A token goes in here and never out again.
fn health(app: &App, method: &Method, rest: &[&str], input: &Value) -> Result<Answer> {
    let acts = &app.chats.acts;
    let text = |name: &str| input[name].as_str().unwrap_or_default().trim();
    let begun = |begun: Result<bool>| match begun {
        Ok(true) => ok(json!({})),
        Ok(false) => wrong("health_busy"),
        Err(e) => Ok(unreachable(&format!("{e:#}"))),
    };
    match (method.as_str(), rest) {
        ("GET", []) => ok(json!({
            "sources": acts.health.sources()?, "open": acts.health_is_open()?,
        })),
        ("GET", ["measures"]) => ok(json!({ "measures": acts.health.measures()? })),
        ("POST", ["records"]) => {
            let skip = input["skip"].as_i64().unwrap_or(0);
            let records = acts.health.records(text("search"), text("kind"), skip)?;
            ok(json!({ "records": records }))
        }
        ("POST", ["series"]) => {
            let points = acts.health.series(text("title"), text("unit"), 1000)?;
            ok(json!({ "points": points }))
        }
        ("POST", ["open"]) => {
            acts.open_health(input["open"] == true)?;
            ok(json!({}))
        }
        ("POST", ["file"]) => begun(acts.read_health_file(text("path"))),
        ("POST", ["server"]) => begun(acts.read_health_server(
            text("name"),
            text("address"),
            text("token"),
            text("patient"),
        )),
        ("POST", ["sources", id]) => begun(acts.read_health_again(number(id))),
        ("DELETE", ["sources", id]) => done(acts.health.remove(number(id))?),
        _ => missing(),
    }
}

/// What the owner sends; the agent has no way to these requests.
fn drafts(app: &App, method: &Method, rest: &[&str], input: &Value) -> Result<Answer> {
    let store = &app.store;
    let text = |name: &str| input[name].as_str().unwrap_or_default();
    match (method.as_str(), rest) {
        ("POST", []) => {
            let new = Written {
                source: input["source"].as_i64().unwrap_or(-1),
                to: text("to"),
                cc: text("cc"),
                subject: text("subject"),
                text: text("text"),
                answers: input["answers"].as_i64(),
            };
            match store.put_draft(input["id"].as_i64(), &new, false)? {
                Ok(id) => ok(json!({ "id": id })),
                Err("not_found") => missing(),
                Err(why) => wrong(why),
            }
        }
        ("GET", [id]) => match store.draft(number(id))? {
            Some(draft) => ok(json!(draft)),
            None => missing(),
        },
        ("POST", [id, "send"]) => match store.send_draft(number(id), input["again"] == true)? {
            Sent::Yes => ok(json!({})),
            Sent::Missing => missing(),
            Sent::Unknown => wrong("mail_unknown"),
            Sent::No(why) => added(Err(NotAdded::Unreachable(why))),
        },
        ("DELETE", [id]) => done(store.remove_draft(number(id))?),
        _ => missing(),
    }
}

fn sources(app: &App, method: &Method, rest: &[&str], input: &Value) -> Result<Answer> {
    let store = &app.store;
    let text = |name: &str| input[name].as_str().unwrap_or_default().trim();
    match (method.as_str(), rest) {
        ("GET", []) => {
            let (interests, most) = store.reading()?;
            let mut sources = store.sources()?;
            // Mailboxes have a page of their own.
            sources.retain(|s| s.kind != "mail");
            ok(json!({
                "sources": sources, "interests": interests, "most": most,
            }))
        }
        ("POST", []) => added(store.add_source(text("address"), input["reads"] == true, false)?),
        ("POST", ["reading"]) => {
            let most = input["most"].as_i64().unwrap_or(0);
            store.set_reading(text("interests"), most)?;
            ok(json!({}))
        }
        ("GET", ["opml"]) => ok(json!({ "text": store.export_sources()? })),
        ("POST", ["opml"]) => match store.import_sources(text("text"), input["reads"] == true)? {
            Some((added, known)) => ok(json!({ "added": added, "known": known })),
            None => wrong("no_list"),
        },
        ("POST", [id]) => {
            let change = Change {
                title: input["title"].as_str().map(str::to_string),
                every: input["every"].as_i64(),
                reads: input["reads"].as_bool(),
                on: input["on"].as_bool(),
            };
            done(store.change_source(number(id), &change)?)
        }
        ("POST", [id, "check"]) => {
            let id = number(id);
            store.check_source(id)?;
            match store.source(id)? {
                Some(source) => ok(json!(source)),
                None => missing(),
            }
        }
        ("DELETE", [id]) => done(store.remove_source(number(id))?),
        _ => missing(),
    }
}

fn items(app: &App, method: &Method, rest: &[&str], input: &Value) -> Result<Answer> {
    let store = &app.store;
    let from = match (input["source"].as_i64(), input["kind"].as_str()) {
        (Some(id), _) => From::Source(id),
        (None, Some("mail")) => From::Mail,
        (None, _) => From::Feeds,
    };
    match (method.as_str(), rest) {
        ("POST", []) => {
            let words = input["search"].as_str().unwrap_or_default();
            let before = input["before"].as_i64().unwrap_or(i64::MAX);
            ok(json!({ "items": store.items(from, words, before)? }))
        }
        ("POST", ["seen"]) => {
            store.mark_all_seen(from)?;
            ok(json!({}))
        }
        ("GET", [id]) => match store.item(number(id))? {
            Some(item) => {
                store.mark_seen(item.id)?;
                ok(json!(item))
            }
            None => missing(),
        },
        ("POST", [id, "read"]) => done(store.read_again(number(id))?),
        _ => missing(),
    }
}

fn events(app: &App, method: &Method, rest: &[&str], input: &Value) -> Result<Answer> {
    let store = &app.store;
    match (method.as_str(), rest) {
        ("POST", ["between"]) => {
            let time = |name: &str| input[name].as_i64().unwrap_or(0);
            ok(json!({
                "events": store.agenda(time("from"), time("to"))?,
                "zone": calendar::own_zone(),
            }))
        }
        ("GET", ["ics"]) => ok(json!({ "text": store.export_events()? })),
        ("GET", [id]) => match store.event(number(id))? {
            Some(event) => ok(json!(event)),
            None => missing(),
        },
        ("POST", []) => {
            let Ok(event) = serde_json::from_value::<Event>(input.clone()) else {
                return wrong("no_event");
            };
            match store.put_event(event)? {
                Some(id) => ok(json!({ "id": id })),
                None => wrong("no_event"),
            }
        }
        ("POST", [id, "skip"]) => match input["time"].as_str() {
            Some(time) if !time.is_empty() => done(store.remove_event(number(id), time)?),
            _ => wrong("not_understood"),
        },
        ("DELETE", [id]) => done(store.remove_event(number(id), "")?),
        _ => missing(),
    }
}

fn jobs(app: &App, method: &Method, rest: &[&str], input: &Value) -> Result<Answer> {
    let store = &app.store;
    let text = |name: &str| input[name].as_str().unwrap_or_default();
    match (method.as_str(), rest) {
        ("GET", []) => ok(json!({ "jobs": store.jobs()?, "zone": calendar::own_zone() })),
        ("POST", []) => {
            let Ok(plan) = serde_json::from_value::<Plan>(input["plan"].clone()) else {
                return wrong("no_job");
            };
            let id = input["id"].as_i64();
            match store.put_job(id, text("title"), text("text"), &plan, false)? {
                Some(id) => ok(json!({ "id": id })),
                None => wrong("no_job"),
            }
        }
        ("POST", [id, "on"]) => {
            let Some(on) = input["on"].as_bool() else {
                return wrong("not_understood");
            };
            if store.switch_job(number(id), on)? {
                ok(json!({}))
            } else {
                wrong("no_job")
            }
        }
        ("POST", [id, "now"]) => match app.chats.do_now(number(id))? {
            Some(Ok(chat)) => ok(json!({ "chat": chat })),
            Some(Err(why)) => Ok(refusal(&why)),
            None => missing(),
        },
        ("DELETE", [id]) => done(store.remove_job(number(id))?),
        _ => missing(),
    }
}
