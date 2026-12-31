//! Opening a project folder, and what somebody sees who has none yet.

use std::path::{PathBuf, is_separator};

use cortex_core::Store;
use cortex_core::config::home_dir;
use cortex_core::model::Project;
use rust_glass::input::Key;
use rust_glass::prelude::*;
use serde_json::json;

use super::problem;
use crate::look;
use crate::shell::{Page, Shell};
use crate::words::{t, tf};

const RECENT: usize = 5;
const LONGEST: usize = 4096;

#[derive(Default)]
pub struct State {
    pub open: bool,
    path: String,
    wrong: String,
    busy: bool,
}

/// An absolute path, also with `~` for the home folder.
fn whole_path(typed: &str) -> Option<PathBuf> {
    let typed = typed.trim();
    if typed.contains(['\n', '\r', '\0']) {
        return None;
    }
    let path = match typed.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(is_separator) => {
            home_dir().join(rest.trim_start_matches(is_separator))
        }
        _ => PathBuf::from(typed),
    };
    path.is_absolute().then_some(path)
}

fn open_project(store: &Store, path: &std::path::Path) -> cortex_core::Result<Project> {
    let project = store.ensure_project_at(path)?;
    store.touch_project(&project.id)?;
    store.require_project(&project.id)
}

fn recent(shell: &Shell) -> Vec<String> {
    let list = shell.kept("recent").as_array().cloned();
    let list = list.unwrap_or_default().into_iter();
    list.filter_map(|p| p.as_str().map(str::to_string))
        .collect()
}

pub fn open(shell: &mut Shell, typed: &str) {
    let mine = &mut shell.here.start;
    mine.wrong.clear();
    if typed.trim().is_empty() {
        mine.wrong = t("error.pathEmpty").into();
        return;
    }
    if typed.trim().len() > LONGEST {
        mine.wrong = t("error.pathTooLong").into();
        return;
    }
    let Some(path) = whole_path(typed) else {
        mine.wrong = t("onboarding.pathInvalid").into();
        return;
    };
    mine.busy = true;
    let shown = path.display().to_string();
    shell.with_store_or(
        "open_project",
        move |store| open_project(store, &path),
        move |shell, result| {
            shell.here.start.busy = false;
            match result {
                Ok(project) => {
                    shell.here.start = State::default();
                    let mut list = recent(shell);
                    list.retain(|p| *p != shown);
                    list.insert(0, shown);
                    list.truncate(RECENT);
                    shell.keep("recent", json!(list));
                    shell.say(tf("project.added", &[&project.name]));
                    super::project_opened(shell, project);
                }
                Err(why) => shell.here.start.wrong = problem(&why),
            }
        },
    );
}

pub fn demo(shell: &mut Shell) {
    shell.with_store(
        "seed_demo",
        cortex_core::demo::seed_demo,
        |shell, project| {
            shell.say(t("project.demoLoaded"));
            super::project_opened(shell, project);
        },
    );
}

fn form(ui: &mut Ui, shell: &mut Shell) {
    let mine = &mut shell.here.start;
    let hint = t("project.pathPlaceholder");
    look::field(ui, t("project.pathLabel"), &mut mine.path, hint);
    if mine.wrong.is_empty() {
        look::small(ui, t("onboarding.pathHint"));
    } else {
        look::wrong(ui, &mine.wrong);
    }
    let (typed, busy) = (mine.path.clone(), mine.busy);
    ui.horizontal(|ui| {
        let text = if busy {
            t("project.opening")
        } else {
            t("project.open")
        };
        ui.add_enabled(!busy, |ui| {
            let enter = !typed.is_empty() && ui.ctx.input.key_once(Key::Enter);
            if look::main_button(ui, text) || enter {
                open(shell, &typed);
            }
        });
        if look::small_button(ui, t("app.browse")) {
            shell.pick_folder(t("project.addTitle"), |shell, path| {
                shell.here.start.path = path.display().to_string();
            });
        }
    });
    let recent = recent(shell);
    if !recent.is_empty() {
        look::small(ui, t("onboarding.recentTitle"));
        ui.spacing = 2.0;
        for path in recent {
            if look::row(ui, Icon::Folder, &path, false) {
                open(shell, &path);
            }
        }
    }
}

pub fn window(ctx: &mut Context, shell: &mut Shell) {
    let mut open = shell.here.start.open;
    let was = open;
    modal(ctx, Id::new("open project"), &mut open, 520.0, |ui| {
        look::title_text(ui, t("project.addTitle"));
        look::note(ui, t("project.addDesc"));
        form(ui, shell);
    });
    // A project that opened has closed the window itself.
    if was && !open {
        shell.here.start = State::default();
    }
}

/// Shown on every page that needs a project.
pub fn welcome(ui: &mut Ui, shell: &mut Shell) {
    if shell.here.boot.get().is_none() {
        let mut again = false;
        if let Some(Err(why)) = &shell.here.boot.read {
            look::section(ui, t("app.bootError"), |ui| {
                look::wrong(ui, why);
                look::note(ui, t("app.bootErrorHint"));
                look::copy_box(ui, "cortex doctor");
                again = look::main_button(ui, t("common.retry"));
            });
        } else {
            look::waits(ui);
        }
        if again {
            super::load_boot(shell);
        }
        return;
    }
    look::small(ui, t("onboarding.eyebrow"));
    super::heading(ui, t("onboarding.title"), t("onboarding.subtitle"));
    look::section(ui, t("onboarding.openTitle"), |ui| {
        look::note(ui, t("onboarding.openDesc"));
        form(ui, shell);
    });
    type Then = fn(&mut Shell);
    let cards: [(&str, &str, &str, Then); 2] = [
        (
            "onboarding.connectTitle",
            "onboarding.connectDesc",
            "onboarding.connectBtn",
            |shell| {
                shell.show(Page::Tools);
            },
        ),
        (
            "onboarding.demoTitle",
            "onboarding.demoDesc",
            "onboarding.demoBtn",
            demo,
        ),
    ];
    for (title, text, button, then) in cards {
        look::section(ui, t(title), |ui| {
            look::note(ui, t(text));
            if look::small_button(ui, t(button)) {
                then(shell);
            }
        });
    }
    look::small(ui, t("onboarding.localNote"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_paths_are_opened() {
        assert_eq!(whole_path(" ~/a "), Some(home_dir().join("a")));
        assert_eq!(whole_path("~"), Some(home_dir()));
        assert_eq!(whole_path("/a/b"), Some(PathBuf::from("/a/b")));
        assert_eq!(whole_path("a/b"), None);
        assert_eq!(whole_path("~x/a"), None);
        assert_eq!(whole_path("/a\n/b"), None);
    }
}
