//! Choosing a file or a folder of this computer. The kit has no such window,
//! and a file cannot be dropped into it under Wayland.

use std::path::{Path, PathBuf};

use cortex_core::config::home_dir;
use rust_glass::prelude::*;

use crate::look;
use crate::shell::Shell;
use crate::words::t;

type Then = Box<dyn FnOnce(&mut Shell, PathBuf)>;

struct Choice {
    title: String,
    folder: PathBuf,
    /// Name, and whether it is a folder.
    entries: Vec<(String, bool)>,
    problem: Option<String>,
    folders_only: bool,
    typed: String,
    dots: bool,
    then: Option<Then>,
}

#[derive(Default)]
pub struct Picking {
    choice: Option<Choice>,
    pub open: bool,
}

impl Choice {
    fn enter(&mut self, folder: PathBuf) {
        let read = std::fs::read_dir(&folder).map(|entries| {
            let entries = entries.filter_map(|entry| {
                let entry = entry.ok()?;
                let is_folder = std::fs::metadata(entry.path()).is_ok_and(|m| m.is_dir());
                // A name that is no text cannot be shown, so not chosen.
                Some((entry.file_name().into_string().ok()?, is_folder))
            });
            entries
                .filter(|(name, is_folder)| {
                    (self.dots || !name.starts_with('.')) && (*is_folder || !self.folders_only)
                })
                .collect::<Vec<_>>()
        });
        match read {
            Ok(mut entries) => {
                entries.sort_by_key(|(name, is_folder)| (!is_folder, name.to_lowercase()));
                self.entries = entries;
                self.typed = folder.display().to_string();
                self.folder = folder;
                self.problem = None;
            }
            Err(why) => self.problem = Some(why.to_string()),
        }
    }
}

impl Shell {
    pub fn pick_file(&mut self, title: &str, then: impl FnOnce(&mut Self, PathBuf) + 'static) {
        self.pick(title, false, Box::new(then));
    }

    pub fn pick_folder(&mut self, title: &str, then: impl FnOnce(&mut Self, PathBuf) + 'static) {
        self.pick(title, true, Box::new(then));
    }

    fn pick(&mut self, title: &str, folders_only: bool, then: Then) {
        // Where the last choice was made.
        let last = self.picking.choice.take().map(|c| c.folder);
        let folder = last.filter(|f| f.is_dir()).unwrap_or_else(home_dir);
        let mut choice = Choice {
            title: title.to_string(),
            folder: folder.clone(),
            entries: Vec::new(),
            problem: None,
            folders_only,
            typed: String::new(),
            dots: false,
            then: Some(then),
        };
        choice.enter(folder);
        self.picking = Picking {
            choice: Some(choice),
            open: true,
        };
    }
}

pub fn show(ctx: &mut Context, shell: &mut Shell) {
    const ROW: f32 = 34.0;
    let mut picking = std::mem::take(&mut shell.picking);
    let Some(choice) = &mut picking.choice else {
        return;
    };
    let mut chosen = None;
    let mut enter = None;
    let mut close = false;
    let height = (ctx.screen.height() - 330.0).clamp(120.0, 420.0);
    modal(ctx, Id::new("pick"), &mut picking.open, 560.0, |ui| {
        look::title_text(ui, &choice.title);
        ui.horizontal(|ui| {
            let up = Button::icon_only(Icon::ArrowUp).small();
            let up = ui.add(up);
            ui.ctx.access_label(up.id, t("app.up"));
            if up.clicked() {
                enter = choice.folder.parent().map(Path::to_path_buf);
            }
            Fill::new().show(ui, |ui| {
                let width = ui.available_width();
                let field = ui.add(TextEdit::new(&mut choice.typed).width(width));
                ui.ctx.access_label(field.id, t("path"));
            });
            if look::small_button(ui, t("app.go")) {
                let typed = PathBuf::from(choice.typed.trim());
                if typed.is_file() && !choice.folders_only {
                    chosen = Some(typed);
                } else {
                    enter = Some(typed);
                }
            }
        });
        if let Some(problem) = &choice.problem {
            look::wrong(ui, problem);
        }
        let count = choice.entries.len();
        if count == 0 {
            look::note(ui, t("folderEmpty"));
        }
        // Another folder begins at its top.
        ui.scope_id(Id::new(&choice.folder), |ui| {
            let list = ScrollArea::new().id("entries").height(height);
            list.show_rows(ui, ROW, count, |ui, seen| {
                ui.spacing = ROW - 32.0;
                for (name, is_folder) in &choice.entries[seen] {
                    let icon = if *is_folder { Icon::Folder } else { Icon::Copy };
                    if look::row(ui, icon, name, false) {
                        let path = choice.folder.join(name);
                        if *is_folder {
                            enter = Some(path);
                        } else {
                            chosen = Some(path);
                        }
                    }
                }
            });
        });
        look::line(
            ui,
            |ui| {
                let dots = Toggle::new(&mut choice.dots).label(t("app.dots"));
                if ui.add(dots).changed() {
                    enter = Some(choice.folder.clone());
                }
            },
            |ui| {
                close |= look::small_button(ui, t("cancel"));
                if choice.folders_only && look::main_button(ui, t("app.takeFolder")) {
                    chosen = Some(choice.folder.clone());
                }
            },
        );
    });
    if let Some(folder) = enter {
        choice.enter(folder);
    }
    if let Some(path) = chosen {
        picking.open = false;
        if let Some(then) = choice.then.take() {
            then(shell, path);
        }
    }
    picking.open &= !close;
    if shell.picking.choice.is_none() {
        shell.picking = picking;
    }
}

/// Where this computer keeps downloads.
pub fn downloads() -> PathBuf {
    let home = home_dir();
    let config =
        std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
    let dirs = std::fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
    let named = dirs.lines().find_map(|line| {
        let value = line.trim().strip_prefix("XDG_DOWNLOAD_DIR=")?;
        let value = value.trim_matches('"');
        Some(match value.strip_prefix("$HOME/") {
            Some(rest) => home.join(rest),
            None => PathBuf::from(value),
        })
    });
    let folder = named.unwrap_or_else(|| home.join("Downloads"));
    if folder.is_dir() { folder } else { home }
}

/// A name that is still free in a folder, also with `.zip` at its end.
pub fn free_name(folder: &Path, name: &str) -> String {
    let (stem, end) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    };
    let taken =
        |name: &str| folder.join(name).exists() || folder.join(format!("{name}.zip")).exists();
    let mut free = name.to_string();
    let mut n = 1;
    while taken(&free) {
        n += 1;
        free = format!("{stem} ({n}){end}");
    }
    free
}

/// Write a text as a new file among the downloads.
pub fn save_text(shell: &mut Shell, name: &str, text: &str) {
    let folder = shell.downloads.clone();
    let path = folder.join(free_name(&folder, name));
    match std::fs::write(&path, text) {
        Ok(()) => shell.say(crate::words::tf("app.savedAs", &[&path.display()])),
        Err(why) => shell.say(crate::words::tf("error.unknown", &[&why])),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_taken_name_gets_a_number() {
        let folder = tempfile::tempdir().unwrap();
        let free = |name| super::free_name(folder.path(), name);
        assert_eq!(free("a.txt"), "a.txt");
        std::fs::write(folder.path().join("a.txt"), "").unwrap();
        std::fs::write(folder.path().join("b.zip"), "").unwrap();
        assert_eq!(free("a.txt"), "a (2).txt");
        assert_eq!(free("b"), "b (2)");
        assert_eq!(free(".x"), ".x");
    }
}
