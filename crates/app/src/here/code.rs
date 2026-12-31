//! The index of the project's source code: what is in it, and searching it.

use cortex_core::Store;
use cortex_core::code_index::{CodeHit, CodeIndexStats, SkippedFile};
use rust_glass::input::Key;
use rust_glass::prelude::*;

use super::{Found, ago, number};
use crate::look;
use crate::shell::Shell;
use crate::words::{t, tf};

const KINDS: [&str; 11] = [
    "function",
    "method",
    "struct",
    "class",
    "interface",
    "enum",
    "type",
    "module",
    "trait",
    "constant",
    "macro",
];
const HITS: usize = 24;

#[derive(Default)]
pub struct State {
    stats: Found<CodeIndexStats>,
    query: String,
    /// 0 is any kind.
    kind: usize,
    path: String,
    hits: Option<Vec<CodeHit>>,
    /// Title, where it is from, and the text itself.
    text: Option<(String, String, String)>,
    report: String,
    skipped: (usize, Vec<SkippedFile>),
    busy: bool,
}

/// Bring the index up to date before a read. When that fails, a moved folder
/// or a busy database, the saved index is still worth showing; only an empty
/// one makes it an error.
pub fn refresh(store: &Store, project: &str) -> cortex_core::Result<()> {
    match store.auto_refresh_code(project) {
        Err(e) if store.code_stats(project).map_or(true, |s| s.files == 0) => Err(e),
        _ => Ok(()),
    }
}

pub fn load(shell: &mut Shell) {
    shell.read(
        "code_stats",
        |p| &mut p.code.stats,
        |store, project| store.code_stats(project),
    );
}

/// Work on the index; `then` gets what came out.
fn work<T: Send + 'static>(
    shell: &mut Shell,
    name: &'static str,
    work: impl FnOnce(&Store, &str) -> cortex_core::Result<T> + Send + 'static,
    then: impl FnOnce(&mut State, T) + Send + 'static,
) {
    shell.here.pages.code.busy = true;
    shell.with_project_or(name, work, |shell, result| {
        let mine = &mut shell.here.pages.code;
        mine.busy = false;
        match result {
            Ok(value) => then(mine, value),
            Err(why) => shell.say(super::problem(&why)),
        }
        load(shell);
    });
}

fn index(shell: &mut Shell) {
    work(
        shell,
        "code_index",
        |store, project| store.index_code(project),
        |mine, done| {
            let ms = done.duration_ms;
            mine.report = tf(
                "p3.code.indexDone",
                &[
                    &done.indexed_files,
                    &done.unchanged_files,
                    &done.removed_files,
                    &done.symbols,
                    &done.edges,
                    &ms,
                ],
            );
            if done.truncated {
                mine.report += &format!(" {}", t("p3.code.truncated"));
            }
            mine.skipped = (done.skipped_files, done.skipped);
        },
    );
}

fn search(shell: &mut Shell) {
    let mine = &mut shell.here.pages.code;
    let query = mine.query.trim().to_string();
    if query.is_empty() || mine.busy {
        return;
    }
    mine.text = None;
    let kind = mine.kind.checked_sub(1).map(|at| KINDS[at]);
    let path = Some(mine.path.trim().to_string()).filter(|p| !p.is_empty());
    work(
        shell,
        "code_search",
        move |store, project| {
            refresh(store, project)?;
            Ok(store
                .find_code(project, &query, kind, path.as_deref(), HITS)?
                .hits)
        },
        |mine, hits| mine.hits = Some(hits),
    );
}

fn outline(shell: &mut Shell) {
    let path = shell.here.pages.code.path.trim().to_string();
    let path = Some(path).filter(|p| !p.is_empty());
    let about = path.clone().unwrap_or_default();
    work(
        shell,
        "code_outline",
        move |store, project| {
            refresh(store, project)?;
            store.code_outline(project, path.as_deref(), 80)
        },
        |mine, text| mine.text = Some((t("p3.code.outlineTitle").into(), about, text)),
    );
}

fn read(shell: &mut Shell, id: String) {
    work(
        shell,
        "code_read",
        move |store, project| store.read_code_symbol(project, &id),
        |mine, block| {
            let name = if block.name.is_empty() {
                &block.file_path
            } else {
                &block.name
            };
            let title = format!("{} {name}", block.kind);
            let place = format!(
                "{}:{}-{}",
                block.file_path, block.start_line, block.end_line
            );
            mine.text = Some((title, format!("{place} · {}", block.lang), block.body));
        },
    );
}

fn references(shell: &mut Shell, id: String, name: String) {
    work(
        shell,
        "code_refs",
        move |store, project| {
            refresh(store, project)?;
            store.code_references(project, &id, 40)
        },
        move |mine, text| mine.text = Some((t("p3.code.refsTitle").into(), name, text)),
    );
}

/// The core gives the reason in English; an unknown one is shown as it is.
fn reason(why: &str) -> String {
    if let Some(limit) = why
        .strip_prefix("larger than ")
        .and_then(|w| w.split(" KB").next())
    {
        return tf("p3.code.skip.large", &[&limit]);
    }
    let key = match why {
        "empty" => "p3.code.skip.empty",
        "not UTF-8 text" => "p3.code.skip.text",
        "cannot be read" => "p3.code.skip.read",
        "inside the Cortex data directory" => "p3.code.skip.data",
        "path contains '..'" => "p3.code.skip.name",
        _ if why.starts_with("control character") => "p3.code.skip.name",
        _ => return why.to_string(),
    };
    t(key).to_string()
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    if shell.here.project.is_none() {
        look::section(ui, t("p3.tab.code"), |ui| {
            look::note(ui, t("p3.code.needProject"));
        });
        return;
    }
    let mut again = false;
    let stats = shell.here.pages.code.stats.draw(ui, &mut again);
    if again {
        load(shell);
    }
    let Some(stats) = stats else { return };
    numbers(ui, shell, &stats);
    form(ui, shell);
    if let Some((title, about, text)) = &shell.here.pages.code.text {
        let mut close = false;
        look::card(
            ui,
            title,
            |ui| close = look::small_button(ui, t("common.close")),
            |ui| {
                look::small(ui, about);
                look::pre(ui, "code", text);
            },
        );
        if close {
            shell.here.pages.code.text = None;
        }
    }
    hits(ui, shell);
}

fn numbers(ui: &mut Ui, shell: &mut Shell, stats: &CodeIndexStats) {
    let busy = shell.here.pages.code.busy;
    let mut go = false;
    look::card(
        ui,
        t("p3.tab.code"),
        |ui| {
            if busy {
                ui.spinner();
            }
            ui.add_enabled(!busy, |ui| {
                go = look::main_button(ui, t("p3.code.indexNow"))
            });
        },
        |ui| {
            look::note(ui, t("p3.code.desc"));
            super::figures(
                ui,
                &[
                    (number(stats.files), t("p3.code.statFiles"), look::SKY),
                    (
                        number(stats.symbols),
                        t("p3.code.statSymbols"),
                        look::VIOLET,
                    ),
                    (number(stats.edges), t("p3.code.statEdges"), look::GREEN),
                    (number(stats.lines), t("p3.code.statLines"), look::AMBER),
                    (number(stats.tokens), t("p3.code.statTokens"), look::VIOLET),
                ],
            );
            let last = stats.last_indexed_at.map(ago);
            let about = stats.languages.iter().cloned().chain(last);
            look::small(ui, &about.collect::<Vec<_>>().join(" · "));
            let mine = &shell.here.pages.code;
            if !mine.report.is_empty() {
                look::small(ui, &mine.report);
            }
            let (count, files) = &mine.skipped;
            if *count > 0 {
                ui.collapsing(&tf("p3.code.skipped", &[count]), |ui| {
                    for file in files {
                        look::small(ui, &format!("{} {}", file.path, reason(&file.reason)));
                    }
                });
            }
        },
    );
    if go {
        index(shell);
    }
}

fn form(ui: &mut Ui, shell: &mut Shell) {
    let mut find = false;
    let mut all = false;
    look::panel(ui, |ui| {
        let mine = &mut shell.here.pages.code;
        look::search(ui, t("p3.code.searchPlaceholder"), &mut mine.query);
        find = ui.ctx.ime_area.is_some() && ui.ctx.input.key_once(Key::Enter);
        ui.grid(2, 14.0, |ui, i| {
            if i == 0 {
                let mut names = vec![t("p3.code.anyKind")];
                names.extend(KINDS);
                look::choose(ui, t("p3.code.kind"), &mut mine.kind, &names);
            } else {
                look::field(
                    ui,
                    t("p3.code.pathPlaceholder"),
                    &mut mine.path,
                    "crates/core",
                );
            }
        });
        let busy = mine.busy;
        ui.add_enabled(!busy, |ui| {
            ui.horizontal(|ui| {
                find |= look::main_button(ui, t("p3.code.searchBtn"));
                all = look::small_button(ui, t("p3.code.outlineBtn"));
            });
        });
        look::small(ui, t("p3.code.hint"));
    });
    if find {
        search(shell);
    } else if all {
        outline(shell);
    }
}

fn hits(ui: &mut Ui, shell: &mut Shell) {
    enum Then {
        Read(String),
        References(String, String),
    }
    let Some(hits) = &shell.here.pages.code.hits else {
        return;
    };
    let mut then = None;
    look::section(ui, &tf("p3.code.results", &[&hits.len()]), |ui| {
        if hits.is_empty() {
            look::note(ui, t("p3.code.noResults"));
        }
        for hit in hits {
            let symbol = &hit.symbol;
            let name = match &symbol.parent {
                Some(parent) => format!("{parent}.{}", symbol.name),
                None => symbol.name.clone(),
            };
            let place = format!(
                "{}:{}-{}",
                symbol.file_path, symbol.start_line, symbol.end_line
            );
            ui.separator();
            look::line(
                ui,
                |ui| {
                    look::strong(ui, &name);
                    look::small(ui, &format!("{} · {place}", symbol.kind));
                    look::small(ui, &symbol.signature);
                    if let Some(why) = &hit.why {
                        look::small(ui, &tf("p3.code.why", &[why]));
                    }
                },
                |ui| {
                    if look::small_button(ui, t("p3.code.read")) {
                        then = Some(Then::Read(symbol.id.clone()));
                    }
                    if look::small_button(ui, t("p3.code.refs")) {
                        then = Some(Then::References(symbol.id.clone(), name.clone()));
                    }
                    if look::small_button(ui, t("p3.code.copyId")) {
                        ui.ctx.copy_text(&symbol.id);
                    }
                },
            );
        }
    });
    match then {
        Some(Then::Read(id)) => read(shell, id),
        Some(Then::References(id, name)) => references(shell, id, name),
        None => {}
    }
}
