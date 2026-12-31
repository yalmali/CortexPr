//! The window: which page is open, the ways to this computer's memory and to
//! the server, and what all pages use together.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cortex_core::{CorePaths, Store};
use cortex_link::client::Client;
use cortex_link::pair::Servers;
use rust_glass::prelude::*;
use serde_json::{Value, json};

use crate::value::Read;
use crate::words::{self, t, tf};
use crate::work::Work;
use crate::{ask, here, look, pick, server};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Overview,
    Map,
    Ledger,
    Lab,
    Usage,
    Workspace,
    Checkpoints,
    Tools,
    Settings,
    Chat,
    Projects,
    Calendar,
    News,
    Mail,
    Health,
    Programs,
    Files,
    Machine,
    Server,
    Notices,
}

use Page::*;

pub const HERE: &[(Page, Icon, &str)] = &[
    (Overview, Icon::Home, "nav.overview"),
    (Map, Icon::Layers, "nav.brain"),
    (Ledger, Icon::Check, "nav.truth"),
    (Lab, Icon::Grid, "nav.context"),
    (Usage, Icon::Flash, "nav.usage"),
    (Workspace, Icon::Folder, "nav.workspace"),
    (Checkpoints, Icon::Clock, "nav.checkpoints"),
    (Tools, Icon::Link, "nav.connect"),
    (Settings, Icon::Gear, "nav.settings"),
];

const THERE: &[(Page, Icon, &str)] = &[
    (Chat, Icon::Compose, "chat"),
    (Projects, Icon::Share, "projects"),
    (Calendar, Icon::Calendar, "calendar"),
    (News, Icon::Flag, "news"),
    (Mail, Icon::Mail, "mail"),
    (Health, Icon::Heart, "health"),
    (Programs, Icon::Link, "toolsPage"),
    (Files, Icon::Folder, "files"),
    (Machine, Icon::Sliders, "machine"),
    (Notices, Icon::Bell, "notices"),
    (Server, Icon::Gear, "server"),
];

impl Page {
    pub fn is_there(self) -> bool {
        THERE.iter().any(|(page, ..)| *page == self)
    }
}

/// Why the server did not do something.
#[derive(Clone, Debug, PartialEq)]
pub struct Refused {
    pub code: String,
    pub detail: String,
}

impl Refused {
    fn from(answer: &Value) -> Self {
        let files: Vec<&str> = answer
            .list("files")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let detail = match answer.text("detail") {
            "" => files.join(", "),
            detail => detail.to_string(),
        };
        Self {
            code: answer.text("error").to_string(),
            detail,
        }
    }

    pub fn words(&self) -> String {
        const GROUPS: [&str; 4] = ["fileErrors", "agentErrors", "dailyErrors", "projectErrors"];
        let known = match self.code.as_str() {
            "gone" => Some(t("gone")),
            "sign_in" => Some(t("app.signedOut")),
            "too_long" => Some(t("tooLong")),
            "limit" => Some(t("limitReached")),
            "address" => Some(t("addressWrong")),
            "no_server" => Some(t("noServer")),
            "no_price" => Some(t("noPrice")),
            "amount" => Some(t("amountWrong")),
            "busy" => Some(t("busy")),
            "key" => Some(t("keyWrong")),
            "not_here" => Some(t("notHere")),
            "no_program" => Some(t("noProgram")),
            code => GROUPS
                .iter()
                .find_map(|group| words::find(&format!("{group}.{code}"))),
        };
        match (known, self.detail.as_str()) {
            (Some(text), "") => text.to_string(),
            (Some(text), detail) => format!("{text} ({detail})"),
            (None, "") => t("failed").to_string(),
            (None, detail) => detail.to_string(),
        }
    }
}

/// What is kept until the next start.
struct Kept {
    file: PathBuf,
    values: Value,
}

impl Kept {
    fn open(folder: &Path) -> Self {
        let file = folder.join("app.json");
        let read = std::fs::read(&file).ok();
        let values = read.and_then(|text| serde_json::from_slice(&text).ok());
        Self {
            file,
            values: values.unwrap_or_else(|| json!({})),
        }
    }

    fn set(&mut self, name: &str, value: Value) {
        self.values[name] = value;
        let whole = self.values.to_string();
        // Only a convenience: without it the next start asks again.
        let _ = std::fs::write(&self.file, whole);
    }
}

pub struct Shell {
    pub work: Work,
    pub asking: ask::Asking,
    pub picking: pick::Picking,
    pub page: Page,
    kept: Kept,
    scrolling: crate::feel::Scrolling,
    says: Vec<String>,
    pub copies: Vec<String>,
    pub opens: Vec<String>,
    /// Where files from the server and saved lists go.
    pub downloads: PathBuf,

    pub paths: CorePaths,
    pub store: Arc<Mutex<Store>>,
    pub here: here::State,

    pub link: Option<Arc<Client>>,
    /// Name of the server in use; empty for the one on this computer.
    pub server_name: String,
    pub servers: Vec<String>,
    /// Raised with each change of the server, so that late answers of the one
    /// before are thrown away.
    turn: u64,
    /// Set when the server did not answer at all.
    pub gone: bool,
    pub state: Option<Arc<Value>>,
    pub there: server::State,
}

impl Shell {
    pub fn new(paths: CorePaths, page: Page) -> cortex_core::Result<Self> {
        let store = Arc::new(Mutex::new(Store::open(&paths)?));
        let kept = Kept::open(&paths.root);
        let turkish = kept.values["turkish"].as_bool();
        words::use_turkish(turkish.unwrap_or_else(system_is_turkish));
        let mut shell = Self {
            work: Work::default(),
            asking: Default::default(),
            picking: Default::default(),
            page,
            says: Vec::new(),
            copies: Vec::new(),
            opens: Vec::new(),
            downloads: pick::downloads(),
            store,
            here: Default::default(),
            link: None,
            server_name: String::new(),
            servers: Vec::new(),
            turn: 0,
            gone: false,
            state: None,
            there: Default::default(),
            kept,
            scrolling: Default::default(),
            paths,
        };
        look::use_safe_colors(shell.kept("safeColors") == true);
        let project = shell.kept.values.text("project").to_string();
        shell.here.wanted = Some(project).filter(|p| !p.is_empty());
        shell.find_servers();
        crate::update::load(&mut shell);
        Ok(shell)
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.says.push(text.into());
    }

    pub fn keep(&mut self, name: &str, value: Value) {
        self.kept.set(name, value);
    }

    pub fn kept(&self, name: &str) -> &Value {
        &self.kept.values[name]
    }

    /// Everything that was kept is forgotten; no memory is touched.
    pub fn forget_kept(&mut self) {
        self.kept.values = json!({});
        look::use_safe_colors(false);
        words::use_turkish(system_is_turkish());
        self.keep("turkish", words::is_turkish().into());
    }

    /// Whether a window lies over the page, so that keys are not for the page.
    pub fn is_covered(&self) -> bool {
        self.asking.open || self.picking.open || here::is_covered(self)
    }

    pub fn show(&mut self, page: Page) {
        self.page = page;
        if page.is_there() {
            server::opened(self, page);
        } else {
            here::opened(self, page);
        }
    }

    /// The servers that this computer may use; the last one is used again.
    pub fn find_servers(&mut self) {
        let known = Servers::in_folder(&self.paths.root)
            .all()
            .unwrap_or_default();
        self.servers = known.iter().map(|s| s.name.clone()).collect();
        if server::local_client().is_some() {
            self.servers.insert(0, String::new());
        }
        let last = self.kept.values.text("server").to_string();
        let next = self.servers.iter().find(|s| **s == last);
        match next.or(self.servers.first()).cloned() {
            Some(name) => self.use_server(&name),
            None => self.use_link(None, ""),
        }
    }

    pub fn use_server(&mut self, name: &str) {
        let client = if name.is_empty() {
            server::local_client()
        } else {
            let known = Servers::in_folder(&self.paths.root).find(Some(name));
            known.ok().map(|s| s.client())
        };
        self.keep("server", name.into());
        self.use_link(client, name);
    }

    pub fn use_link(&mut self, client: Option<Client>, name: &str) {
        self.turn += 1;
        self.link = client.map(Arc::new);
        self.server_name = name.to_string();
        self.state = None;
        self.gone = false;
        self.there = Default::default();
        server::load(self);
    }

    /// Ask the server; `then` gets its answer. When it refuses, that is said.
    pub fn call(
        &mut self,
        method: &'static str,
        path: impl Into<String>,
        body: Value,
        then: impl FnOnce(&mut Self, Value) + Send + 'static,
    ) {
        self.call_or(method, path, body, |shell, answer| match answer {
            Ok(value) => then(shell, value),
            Err(why) => shell.say(why.words()),
        });
    }

    pub fn call_or(
        &mut self,
        method: &'static str,
        path: impl Into<String>,
        body: Value,
        then: impl FnOnce(&mut Self, Result<Value, Refused>) + Send + 'static,
    ) {
        let path = path.into();
        self.with_server(move |client| ask_server(client, method, &path, &body), then);
    }

    /// Several requests, one after the other, in the background.
    pub fn with_server<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&Client) -> Result<T, Refused> + Send + 'static,
        then: impl FnOnce(&mut Self, Result<T, Refused>) + Send + 'static,
    ) {
        let Some(client) = self.link.clone() else {
            return;
        };
        let turn = self.turn;
        self.work.run(
            move || work(&client),
            move |shell, answer| {
                if shell.turn != turn {
                    return;
                }
                if let Err(why) = &answer {
                    shell.gone |= why.code == "gone";
                    if why.code == "sign_in" {
                        shell.state = None;
                    }
                } else {
                    shell.gone = false;
                }
                then(shell, answer);
            },
        );
    }

    /// Work on this computer's memory, in the background.
    pub fn with_store<T: Send + 'static>(
        &mut self,
        name: &'static str,
        work: impl FnOnce(&Store) -> cortex_core::Result<T> + Send + 'static,
        then: impl FnOnce(&mut Self, T) + Send + 'static,
    ) {
        self.with_store_or(name, work, |shell, result| match result {
            Ok(value) => then(shell, value),
            Err(why) => shell.say(tf("error.unknown", &[&why])),
        });
    }

    pub fn with_store_or<T: Send + 'static>(
        &mut self,
        name: &'static str,
        work: impl FnOnce(&Store) -> cortex_core::Result<T> + Send + 'static,
        then: impl FnOnce(&mut Self, Result<T, String>) + Send + 'static,
    ) {
        let store = self.store.clone();
        self.work.run(
            move || {
                // Work that broke off has rolled its own changes back.
                let store = store.lock().unwrap_or_else(|e| e.into_inner());
                recorded(&store, name, work)
            },
            then,
        );
    }

    /// Work that can take long, as downloads: on a connection of its own, so
    /// that the other pages need not wait for it.
    pub fn with_own_store<T: Send + 'static>(
        &mut self,
        name: &'static str,
        work: impl FnOnce(&Store) -> cortex_core::Result<T> + Send + 'static,
        then: impl FnOnce(&mut Self, Result<T, String>) + Send + 'static,
    ) {
        let paths = self.paths.clone();
        self.work.run(
            move || {
                let store = Store::open(&paths).map_err(|e| e.to_string())?;
                recorded(&store, name, work)
            },
            then,
        );
    }

    fn deliver(&mut self, ctx: &mut Context) {
        for then in self.work.finished() {
            then(self);
        }
        for text in self.says.drain(..) {
            ctx.toast(None, text);
        }
        for text in self.copies.drain(..) {
            ctx.copy_text(text);
            ctx.toast(Some(Icon::Check), t("copied"));
        }
        for address in self.opens.drain(..) {
            use rust_glass::context::HostCommand;
            ctx.host_commands.push(HostCommand::OpenUrl(address));
        }
    }

    fn newer_server(&self) -> bool {
        self.state.as_ref().is_some_and(|s| s["newer"].is_string())
    }

    fn sidebar(&mut self, ctx: &mut Context, rect: Rect) {
        let there = self.page.is_there();
        Panel::new("sidebar", rect)
            .corner(24.0)
            .padding(12.0)
            .show(ctx, |ui| {
                ui.padded(vec2(8.0, 2.0), |ui| ui.subheading("Cortex"));
                let mut side = usize::from(there);
                let sides = [t("app.here"), t("server")];
                let width = ui.available_width();
                let control = Segmented::new(&mut side, &sides).width(width);
                if ui.add(control).changed() && (side == 1) != there {
                    self.show(if side == 1 { Chat } else { Overview });
                }
                ui.bottom(|ui| {
                    ui.separator();
                    let other = if words::is_turkish() {
                        "English"
                    } else {
                        "Türkçe"
                    };
                    if ui.add(Button::new(other).small().plain()).clicked() {
                        self.change_language();
                    }
                });
                let pages = if there { THERE } else { HERE };
                let person = self.state.as_ref().is_some_and(|s| !s["person"].is_null());
                let pages: Vec<_> = pages
                    .iter()
                    .filter(|(page, ..)| !there || !person || *page == Projects)
                    .collect();
                let unseen = self.there.notices.unseen();
                let waiting = here::waiting(self);
                let titles: Vec<String> = pages
                    .iter()
                    .map(|(page, _, key)| match unseen {
                        1.. if *page == Notices => format!("{} ({unseen})", t(key)),
                        _ if *page == Ledger && !waiting.is_empty() => {
                            format!("{} ({waiting})", t(key))
                        }
                        _ if *page == Settings && self.here.update.is_newer()
                            || *page == Server && self.newer_server() =>
                        {
                            format!("{} •", t(key))
                        }
                        _ => t(key).to_string(),
                    })
                    .collect();
                let items: Vec<(Icon, &str)> = pages
                    .iter()
                    .zip(&titles)
                    .map(|((_, icon, _), title)| (*icon, title.as_str()))
                    .collect();
                let mut at = pages
                    .iter()
                    .position(|(p, ..)| *p == self.page)
                    .unwrap_or(0);
                ScrollArea::new().id("pages").show(ui, |ui| {
                    let id = Id::new("pages").with(there);
                    ui.scope_id(id, |ui| {
                        if there {
                            server::choice(ui, self);
                        } else {
                            here::choice(ui, self);
                        }
                        if nav_list(ui, &mut at, &items) {
                            self.show(pages[at].0);
                        }
                    });
                });
            });
    }

    pub fn change_language(&mut self) {
        words::use_turkish(!words::is_turkish());
        self.keep("turkish", words::is_turkish().into());
        server::tell_language(self);
    }
}

fn recorded<T>(
    store: &Store,
    name: &str,
    work: impl FnOnce(&Store) -> cortex_core::Result<T>,
) -> Result<T, String> {
    let started = std::time::Instant::now();
    let result = work(store).map_err(|e| e.to_string());
    let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let (end, kind) = match &result {
        Ok(_) => ("ok", ""),
        Err(why) => ("error", cortex_core::diag::error_kind_text(why)),
    };
    cortex_core::diag::record(store, "gui", name, "", end, kind, ms);
    result
}

/// One request. A connection that broke is told as `gone`.
pub fn ask_server(
    client: &Client,
    method: &str,
    path: &str,
    body: &Value,
) -> Result<Value, Refused> {
    let body = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    match client.answer(method, path, body.as_bytes()) {
        Ok(answer) => answer.map_err(|why| Refused::from(&why)),
        Err(why) => Err(Refused {
            code: "gone".into(),
            detail: why.to_string(),
        }),
    }
}

fn system_is_turkish() -> bool {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty())
        .is_some_and(|value| value.starts_with("tr"))
}

impl App for Shell {
    fn setup(&mut self, ctx: &mut Context) {
        look::theme(ctx);
        self.work.waker = ctx.waker();
        self.show(self.page);
    }

    fn images_lost(&mut self, _: &mut Context) {
        here::images_lost(self);
    }

    fn update(&mut self, ctx: &mut Context, _: &FrameInfo) {
        const SIDE: f32 = 216.0;
        const MARGIN: f32 = 12.0;
        crate::feel::use_text_size(ctx, self);
        let speed = crate::feel::speed(self);
        self.scrolling.apply(ctx, speed);
        self.deliver(ctx);
        ctx.theme.dates = server::calendar::dates();
        look::backdrop(ctx);
        let screen = ctx.screen;
        let side = Rect {
            min: screen.min + Vec2::splat(MARGIN),
            max: vec2(screen.min.x + MARGIN + SIDE, screen.max.y - MARGIN),
        };
        let page = Rect {
            min: vec2(side.max.x + MARGIN, screen.min.y),
            max: screen.max,
        };
        if self.page.is_there() {
            server::show(ctx, page, self);
        } else {
            here::show(ctx, page, self);
        }
        self.sidebar(ctx, side);
        here::windows(ctx, self);
        pick::show(ctx, self);
        ask::show(ctx, self);
        if self.work.is_busy() && ctx.waker().is_none() {
            // Without a window nothing wakes it.
            ctx.request_repaint_after(Duration::from_millis(5));
        }
    }

    fn file_dropped(&mut self, _: &mut Context, path: &Path) {
        if self.page == Files {
            server::files::send_files(self, vec![path.to_path_buf()]);
        }
    }
}

/// A page whose content scrolls as a whole.
pub fn scrolls(ctx: &mut Context, rect: Rect, page: Page, f: impl FnOnce(&mut Ui)) {
    let id = Id::new("page").with(page as usize);
    region(ctx, id, rect, |ui| {
        let width = look::COLUMN.min(rect.width() - 32.0);
        ScrollArea::new()
            .id("page")
            .content_width(width)
            .insets(16.0, 24.0)
            .show(ui, |ui| {
                ui.spacing = 14.0;
                f(ui);
            });
    });
}
