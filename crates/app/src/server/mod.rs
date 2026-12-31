//! The pages of the user's server. They ask it the same questions as its page
//! in a browser does.

use std::io::{IsTerminal, Read as _};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use cortex_core::config::home_dir;
use cortex_link::client::Client;
use rust_glass::prelude::*;
use serde_json::{Value, json};

use crate::look;
use crate::shell::{Page, Shell, scrolls};
use crate::value::Read;
use crate::words::{self, t};

pub mod agent;
pub mod calendar;
pub mod chat;
pub mod connect;
pub mod files;
pub mod health;
pub mod machine;
pub mod mail;
pub mod model;
pub mod news;
pub mod notices;
pub mod packs;
mod projects;
pub mod settings;
pub mod tools;

/// Everything that belongs to one server; thrown away when another is chosen.
#[derive(Default)]
pub struct State {
    pub chat: chat::State,
    pub agent: agent::State,
    pub calendar: calendar::State,
    pub files: files::State,
    pub health: health::State,
    pub machine: machine::State,
    pub mail: mail::State,
    pub model: model::State,
    pub news: news::State,
    pub notices: notices::State,
    pub projects: projects::State,
    pub settings: settings::State,
    pub tools: tools::State,
    pub packs: packs::State,
    pub update: crate::update::State,
    pub connect: connect::State,
}

/// The server that runs on this computer, if there is one: it leaves a key for
/// the programs of its owner.
pub fn local_client() -> Option<Client> {
    const PORT: u16 = 47_615;
    let folder = std::env::var_os("CORTEX_SERVER_DATA").map(PathBuf::from);
    let folder = folder.unwrap_or_else(|| {
        let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
        let data = data.filter(|p| p.is_absolute());
        data.unwrap_or_else(|| home_dir().join(".local/share"))
            .join("cortex-server")
    });
    let key = std::fs::read_to_string(folder.join("terminal-key")).ok();
    let key = key.or_else(|| given_key().map(str::to_string))?;
    let port = std::env::var("CORTEX_SERVER_PORT").ok();
    let port = port.and_then(|p| p.parse().ok()).unwrap_or(PORT);
    Some(Client::here(port, key))
}

/// A server with administrator rights keeps its key from the programs of its
/// owner. `cortex-server open` asked the owner, and passes it on.
fn given_key() -> Option<&'static str> {
    static GIVEN: OnceLock<Option<String>> = OnceLock::new();
    let given = GIVEN.get_or_init(|| {
        std::env::var_os("CORTEX_SERVER_DATA")?;
        let mut input = std::io::stdin().lock();
        if input.is_terminal() {
            return None;
        }
        let mut key = String::new();
        input.by_ref().take(256).read_to_string(&mut key).ok()?;
        (!key.is_empty()).then_some(key)
    });
    given.as_deref()
}

/// Read what is set on the server. The pages wait for it.
pub fn load(shell: &mut Shell) {
    shell.with_server(
        |client| {
            client.state().map_err(|_| crate::shell::Refused {
                code: "gone".into(),
                detail: String::new(),
            })
        },
        |shell, state| {
            let Ok(state) = state else { return };
            let first = shell.state.is_none();
            let person = !state["person"].is_null();
            shell.state = Some(Arc::new(state));
            if first {
                // Another person sees the shared projects and nothing else.
                if person && shell.page.is_there() {
                    shell.page = Page::Projects;
                }
                if !person {
                    chat::load_list(shell);
                    notices::watch(shell);
                    tell_language(shell);
                }
                if shell.page.is_there() {
                    opened(shell, shell.page);
                }
            }
        },
    );
}

/// The notes on news and the signs for a phone use the language of the window.
pub fn tell_language(shell: &mut Shell) {
    let wanted = words::language();
    let differs = |s: &Arc<Value>| s["person"].is_null() && s.text("language") != wanted;
    if shell.state.as_ref().is_some_and(differs) {
        let input = json!({ "language": wanted });
        shell.call("POST", "/api/language", input, |_, _| {});
    }
}

/// A page was opened: another device may have changed what it shows.
pub fn opened(shell: &mut Shell, page: Page) {
    if shell.state.is_none() {
        if shell.link.is_some() && shell.gone {
            load(shell);
        }
        return;
    }
    match page {
        Page::Chat => chat::load_list(shell),
        Page::Projects => projects::load(shell, None),
        Page::Calendar => calendar::load(shell),
        Page::News => news::load(shell, false),
        Page::Mail => mail::load(shell, false),
        Page::Health => health::load(shell, false),
        Page::Programs => tools::load(shell),
        Page::Files => files::go(shell, files::Place::clone(&shell.there.files.place)),
        Page::Machine => machine::watch(shell),
        Page::Server => {
            load(shell);
            agent::load(shell);
            crate::update::load_there(shell);
        }
        Page::Notices => notices::load(shell),
        _ => {}
    }
}

pub fn show(ctx: &mut Context, rect: Rect, shell: &mut Shell) {
    let page = shell.page;
    if shell.link.is_none() || shell.there.connect.wanted {
        scrolls(ctx, rect, page, |ui| connect::show(ui, shell));
        return;
    }
    if shell.state.is_none() {
        scrolls(ctx, rect, page, |ui| waits(ui, shell));
        return;
    }
    match page {
        Page::Chat => chat::show(ctx, rect, shell),
        _ => scrolls(ctx, rect, page, |ui| match page {
            Page::Projects => projects::show(ui, shell),
            Page::Calendar => calendar::show(ui, shell),
            Page::News => news::show(ui, shell),
            Page::Mail => mail::show(ui, shell),
            Page::Health => health::show(ui, shell),
            Page::Programs => tools::show(ui, shell),
            Page::Files => files::show(ui, shell),
            Page::Machine => machine::show(ui, shell),
            Page::Server => settings::show(ui, shell),
            _ => notices::show(ui, shell),
        }),
    }
}

fn waits(ui: &mut Ui, shell: &mut Shell) {
    if shell.work.is_busy() {
        look::waits(ui);
        return;
    }
    look::section(ui, t("noServer"), |ui| {
        look::note(ui, t("app.noAnswer"));
        ui.horizontal(|ui| {
            if look::main_button(ui, t("common.retry")) {
                load(shell);
            }
            if look::small_button(ui, t("app.connectOther")) {
                shell.there.connect.wanted = true;
            }
        });
    });
}

/// Which server, when there are several, and the way to connect one.
pub fn choice(ui: &mut Ui, shell: &mut Shell) {
    if shell.servers.is_empty() {
        return;
    }
    let mut names: Vec<&str> = shell
        .servers
        .iter()
        .map(|s| if s.is_empty() { t("app.local") } else { s })
        .collect();
    names.push(t("app.connectOther"));
    let known = shell.servers.len();
    let now = shell.servers.iter().position(|s| *s == shell.server_name);
    let mut at = if shell.there.connect.wanted {
        known
    } else {
        now.unwrap_or(0)
    };
    let width = ui.available_width();
    if ComboBox::new(&mut at, &names).width(width).show(ui) {
        shell.there.connect.wanted = at == known;
        if let Some(name) = shell.servers.get(at).cloned()
            && Some(at) != now
        {
            shell.use_server(&name);
        }
    }
    ui.space(4.0);
}
