//! Requests about the files and the state of the machine.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use http::header::{self, HeaderMap, HeaderValue};
use http::{Method, StatusCode};
use percent_encoding::percent_decode_str;
use serde::Serialize;
use serde_json::{Value, json};

use crate::files::{self, FileError, Order, decode, encode};
use crate::http1::Body;
use crate::machine;
use crate::transfer::{from_byte, part, version, zip};
use crate::web::{Answer, App, data, error, reply};

/// Pictures that the page shows. No SVG: it can contain scripts.
const PICTURES: [(&str, &str); 6] = [
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("avif", "image/avif"),
];

fn refused(why: FileError) -> Answer {
    let status = match why {
        FileError::NotFound => StatusCode::NOT_FOUND,
        FileError::NoAccess | FileError::NotAllowed => StatusCode::FORBIDDEN,
        FileError::Exists | FileError::Busy => StatusCode::CONFLICT,
        FileError::DiskFull => StatusCode::INSUFFICIENT_STORAGE,
        FileError::Failed => StatusCode::INTERNAL_SERVER_ERROR,
        FileError::OtherDisk | FileError::WrongKind | FileError::NoTrash => StatusCode::BAD_REQUEST,
    };
    error(status, why.code())
}

fn said(result: files::Result<impl Serialize>) -> Result<Answer> {
    Ok(match result {
        Ok(value) => data(StatusCode::OK, &serde_json::to_value(value)?),
        Err(why) => refused(why),
    })
}

/// One value of the part after `?`.
fn asked<'a>(query: &'a str, name: &str) -> &'a str {
    let pairs = query.split('&').filter_map(|p| p.split_once('='));
    pairs
        .into_iter()
        .find(|(n, _)| *n == name)
        .map_or("", |p| p.1)
}

/// None if the request is about something else.
pub fn api(
    app: &App,
    method: &Method,
    path: &str,
    query: &str,
    device: i64,
    body: &[u8],
) -> Option<Result<Answer>> {
    let parts: Vec<&str> = path.split('/').skip(2).collect();
    match parts.as_slice() {
        ["files", rest @ ..] => Some(files_api(app, method, rest, query, device, body)),
        ["machine", rest @ ..] if method == Method::GET => Some(machine_api(rest, query)),
        _ => None,
    }
}

fn machine_api(parts: &[&str], query: &str) -> Result<Answer> {
    let unknown = || error(StatusCode::NOT_FOUND, "not_found");
    let known = |value: Option<Value>| match value {
        Some(value) => data(StatusCode::OK, &value),
        None => error(StatusCode::NOT_FOUND, "no_tool"),
    };
    Ok(match parts {
        [] => known(Some(json!(machine::look()))),
        ["services"] => known(machine::services().map(|s| json!({ "services": s }))),
        ["ports"] => known(Some(json!({ "ports": machine::ports() }))),
        ["updates"] => known(machine::updates().map(|u| json!(u))),
        ["log"] => {
            let unit = percent_decode_str(asked(query, "service")).decode_utf8_lossy();
            if !unit.is_empty() && !machine::is_unit(&unit) {
                return Ok(unknown());
            }
            let own = asked(query, "own") == "true";
            let unit = (!unit.is_empty()).then_some((&*unit, own));
            known(machine::log(unit, asked(query, "errors") == "true").map(|l| json!(l)))
        }
        _ => unknown(),
    })
}

fn files_api(
    app: &App,
    method: &Method,
    parts: &[&str],
    query: &str,
    device: i64,
    body: &[u8],
) -> Result<Answer> {
    if let (&Method::PUT, ["upload", id]) = (method, parts) {
        let from = asked(query, "from").parse().unwrap_or(u64::MAX);
        return said(app.store.add_to_upload(id, from, body));
    }
    let input: Value = serde_json::from_slice(body).unwrap_or_default();
    let text = |name: &str| input[name].as_str().unwrap_or_default();
    let given = |name: &str| decode(text(name));
    let wanted = || decode(asked(query, "path"));
    let files = &app.files;
    let nothing = |()| json!({});
    let placed = |path: PathBuf| json!({ "path": encode(&path) });
    match (method.as_str(), parts) {
        ("GET", []) => {
            let start = || app.host.home().ok_or(FileError::NotFound);
            let path = match asked(query, "path") {
                "" => start(),
                path => decode(path),
            };
            let from = asked(query, "from").parse().unwrap_or(0);
            let order = Order {
                sort: asked(query, "sort"),
                turned: asked(query, "turned") == "true",
                dots: asked(query, "dots") == "true",
            };
            said(path.and_then(|p| files.list(&p, from, &order)))
        }
        ("GET", ["find"]) => {
            let name = percent_decode_str(asked(query, "name")).decode_utf8_lossy();
            let found = wanted().and_then(|p| files.find(&p, &name));
            said(found.map(|(entries, whole)| json!({ "entries": entries, "whole": whole })))
        }
        ("GET", ["search"]) => {
            let words = percent_decode_str(asked(query, "text")).decode_utf8_lossy();
            let found = wanted().and_then(|p| files.search(&p, &words));
            said(found.map(|(hits, whole)| json!({ "hits": hits, "whole": whole })))
        }
        ("GET", ["text"]) => {
            let text = wanted().and_then(|p| files.text(&p));
            said(text.map(|t| {
                let (text, whole) = t.unzip();
                json!({ "text": text, "whole": whole })
            }))
        }
        ("POST", ["folder"]) => {
            let made = given("folder").and_then(|f| files.new_folder(&f, text("name")));
            said(made.map(placed))
        }
        ("POST", ["rename"]) => {
            let from = given("path");
            // Without a folder it stays where it is.
            let folder = match input["folder"].as_str() {
                Some(folder) => decode(folder),
                None => from
                    .clone()
                    .map(|p| p.parent().map(PathBuf::from).unwrap_or(p)),
            };
            let moved = from.and_then(|p| files.rename(&p, &folder?, text("name")));
            said(moved.map(placed))
        }
        ("POST", ["copy"]) => {
            let paths = given("path").and_then(|p| Ok((p, given("folder")?)));
            let moves = input["move"] == true;
            let begun = paths.and_then(|(path, folder)| {
                app.copies.start(files, &path, &folder, text("name"), moves)
            });
            said(begun.map(|id| json!({ "id": id })))
        }
        ("GET", ["copies"]) => said(Ok(json!({ "copies": app.copies.list() }))),
        ("DELETE", ["copies", id]) => {
            app.copies.stop(id.parse().unwrap_or(0));
            said(Ok(json!({})))
        }
        ("POST", ["trash"]) => {
            let now = app.store.local_time()?;
            let thrown = given("path").and_then(|p| app.trash.throw(files, &p, &now));
            said(thrown.map(nothing))
        }
        ("GET", ["trash"]) => said(Ok(json!({ "things": app.trash.list() }))),
        ("POST", ["trash", "restore"]) => said(
            given("path")
                .and_then(|p| app.trash.restore(files, &p))
                .map(placed),
        ),
        ("POST", ["trash", "delete"]) => said(
            given("path")
                .and_then(|p| app.trash.delete(&p))
                .map(nothing),
        ),
        ("POST", ["delete"]) => said(given("path").and_then(|p| files.delete(&p)).map(nothing)),
        ("POST", ["download"]) => {
            let path = given("path").and_then(|p| files.real(&p));
            // Said now and not in the middle of a download.
            let path = path.and_then(|p| {
                if p.is_dir() {
                    Ok(p)
                } else {
                    files.open(&p).map(|_| p)
                }
            });
            Ok(match path {
                Ok(path) => {
                    let ticket = app.tickets.give(path, device)?;
                    data(StatusCode::OK, &json!({ "ticket": ticket }))
                }
                Err(why) => refused(why),
            })
        }
        ("POST", ["upload"]) => {
            let Some(size) = input["size"].as_u64() else {
                return Ok(error(StatusCode::BAD_REQUEST, "not_understood"));
            };
            let replace = input["replace"].as_bool() == Some(true);
            let name = text("name");
            said(
                given("folder")
                    .and_then(|f| app.store.begin_upload(files, &f, name, size, replace)),
            )
        }
        ("GET", ["upload", id]) => said(app.store.upload_state(id)),
        ("DELETE", ["upload", id]) => said(app.store.end_upload(id).map(nothing)),
        _ => Ok(error(StatusCode::NOT_FOUND, "not_found")),
    }
}

/// The file or folder of a ticket. The ticket is the permission: a browser
/// sends no sign-in when it saves a link.
pub fn download(app: &Arc<App>, ticket: &str, headers: &HeaderMap) -> Result<Answer> {
    let gone = || Ok(error(StatusCode::NOT_FOUND, "not_found"));
    let Some((path, device)) = app.tickets.take(ticket) else {
        return gone();
    };
    if !app.store.has_device(device)? {
        return gone();
    }
    let name = path.file_name().unwrap_or("server".as_ref());
    let name = PathBuf::from(name);
    if path.is_dir() {
        let name = format!("{}.zip", encode(&name));
        let body = Body::Pieces(zip(app.files.clone(), path));
        return with_name(reply(StatusCode::OK, "application/zip", body), &name);
    }
    let (file, meta) = match app.files.open(&path) {
        Ok(found) => found,
        Err(why) => return Ok(refused(why)),
    };
    let end = path.extension().map(|e| e.to_string_lossy().to_lowercase());
    let picture = PICTURES.iter().find(|(e, _)| Some(*e) == end.as_deref());
    let kind = picture.map_or("application/octet-stream", |(_, kind)| kind);
    let size = meta.len();
    let version = HeaderValue::from_str(&version(&meta))?;
    // A part of another version would be joined to the wrong beginning.
    let same = headers.get(header::IF_RANGE).is_none_or(|v| *v == version);
    let range = headers.get(header::RANGE).and_then(|r| r.to_str().ok());
    let range = range.filter(|_| same).map_or(Ok(None), |r| part(r, size));
    let mut answer = match range {
        Err(()) => {
            let mut answer = error(StatusCode::RANGE_NOT_SATISFIABLE, "not_found");
            let whole = HeaderValue::from_str(&format!("bytes */{size}"))?;
            answer.headers_mut().insert(header::CONTENT_RANGE, whole);
            return Ok(answer);
        }
        Ok(None) => reply(StatusCode::OK, kind, Body::File(file, size)),
        Ok(Some((from, to))) => {
            let body = Body::File(from_byte(file, from)?, to - from + 1);
            let mut answer = reply(StatusCode::PARTIAL_CONTENT, kind, body);
            let range = HeaderValue::from_str(&format!("bytes {from}-{to}/{size}"))?;
            answer.headers_mut().insert(header::CONTENT_RANGE, range);
            answer
        }
    };
    let headers = answer.headers_mut();
    headers.insert(header::ETAG, version);
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    with_name(answer, &encode(&name))
}

/// Always saved and never opened in the page: a file could be a page itself.
fn with_name(mut answer: Answer, name: &str) -> Result<Answer> {
    let value = format!("attachment; filename*=UTF-8''{name}");
    let value = HeaderValue::from_str(&value)?;
    answer
        .headers_mut()
        .insert(header::CONTENT_DISPOSITION, value);
    Ok(answer)
}
