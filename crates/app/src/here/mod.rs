//! The pages of this computer's own memory: the open project, and what its
//! pages have read from it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cortex_core::Store;
use cortex_core::api::{Boot, boot};
use cortex_core::model::Project;
use rust_glass::prelude::*;
use serde_json::json;

use crate::look;
use crate::shell::{Page, Shell, scrolls};
use crate::when::now_ms;
use crate::words::{self, count, t, tf};

mod allowed;
mod change;
pub mod checkpoints;
pub mod code;
pub mod extensions;
pub mod features;
pub mod lab;
pub mod ledger;
pub mod map;
pub mod memory;
pub mod overview;
pub mod palette;
pub mod review;
pub mod rolling;
mod sessions;
pub mod settings;
pub mod skills;
pub mod start;
pub mod tools;
pub mod usage;
pub mod workspace;

#[derive(Default)]
pub struct State {
    /// The project that was open at the last start.
    pub wanted: Option<String>,
    pub boot: Found<Boot>,
    pub project: Option<Project>,
    /// Raised with each change of the project, so that late answers of the one
    /// before are thrown away.
    turn: u64,
    /// Captures that wait for a decision, and whether there may be more.
    pub waiting: (usize, bool),
    pub pages: Pages,
    pub start: start::State,
    pub palette: palette::State,
    pub settings: settings::State,
    pub update: crate::update::State,
    pub features: features::State,
    pub skills: skills::State,
    pub extensions: extensions::State,
    /// The map as it was drawn last.
    pub picture: map::Picture,
}

/// Everything that belongs to one project.
#[derive(Default)]
pub struct Pages {
    pub overview: overview::State,
    pub map: map::State,
    pub memory: memory::State,
    pub change: change::State,
    pub ledger: ledger::State,
    pub review: review::State,
    pub lab: lab::State,
    pub workspace: workspace::State,
    pub checkpoints: checkpoints::State,
    pub allowed: allowed::State,
    pub tools: tools::State,
    pub usage: usage::State,
    pub sessions: sessions::State,
    pub code: code::State,
    pub rolling: rolling::State,
}

/// Something that a page reads. What was read before stays on the screen until
/// the new one is there.
pub struct Found<T> {
    asked: u64,
    pub read: Option<Result<Arc<T>, String>>,
}

impl<T> Default for Found<T> {
    fn default() -> Self {
        Self {
            asked: 0,
            read: None,
        }
    }
}

impl<T> Found<T> {
    pub fn get(&self) -> Option<Arc<T>> {
        self.read.as_ref()?.as_ref().ok().cloned()
    }

    /// Draws the wait or the problem; `again` is set when it shall be read
    /// once more.
    pub fn draw(&self, ui: &mut Ui, again: &mut bool) -> Option<Arc<T>> {
        match &self.read {
            Some(Ok(value)) => return Some(value.clone()),
            Some(Err(why)) => look::panel(ui, |ui| {
                look::wrong(ui, &problem(why));
                *again |= look::small_button(ui, t("common.retry"));
            }),
            None => look::waits(ui),
        }
        None
    }

    fn ask(&mut self) -> u64 {
        self.asked += 1;
        self.asked
    }

    fn take(&mut self, asked: u64, result: Result<T, String>) {
        if self.asked == asked {
            self.read = Some(result.map(Arc::new));
        }
    }
}

impl Shell {
    /// Work on the open project. The answer is dropped when another one was
    /// opened meanwhile.
    pub fn with_project_or<T: Send + 'static>(
        &mut self,
        name: &'static str,
        work: impl FnOnce(&Store, &str) -> cortex_core::Result<T> + Send + 'static,
        then: impl FnOnce(&mut Self, Result<T, String>) + Send + 'static,
    ) {
        let Some(project) = &self.here.project else {
            return;
        };
        let (id, turn) = (project.id.clone(), self.here.turn);
        self.with_store_or(
            name,
            move |store| work(store, &id),
            move |shell, result| {
                if shell.here.turn == turn {
                    then(shell, result);
                }
            },
        );
    }

    pub fn with_project<T: Send + 'static>(
        &mut self,
        name: &'static str,
        work: impl FnOnce(&Store, &str) -> cortex_core::Result<T> + Send + 'static,
        then: impl FnOnce(&mut Self, T) + Send + 'static,
    ) {
        self.with_project_or(name, work, |shell, result| match result {
            Ok(value) => then(shell, value),
            Err(why) => shell.say(problem(&why)),
        });
    }

    /// Read something of the open project for a page.
    pub fn read<T: Send + 'static>(
        &mut self,
        name: &'static str,
        place: fn(&mut Pages) -> &mut Found<T>,
        work: impl FnOnce(&Store, &str) -> cortex_core::Result<T> + Send + 'static,
    ) {
        let asked = place(&mut self.here.pages).ask();
        self.with_project_or(name, work, move |shell, result| {
            place(&mut shell.here.pages).take(asked, result);
        });
    }

    /// Read something that belongs to no project.
    pub fn read_any<T: Send + 'static>(
        &mut self,
        name: &'static str,
        place: fn(&mut State) -> &mut Found<T>,
        work: impl FnOnce(&Store) -> cortex_core::Result<T> + Send + 'static,
    ) {
        let asked = place(&mut self.here).ask();
        self.with_store_or(name, work, move |shell, result| {
            place(&mut shell.here).take(asked, result);
        });
    }
}

/// An error of the core for the screen.
pub fn problem(why: &str) -> String {
    const KNOWN: [(&str, &str); 4] = [
        ("Folder path is too long", "error.pathTooLong"),
        ("internal state lock was poisoned", "error.internal"),
        (
            "Revoke currently supports only OpenCode",
            "error.revokeOnly",
        ),
        ("Provide a symbol id or a file path", "error.symbolNeeded"),
    ];
    match KNOWN.iter().find(|(part, _)| why.contains(part)) {
        Some((_, key)) => t(key).to_string(),
        None => tf("error.unknown", &[&why]),
    }
}

pub fn ago(ms: i64) -> String {
    match u64::try_from((now_ms() - ms) / 1000).unwrap_or(0) {
        0..60 => t("app.justNow").to_string(),
        seconds => tf("app.ago", &[&words::duration(seconds)]),
    }
}

/// 12345 as 12.3K.
pub fn compact(n: i64) -> String {
    let size = n.unsigned_abs() as f64;
    let sign = if n < 0 { "-" } else { "" };
    let (value, unit) = match size {
        1_000_000.0.. => (size / 1.0e6, t("app.millions")),
        1_000.0.. => (size / 1.0e3, t("app.thousands")),
        _ => return format!("{sign}{size}"),
    };
    let digits = usize::from(value < 100.0);
    format!("{sign}{}{unit}", words::decimal(value, digits))
}

pub fn number(n: i64) -> String {
    let sign = if n < 0 { "-" } else { "" };
    format!("{sign}{}", words::number(n.unsigned_abs()))
}

pub const REGIONS: [(&str, Color); 7] = [
    ("prefrontal", Color::hex(0x8b5cf6)),
    ("frontal", Color::hex(0xf472b6)),
    ("temporal", Color::hex(0x22d3ee)),
    ("parietal", Color::hex(0x3b82f6)),
    ("occipital", Color::hex(0xf59e0b)),
    ("limbic", Color::hex(0xf43f5e)),
    ("cerebellum", Color::hex(0x10b981)),
];

pub fn region_color(region: &str) -> Color {
    let known = REGIONS.iter().find(|(name, _)| *name == region);
    look::seen(known.map_or(look::VIOLET, |(_, color)| *color))
}

pub fn status_color(status: &str) -> Color {
    match status {
        "verified" | "confirmed" | "validated" | "done" => look::GREEN,
        "retrieved" | "derived" | "indexed" | "current" => look::SKY,
        "accepted" | "in_progress" | "exploring" => look::VIOLET,
        "unverified" | "hypothesis" | "suspected" | "proposed" | "open" => look::AMBER,
        "parked" => Color::hex(0x94a3b8),
        _ => look::RED,
    }
}

/// The colored sign of a state with its word.
pub fn status(ui: &mut Ui, status: &str) {
    ui.horizontal(|ui| {
        look::dot(ui, status_color(status));
        look::small(ui, &words::named("status", status));
    });
}

fn load_boot(shell: &mut Shell) {
    let asked = shell.here.boot.ask();
    shell.with_store_or(
        "bootstrap",
        |store| {
            let boot = boot(store, env!("CARGO_PKG_VERSION"))?;
            Ok((boot, store.empty_projects()?))
        },
        move |shell, result| {
            let (result, empty) = match result {
                Ok((boot, empty)) => (Ok(boot), empty),
                Err(why) => (Err(why), Vec::new()),
            };
            shell.here.boot.take(asked, result);
            let Some(boot) = shell.here.boot.get() else {
                return;
            };
            let now = shell.here.project.as_ref().map(|p| p.id.clone());
            let next = match now {
                Some(now) => boot.projects.iter().find(|p| p.id == now),
                None => first_project(&boot.projects, &empty, shell.here.wanted.as_deref()),
            };
            match (next.or(boot.projects.first()), &shell.here.project) {
                (Some(next), Some(open)) if next.id == open.id => {
                    shell.here.project = Some(next.clone());
                }
                (Some(next), _) => use_project(shell, next.clone()),
                (None, _) => {}
            }
        },
    );
}

/// The project to begin with: the one of the last time, or the last one that
/// was worked on. An empty one, such as a folder inside of a project in which an
/// agent ran a command, steps back for the project around it, or for the next
/// one that holds something.
fn first_project<'a>(
    projects: &'a [Project],
    empty: &[String],
    wanted: Option<&str>,
) -> Option<&'a Project> {
    let holds = |p: &&Project| !empty.contains(&p.id);
    let Some(wanted) = projects.iter().find(|p| Some(p.id.as_str()) == wanted) else {
        return projects.iter().find(holds).or(projects.first());
    };
    let root = wanted.root_path.as_deref().map(Path::new);
    let around = |p: &&Project| {
        let outer = p.root_path.as_deref().filter(|r| !r.is_empty());
        root.zip(outer)
            .is_some_and(|(r, outer)| r.starts_with(outer))
    };
    if holds(&wanted) {
        return Some(wanted);
    }
    let mut outer: Vec<&Project> = projects.iter().filter(holds).filter(around).collect();
    outer.sort_by_key(|p| p.root_path.as_ref().map(String::len));
    Some(outer.pop().unwrap_or(wanted))
}

pub fn use_project(shell: &mut Shell, project: Project) {
    shell.keep("project", project.id.clone().into());
    let mine = &mut shell.here;
    mine.turn += 1;
    mine.pages = Pages::default();
    mine.waiting = (0, false);
    mine.project = Some(project);
    review::count(shell);
    if !shell.page.is_there() {
        opened(shell, shell.page);
    }
}

/// A project was opened by its path: it is on the list now.
pub fn project_opened(shell: &mut Shell, project: Project) {
    use_project(shell, project);
    load_boot(shell);
    shell.show(Page::Overview);
}

/// Something in the memory was changed: what is on the screen is read again.
pub fn changed(shell: &mut Shell) {
    review::count(shell);
    opened(shell, shell.page);
}

pub fn opened(shell: &mut Shell, page: Page) {
    if shell.here.boot.read.is_none() {
        // The first page comes with the project.
        if shell.here.boot.asked == 0 {
            load_boot(shell);
        }
        return;
    }
    match page {
        Page::Overview => {
            overview::load(shell);
            usage::watch(shell);
        }
        Page::Map => map::load(shell),
        Page::Ledger => {
            ledger::load(shell);
            review::load(shell);
        }
        Page::Lab => lab::load(shell),
        Page::Usage => {
            usage::load(shell);
            sessions::load(shell);
        }
        Page::Workspace => workspace::scan(shell),
        Page::Checkpoints => checkpoints::load(shell),
        Page::Tools => tools::load(shell),
        Page::Settings => settings::opened(shell),
        _ => {}
    }
}

pub fn images_lost(shell: &mut Shell) {
    map::images_lost(shell);
}

/// Which project, and the way to open another one.
pub fn choice(ui: &mut Ui, shell: &mut Shell) {
    let Some(boot) = shell.here.boot.get() else {
        return;
    };
    if boot.projects.is_empty() {
        return;
    }
    let mut names: Vec<&str> = boot.projects.iter().map(|p| p.name.as_str()).collect();
    names.push(t("project.add"));
    let open = shell.here.project.as_ref();
    let now = open.and_then(|open| boot.projects.iter().position(|p| p.id == open.id));
    let mut at = now.unwrap_or(0);
    let width = ui.available_width();
    if ComboBox::new(&mut at, &names).width(width).show(ui) {
        match boot.projects.get(at) {
            Some(project) if Some(at) != now => use_project(shell, project.clone()),
            Some(_) => {}
            None => shell.here.start.open = true,
        }
    }
    ui.space(4.0);
}

pub fn show(ctx: &mut Context, rect: Rect, shell: &mut Shell) {
    let page = shell.page;
    let needs_none = matches!(page, Page::Tools | Page::Settings | Page::Usage);
    if shell.here.project.is_none() && !needs_none {
        scrolls(ctx, rect, page, |ui| start::welcome(ui, shell));
    } else if page == Page::Map {
        map::show(ctx, rect, shell);
    } else {
        scrolls(ctx, rect, page, |ui| match page {
            Page::Overview => overview::show(ui, shell),
            Page::Ledger => ledger::show(ui, shell),
            Page::Lab => lab::show(ui, shell),
            Page::Usage => usage::show(ui, shell),
            Page::Workspace => workspace::show(ui, shell),
            Page::Checkpoints => checkpoints::show(ui, shell),
            Page::Tools => tools::show(ui, shell),
            _ => settings::show(ui, shell),
        });
    }
}

/// Windows over the page: opening a project, one memory, adding one, search.
pub fn windows(ctx: &mut Context, shell: &mut Shell) {
    if shell.page == Page::Ledger {
        review::keys(ctx, shell);
    }
    palette::shortcuts(ctx, shell);
    start::window(ctx, shell);
    memory::windows(ctx, shell);
    change::window(ctx, shell);
    checkpoints::window(ctx, shell);
    palette::show(ctx, shell);
}

pub fn is_covered(shell: &Shell) -> bool {
    let mine = &shell.here;
    let palette = &mine.palette;
    let pages = &mine.pages;
    mine.start.open
        || palette.open
        || palette.keys
        || pages.memory.is_open()
        || pages.change.is_open()
        || pages.checkpoints.asking
}

/// How many captures wait, for the menu; empty when none does.
pub fn waiting(shell: &Shell) -> String {
    let (count, more) = shell.here.waiting;
    match count {
        0 => String::new(),
        _ => format!("{}{}", number(count as i64), if more { "+" } else { "" }),
    }
}

/// The folder of the open project, when it has one.
pub fn root(shell: &Shell) -> Option<PathBuf> {
    let root = shell.here.project.as_ref()?.root_path.as_ref()?;
    Some(PathBuf::from(root)).filter(|p| !p.as_os_str().is_empty())
}

/// What the user set aside, and when it was: kept for each project.
pub fn kept_for(shell: &Shell, name: &str) -> serde_json::Value {
    match &shell.here.project {
        Some(project) => shell.kept(name)[&project.id].clone(),
        None => serde_json::Value::Null,
    }
}

pub fn keep_for(shell: &mut Shell, name: &str, value: serde_json::Value) {
    let Some(project) = &shell.here.project else {
        return;
    };
    let id = project.id.clone();
    let mut all = shell.kept(name).clone();
    if !all.is_object() {
        all = json!({});
    }
    all[id] = value;
    shell.keep(name, all);
}

/// Page title with a line that says what the page is for.
pub fn heading(ui: &mut Ui, title: &str, text: &str) {
    ui.scope(|ui| {
        ui.spacing = 2.0;
        ui.heading(title);
        look::note(ui, text);
    });
}

/// A number that matters, with its name.
pub fn figure(ui: &mut Ui, value: &str, title: &str, color: Color) {
    ui.scope(|ui| {
        ui.spacing = 0.0;
        let style = TextStyle::new(22.0).weight(Weight::Semibold);
        ui.styled_text(value, style, look::seen(color));
        look::small(ui, title);
    });
}

/// Several numbers next to each other.
pub fn figures(ui: &mut Ui, list: &[(String, &str, Color)]) {
    let columns = ((ui.available_width() / 150.0) as usize).clamp(1, list.len().max(1));
    for row in list.chunks(columns) {
        ui.grid(columns, 12.0, |ui, i| {
            if let Some((value, title, color)) = row.get(i) {
                figure(ui, value, title, *color);
            }
        });
    }
}

/// `{count}+` when a full page of answers may hide more.
pub fn at_least(n: usize, limit: usize) -> String {
    let plus = if n >= limit { "+" } else { "" };
    format!("{}{plus}", words::number(n as u64))
}

/// A count with the singular that some texts have under `KEYOne`.
pub fn counted(key: &str, n: u64) -> String {
    match words::find(&format!("{key}One")) {
        Some(_) if n == 1 => tf(&format!("{key}One"), &[&1]),
        _ => count(key, n),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(id: &str, root: &str) -> Project {
        Project {
            id: id.into(),
            name: id.into(),
            root_path: Some(root.into()),
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn an_empty_folder_of_a_project_steps_back_for_the_project() {
        let all = [
            project("core", "/w/cortex/crates/core"),
            project("home", "/w"),
            project("cortex", "/w/cortex"),
            project("lonely", "/elsewhere"),
        ];
        let empty = ["core".to_string(), "lonely".to_string()];
        let first = |wanted| first_project(&all, &empty, wanted).unwrap().id.as_str();
        assert_eq!(first(Some("core")), "cortex");
        // Nothing lies around it: the choice of the user stays.
        assert_eq!(first(Some("lonely")), "lonely");
        assert_eq!(first(Some("cortex")), "cortex");
        // A first start does not begin with an empty one.
        assert_eq!(first(None), "home");
        assert_eq!(first(Some("gone")), "home");
        assert!(first_project(&[], &[], None).is_none());
    }
}
