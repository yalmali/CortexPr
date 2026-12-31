//! The pages and their few requests.
//!
//! A sign-in is a secret that the page keeps in its own storage and sends as a
//! header. A cookie would also go to every other program on this computer that
//! serves a page on another port, and would need protection against requests
//! from other sites. Scripts come only from this program (see `CSP`).

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use cortex_core::CortexError;
use cortex_link::pair::is_host;
use http::header::{self, HeaderValue};
use http::{Method, Request, Response, StatusCode};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, watch};
use tokio_rustls::TlsAcceptor;

use crate::acts::AskWhen;
use crate::chat::{Chats, Purpose, Refused};
use crate::copy::Copies;
use crate::daily;
use crate::files::Files;
use crate::host::Host;
use crate::http1::{self, Body};
use crate::landing::Landing;
use crate::manage;
use crate::model::Models;
use crate::network::Network;
use crate::remote::{self, Remote};
use crate::sharing;
use crate::spending::Price;
use crate::store::ServerStore;
use crate::transfer::Tickets;
use crate::trash::Trash;
use crate::upgrade;

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
                   connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
const MAX_CONNECTIONS: usize = 64;
const SLOWEST_REQUEST: Duration = Duration::from_secs(15);

/// The files of the page. A program without the page has none of them.
#[cfg(feature = "page")]
fn page_file(path: &str) -> Option<Answer> {
    const JAVASCRIPT: &str = "text/javascript; charset=utf-8";
    let (kind, body): (_, &[u8]) = match path {
        "/" => (
            "text/html; charset=utf-8",
            include_bytes!("../web/index.html"),
        ),
        "/text.js" => (JAVASCRIPT, include_bytes!("../web/text.js")),
        "/app.js" => (JAVASCRIPT, include_bytes!("../web/app.js")),
        "/agent.js" => (JAVASCRIPT, include_bytes!("../web/agent.js")),
        "/chat.js" => (JAVASCRIPT, include_bytes!("../web/chat.js")),
        "/model.js" => (JAVASCRIPT, include_bytes!("../web/model.js")),
        "/files.js" => (JAVASCRIPT, include_bytes!("../web/files.js")),
        "/projects.js" => (JAVASCRIPT, include_bytes!("../web/projects.js")),
        "/calendar.js" => (JAVASCRIPT, include_bytes!("../web/calendar.js")),
        "/news.js" => (JAVASCRIPT, include_bytes!("../web/news.js")),
        "/mail.js" => (JAVASCRIPT, include_bytes!("../web/mail.js")),
        "/packs.js" => (JAVASCRIPT, include_bytes!("../web/packs.js")),
        "/tools.js" => (JAVASCRIPT, include_bytes!("../web/tools.js")),
        "/health.js" => (JAVASCRIPT, include_bytes!("../web/health.js")),
        "/notices.js" => (JAVASCRIPT, include_bytes!("../web/notices.js")),
        "/machine.js" => (JAVASCRIPT, include_bytes!("../web/machine.js")),
        "/server.js" => (JAVASCRIPT, include_bytes!("../web/server.js")),
        "/app.css" => ("text/css; charset=utf-8", include_bytes!("../web/app.css")),
        "/icon.png" => ("image/png", crate::host::ICON),
        _ => return None,
    };
    Some(reply(StatusCode::OK, kind, body))
}

#[cfg(not(feature = "page"))]
fn page_file(path: &str) -> Option<Answer> {
    (path == "/").then(|| {
        let text = "This Cortex server was installed without its page. It is used in the terminal: \
                    cortex-server --help\n";
        reply(StatusCode::OK, "text/plain; charset=utf-8", text)
    })
}

pub struct App {
    pub store: Arc<ServerStore>,
    pub chats: Chats,
    pub landing: Arc<Landing>,
    pub host: Host,
    pub port: u16,
    pub network: Network,
    pub files: Arc<Files>,
    pub copies: Copies,
    pub trash: Trash,
    pub tickets: Tickets,
    pub remote: Remote,
    pub started: Instant,
    pub stop: watch::Sender<bool>,
}

impl App {
    fn models(&self) -> Models<'_> {
        Models {
            store: &self.store,
            memory: &self.chats.memory,
        }
    }
}

pub(crate) type Answer = Response<Body>;

pub async fn listen(port: u16) -> Result<TcpListener> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    TcpListener::bind(address)
        .await
        .with_context(|| format!("port {port} of this computer is in use by another program"))
}

/// Serve this computer, and others while the owner wants it, until `stop`
/// changes; then let open requests end.
pub async fn serve(listener: TcpListener, app: Arc<App>, stop: watch::Receiver<bool>) {
    let others = tokio::spawn(serve_others(app.clone(), stop.clone()));
    accept(&listener, &app, stop, None).await;
    let _ = others.await;
}

async fn ended(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|stop| *stop).await;
}

async fn serve_others(app: Arc<App>, mut stop: watch::Receiver<bool>) {
    loop {
        let listener = tokio::select! {
            listener = app.network.listener() => listener,
            () = ended(&mut stop) => return,
        };
        let acceptor = app.network.acceptor();
        // Turned off, the port closes at once.
        tokio::select! {
            () = accept(&listener, &app, stop.clone(), Some(acceptor)) => {}
            () = app.network.switched_off() => {}
        }
    }
}

/// Each port has its own places, so that nobody in the network can keep the
/// owner from the page.
async fn accept(
    listener: &TcpListener,
    app: &Arc<App>,
    mut stop: watch::Receiver<bool>,
    encrypted: Option<TlsAcceptor>,
) {
    let places = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let place = tokio::select! {
            place = places.clone().acquire_owned() => place,
            () = ended(&mut stop) => break,
        };
        let stream = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    // A move of the mouse must not wait for the next one.
                    let _ = stream.set_nodelay(true);
                    stream
                }
                Err(_) => {
                    // Out of file handles, for example; it passes.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            },
            () = ended(&mut stop) => break,
        };
        let encrypted = encrypted.clone();
        let app = app.clone();
        tokio::spawn(async move {
            let _place = place;
            match encrypted {
                None => attend(app, stream).await,
                Some(tls) => {
                    let opened = tokio::time::timeout(SLOWEST_REQUEST, tls.accept(stream)).await;
                    if let Ok(Ok(stream)) = opened {
                        attend(app, stream).await;
                    }
                }
            }
        });
    }
    // Every place is free again when the last request has ended.
    let all = places.acquire_many(MAX_CONNECTIONS as u32);
    let _ = tokio::time::timeout(SLOWEST_REQUEST, all).await;
}

async fn attend(app: Arc<App>, mut stream: impl AsyncRead + AsyncWrite + Unpin) {
    let read = tokio::time::timeout(SLOWEST_REQUEST, http1::read(&mut stream));
    let answer = match read.await {
        Ok(Some(Ok(request))) if request.uri().path() == remote::LINE => {
            return remote::line(&app, &request, stream).await;
        }
        Ok(Some(Ok(request))) => answer(app, request).await,
        Ok(Some(Err(status))) => error(status, "not_understood"),
        Ok(None) => return,
        Err(_) => error(StatusCode::REQUEST_TIMEOUT, "too_slow"),
    };
    // The other side may have left; that is not an error here.
    let _ = http1::write(&mut stream, answer).await;
}

pub(crate) fn reply(status: StatusCode, kind: &'static str, body: impl Into<Body>) -> Answer {
    let mut answer = Response::new(body.into());
    *answer.status_mut() = status;
    let headers = answer.headers_mut();
    for (name, value) in [
        (header::CONTENT_TYPE, kind),
        (header::CONTENT_SECURITY_POLICY, CSP),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CACHE_CONTROL, "no-store"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    for name in ["cross-origin-opener-policy", "cross-origin-resource-policy"] {
        headers.insert(name, HeaderValue::from_static("same-origin"));
    }
    answer
}

pub(crate) fn data(status: StatusCode, value: &Value) -> Answer {
    reply(status, "application/json", value.to_string())
}

pub(crate) fn error(status: StatusCode, code: &str) -> Answer {
    data(status, &json!({ "error": code }))
}

/// A page elsewhere can point its own name at this computer; then `Host` still
/// carries that name.
fn is_own_name(host: Option<&HeaderValue>) -> bool {
    let Some(host) = host.and_then(|h| h.to_str().ok()) else {
        return false;
    };
    let (name, port) = host.rsplit_once(':').unwrap_or((host, "80"));
    // Any port: the other end of a tunnel may have another one.
    port.parse::<u16>().is_ok() && matches!(name, "localhost" | "127.0.0.1")
}

fn is_own_page(request: &Request<Vec<u8>>) -> bool {
    match request.headers().get(header::ORIGIN) {
        None => true,
        Some(origin) => {
            let host = request.headers().get(header::HOST);
            let host = host.and_then(|h| h.to_str().ok()).unwrap_or_default();
            origin.to_str().is_ok_and(|o| o == format!("http://{host}"))
        }
    }
}

async fn answer(app: Arc<App>, request: Request<Vec<u8>>) -> Answer {
    if !is_own_name(request.headers().get(header::HOST)) || !is_own_page(&request) {
        return error(StatusCode::FORBIDDEN, "wrong_address");
    }
    let path = request.uri().path().to_string();
    if request.method() == Method::GET {
        if path == "/api/health" {
            return data(StatusCode::OK, &json!({ "app": "cortex-server" }));
        }
        if let Some(file) = page_file(&path) {
            return file;
        }
        if let Some(ticket) = path.strip_prefix("/download/") {
            let (ticket, headers) = (ticket.to_string(), request.headers().clone());
            let work = move || manage::download(&app, &ticket, &headers);
            return done(tokio::task::spawn_blocking(work).await);
        }
    }
    let query = request.uri().query().unwrap_or_default().to_string();
    let method = request.method().clone();
    let bearer = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok()?.strip_prefix("Bearer "))
        .map(str::to_string);
    let body = request.into_body();
    // SQLite and systemctl wait; they must not hold up other requests.
    let work =
        tokio::task::spawn_blocking(move || api(&app, &method, &path, &query, bearer, &body));
    done(work.await)
}

fn done(work: Result<Result<Answer>, tokio::task::JoinError>) -> Answer {
    match work {
        Ok(Ok(answer)) => answer,
        Ok(Err(e)) => {
            eprintln!("cortex-server: {e:#}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "failed")
        }
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "failed"),
    }
}

fn api(
    app: &App,
    method: &Method,
    path: &str,
    query: &str,
    bearer: Option<String>,
    body: &[u8],
) -> Result<Answer> {
    let input: Value = serde_json::from_slice(body).unwrap_or_default();
    if (method, path) == (&Method::POST, "/api/sign-in") {
        let link = input["link"].as_str().unwrap_or_default();
        let name = input["name"].as_str().unwrap_or_default();
        return Ok(match app.store.sign_in(link, name)? {
            Some(secret) => data(StatusCode::OK, &json!({ "secret": secret })),
            None => error(StatusCode::UNAUTHORIZED, "link_not_valid"),
        });
    }
    let device = match bearer {
        Some(secret) => app.store.device(&secret)?,
        None => None,
    };
    let Some(this) = device else {
        return Ok(error(StatusCode::UNAUTHORIZED, "sign_in"));
    };
    let caller = app.store.caller(this)?;
    if let Some(answer) = sharing::api(app, method, path, &caller, &input) {
        return answer;
    }
    if caller.person.is_some() {
        // Nothing below is for other people, except what is named there.
        return sharing::others(app, method, path, query, &caller, body);
    }
    if let Some(answer) = agent_api(app, method, path, this, &input) {
        return answer;
    }
    if let Some(answer) = upgrade::api(app, method, path, &input) {
        return answer;
    }
    if let Some(answer) = remote::api(app, method, path, this, &input) {
        return answer;
    }
    if let Some(answer) = daily::api(app, method, path, &input) {
        return answer;
    }
    if let Some(answer) = manage::api(app, method, path, query, this, body) {
        return answer;
    }
    let ok = |value: Value| Ok(data(StatusCode::OK, &value));
    match (method.as_str(), path) {
        ("GET", "/api/state") => ok(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "newer": upgrade::updates(app.store.dir())?.known().map(|r| r.version),
            "api": cortex_link::client::API,
            "upSeconds": app.started.elapsed().as_secs(),
            "port": app.port,
            "startsAtBoot": app.host.starts_at_boot(),
            "opensPageAtStart": app.host.opens_page_at_start(),
            "canStartAtBoot": app.host.has_user_services(),
            "network": {
                "on": app.network.is_on(),
                "port": app.network.port,
                "problem": app.network.problem(),
            },
            "thisDevice": this,
            "devices": app.store.devices()?,
            "backups": app.store.backups()?,
            "model": app.models().own(Purpose::Chat)?,
            "jobsModel": app.models().own(Purpose::Jobs)?,
            "newsModel": app.models().own(Purpose::News)?,
            "mailModel": app.models().own(Purpose::Mail)?,
            "searchModel": app.models().for_search().unwrap_or_default(),
            "spending": app.store.spending()?,
            "language": app.store.setting("language")?,
            // The page works without Cortex's own data, too.
            "projects": app.chats.projects().unwrap_or_default(),
        })),
        ("POST", "/api/link") => ok(json!({ "link": app.store.new_link()? })),
        ("POST", "/api/network") => {
            let Some(on) = input["on"].as_bool() else {
                return Ok(error(StatusCode::BAD_REQUEST, "not_understood"));
            };
            app.network.switch(on)?;
            ok(json!({}))
        }
        ("POST", "/api/pair") => {
            let address = input["address"].as_str().map(str::trim);
            if address.is_some_and(|a| !a.is_empty() && !is_host(a)) {
                return Ok(error(StatusCode::BAD_REQUEST, "address"));
            }
            ok(json!({ "code": app.network.new_code(address)?.to_string() }))
        }
        ("POST", "/api/backup") => {
            app.landing.backup()?;
            ok(json!(app.store.backup()?))
        }
        ("POST", "/api/stop") => {
            app.stop.send_replace(true);
            ok(json!({}))
        }
        ("POST", "/api/boot") => {
            let Some(on) = input["on"].as_bool() else {
                return Ok(error(StatusCode::BAD_REQUEST, "not_understood"));
            };
            app.host.set_start_at_boot(on)?;
            ok(json!({ "startsAtBoot": app.host.starts_at_boot() }))
        }
        ("POST", "/api/page-at-start") => {
            let Some(on) = input["on"].as_bool() else {
                return Ok(error(StatusCode::BAD_REQUEST, "not_understood"));
            };
            app.host.set_page_at_start(on)?;
            ok(json!({ "opensPageAtStart": app.host.opens_page_at_start() }))
        }
        ("DELETE", _) if path.starts_with("/api/devices/") => {
            let id = path["/api/devices/".len()..].parse().unwrap_or(-1);
            Ok(if app.store.remove_device(id)? {
                data(StatusCode::OK, &json!({}))
            } else {
                error(StatusCode::NOT_FOUND, "not_found")
            })
        }
        _ => chat_api(app, method, path, &input),
    }
}

pub(crate) fn refusal(why: &Refused) -> Answer {
    let status = match why {
        Refused::NotFound => StatusCode::NOT_FOUND,
        Refused::TooLong => StatusCode::PAYLOAD_TOO_LARGE,
        Refused::Empty | Refused::NoModel => StatusCode::BAD_REQUEST,
        Refused::Busy | Refused::Halted => StatusCode::CONFLICT,
        Refused::TooMany => StatusCode::TOO_MANY_REQUESTS,
        Refused::Limit | Refused::NoPrice => StatusCode::PAYMENT_REQUIRED,
    };
    error(status, why.code())
}

/// The agent: when it asks, what it did, and the owner's decisions. None if the
/// request is about something else.
fn agent_api(
    app: &App,
    method: &Method,
    path: &str,
    device: i64,
    input: &Value,
) -> Option<Result<Answer>> {
    let parts: Vec<&str> = path.split('/').skip(2).collect();
    if !matches!(parts.first(), Some(&("agent" | "actions" | "tasks"))) {
        return None;
    }
    let acts = &app.chats.acts;
    let ok = |value: Value| Ok(data(StatusCode::OK, &value));
    let conflict = |code: &str| Ok(error(StatusCode::CONFLICT, code));
    let missing = || Ok(error(StatusCode::NOT_FOUND, "not_found"));
    let work = || match (method.as_str(), parts.as_slice()) {
        ("GET", ["agent"]) => {
            let shut_in = acts.shut_in();
            ok(json!({
                "ask": app.store.ask_when()?.name(),
                "halted": app.store.is_halted()?,
                "admin": acts.admin().is_some(),
                "adminCommand": app.host.admin_command(),
                "canAct": shut_in.is_ok(),
                "problem": shut_in.err(),
            }))
        }
        ("POST", ["agent"]) => match AskWhen::parse(input["ask"].as_str().unwrap_or("?")) {
            Some(when) => {
                app.store.set_ask_when(when)?;
                ok(json!({}))
            }
            None => Ok(error(StatusCode::BAD_REQUEST, "not_understood")),
        },
        ("POST", ["agent", "halt"]) => {
            app.chats.halt()?;
            app.landing.stop_now();
            ok(json!({}))
        }
        ("POST", ["agent", "resume"]) => {
            acts.resume()?;
            ok(json!({}))
        }
        ("GET", ["tasks"]) => ok(json!({ "tasks": app.store.tasks(None)? })),
        ("POST", ["tasks"]) => {
            let text = input["text"].as_str().unwrap_or_default().trim();
            match app.chats.give_task(input["id"].as_i64(), device, text)? {
                Ok(id) => ok(json!({ "id": id })),
                Err(why) => Ok(refusal(&why)),
            }
        }
        ("POST", ["tasks", "folder"]) => {
            let folder = app.chats.folder_for_task()?;
            ok(json!({ "path": crate::files::encode(&folder) }))
        }
        ("GET", ["tasks", id]) => match app.chats.task(id.parse().unwrap_or(-1))? {
            Some(report) => ok(json!(report)),
            None => missing(),
        },
        ("POST", ["tasks", id, "stop"]) => {
            // One that ended in the meantime is as good as stopped.
            app.chats.stop_task(id.parse().unwrap_or(-1))?;
            ok(json!({}))
        }
        ("GET", ["actions"]) => ok(json!({ "actions": app.store.last_actions()? })),
        ("GET", ["actions", id]) => match app.store.action(id.parse().unwrap_or(-1))? {
            Some(action) => ok(json!(action)),
            None => missing(),
        },
        ("POST", ["actions", id, what]) => {
            let id = id.parse().unwrap_or(-1);
            match *what {
                "allow" | "deny" => {
                    if *what == "allow" && app.store.is_own_task(id, device)? {
                        return conflict("own_task");
                    }
                    let who = app.store.name_of(device)?;
                    let all = input["all"] == true;
                    if app.store.decide(id, *what == "allow", all, &who)? {
                        ok(json!({}))
                    } else {
                        conflict("decided")
                    }
                }
                "undo" => match acts.undo(id)? {
                    Ok(()) => ok(json!({})),
                    Err(why) => Ok(data(StatusCode::CONFLICT, &why)),
                },
                "keep" if acts.keep(id)? => ok(json!({})),
                "keep" => conflict("went_back"),
                _ => missing(),
            }
        }
        _ => missing(),
    };
    Some(work())
}

fn chat_api(app: &App, method: &Method, path: &str, input: &Value) -> Result<Answer> {
    let ok = |value: Value| Ok(data(StatusCode::OK, &value));
    let missing = || Ok(error(StatusCode::NOT_FOUND, "not_found"));
    let text = |name: &str| input[name].as_str().unwrap_or_default().trim();
    // Refused by what the owner typed or by the model program: said, not logged.
    let refused = |why: CortexError| {
        let code = match why {
            ref e if cortex_link::keys::is_wanted(e) => "key",
            CortexError::Security(_) => "not_here",
            CortexError::Unavailable(_) => "no_program",
            _ => "not_understood",
        };
        let value = json!({ "error": code, "detail": why.to_string() });
        Ok(data(StatusCode::BAD_REQUEST, &value))
    };
    let parts: Vec<&str> = path.split('/').skip(2).collect();
    let id = |s: &str| s.parse::<i64>().unwrap_or(-1);
    match (method.as_str(), parts.as_slice()) {
        ("POST", ["model", "names"]) => match app.models().names(text("address"), text("key")) {
            Ok(names) => ok(json!({ "names": names })),
            Err(e) => refused(e),
        },
        ("POST", ["model"]) => {
            let (address, name, key) = (text("address"), text("name"), text("key"));
            let Some(purpose) = Purpose::of(input["for"].as_str().unwrap_or("chat")) else {
                return Ok(error(StatusCode::BAD_REQUEST, "not_understood"));
            };
            match app.models().use_for(purpose, address, name, key)? {
                Ok(()) => ok(json!({ "model": app.models().own(purpose)? })),
                Err(e) => refused(e),
            }
        }
        ("POST", ["search-model"]) => {
            let (address, name, key) = (text("address"), text("name"), text("key"));
            match app.models().use_for_search(address, name, key) {
                Ok(()) => ok(json!({ "searchModel": app.models().for_search()? })),
                Err(e) => refused(e),
            }
        }
        ("POST", ["model", "key"]) => match app.models().change_key(text("address"), text("key")) {
            Ok(()) => ok(json!({})),
            Err(e) => refused(e),
        },
        ("POST", ["spending"]) => {
            let price = |of: &Value| {
                let (read, written) = (of["read"].as_f64(), of["written"].as_f64());
                read.zip(written)
                    .map(|(read, written)| Price { read, written })
            };
            let mut prices = vec![(Purpose::Chat, price(input))];
            for (word, of) in input["others"].as_object().into_iter().flatten() {
                let purpose = Purpose::of(word).filter(|p| *p != Purpose::Chat);
                let Some(purpose) = purpose else {
                    return Ok(error(StatusCode::BAD_REQUEST, "not_understood"));
                };
                prices.push((purpose, price(of)));
            }
            if app.store.set_spending(&prices, input["limit"].as_f64())? {
                ok(json!({ "spending": app.store.spending()? }))
            } else {
                Ok(error(StatusCode::BAD_REQUEST, "amount"))
            }
        }
        ("GET", ["chats"]) => ok(json!({ "chats": app.store.chats()? })),
        ("POST", ["chats"]) => {
            match app.chats.send(
                input["chat"].as_i64(),
                text("project"),
                input["agent"] == true,
                text("text"),
            )? {
                Ok(chat) => ok(json!({ "chat": chat })),
                Err(why) => Ok(refusal(&why)),
            }
        }
        ("GET", ["chats", chat]) => match app.chats.chat(id(chat))? {
            Some(chat) => ok(json!(chat)),
            None => missing(),
        },
        ("DELETE", ["chats", chat]) if app.chats.delete(id(chat))? => ok(json!({})),
        ("GET", ["messages", message, from]) => {
            match app.chats.news(id(message), from.parse().unwrap_or(0))? {
                Some(news) => ok(json!(news)),
                None => missing(),
            }
        }
        ("POST", ["messages", message, "stop"]) if app.chats.stop(id(message)) => ok(json!({})),
        _ => missing(),
    }
}
