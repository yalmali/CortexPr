//! The files of the server, as in a file manager.

use std::fs::File;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cortex_link::client::Client;
use cortex_link::files::{decode, encode};
use cortex_link::folders::{self, Sum};
use rust_glass::prelude::*;
use serde_json::{Value, json};

use crate::look;
use crate::pick;
use crate::shell::{Page, Refused, Shell, ask_server};
use crate::value::Read;
use crate::when::when;
use crate::words::{self, number, size, t, tf};
use crate::work::Teller;

const SORTS: [&str; 4] = ["name", "modified-", "modified", "size-"];

/// What is shown: a folder, results of a search, or the trash.
#[derive(Clone, Default)]
pub struct Place {
    /// As the server writes it, so that every name survives.
    path: String,
    sort: usize,
    dots: bool,
    trash: bool,
    wanted: String,
    inside: bool,
    from: usize,
}

#[cfg(test)]
impl Place {
    /// A folder, named as the server writes it.
    pub fn at(path: String) -> Self {
        Self {
            path,
            ..Default::default()
        }
    }
}

#[derive(Default)]
struct Transfer {
    id: u64,
    name: String,
    down: bool,
    /// On this computer: the file to send, or the folder to write into.
    local: PathBuf,
    /// On the server: the folder to write into, or the file to fetch.
    far: String,
    replace: bool,
    /// With everything below it.
    folder: bool,
    /// Its place on the server is written into the message to the agent.
    named: bool,
    size: u64,
    have: u64,
    stop: Arc<AtomicBool>,
    end: Option<Result<Done, Refused>>,
}

/// Where it is now, and for a folder what became of its files.
#[derive(Clone)]
struct Done {
    place: String,
    sum: Option<Sum>,
}

#[derive(Default)]
pub struct State {
    pub place: Place,
    shown: Option<Arc<Value>>,
    /// Path of the entry whose actions are open.
    chosen: Option<String>,
    preview: Option<Arc<Value>>,
    typed: String,
    transfers: Vec<Transfer>,
    next: u64,
    copies: Option<Arc<Value>>,
    watching: bool,
    /// Raised with each request, so that a late answer to an earlier one does
    /// not replace a later one.
    asked: u64,
}

/// Load a place; if that fails the old one stays.
pub fn go(shell: &mut Shell, next: Place) {
    let wanted = encode(&next.wanted);
    let sort = SORTS[next.sort];
    let path = if next.trash {
        "/api/files/trash".to_string()
    } else if next.wanted.is_empty() {
        format!(
            "/api/files?path={}&sort={}&turned={}&dots={}&from={}",
            next.path,
            sort.trim_end_matches('-'),
            sort.ends_with('-'),
            next.dots,
            next.from
        )
    } else if next.inside {
        format!("/api/files/search?path={}&text={wanted}", next.path)
    } else {
        format!("/api/files/find?path={}&name={wanted}", next.path)
    };
    shell.there.files.asked += 1;
    let asked = shell.there.files.asked;
    shell.call("GET", path, Value::Null, move |shell, mut found| {
        let mine = &mut shell.there.files;
        if mine.asked != asked {
            return;
        }
        if let Some(hits) = found["hits"].as_array() {
            let entries = hits.iter().map(|hit| {
                let mut entry = hit["entry"].clone();
                entry["line"] = hit["line"].clone();
                entry["text"] = hit["text"].clone();
                entry
            });
            found["entries"] = entries.collect::<Vec<_>>().into();
        }
        if next.from > 0
            && let Some(before) = &mine.shown
        {
            let all = before.list("entries").iter().chain(found.list("entries"));
            found["entries"] = all.cloned().collect::<Vec<_>>().into();
        }
        let entries = found.list("entries");
        if !entries
            .iter()
            .any(|e| Some(e.text("path")) == mine.chosen.as_deref())
        {
            mine.chosen = None;
            mine.preview = None;
        }
        mine.typed.clone_from(&next.wanted);
        mine.place = Place {
            path: found["path"].as_str().unwrap_or(&next.path).to_string(),
            from: 0,
            ..next
        };
        mine.shown = Some(Arc::new(found));
    });
}

fn again(shell: &mut Shell) {
    go(shell, shell.there.files.place.clone());
}

fn enter(shell: &mut Shell, path: &str) {
    let place = Place {
        path: path.to_string(),
        trash: false,
        wanted: String::new(),
        ..shell.there.files.place.clone()
    };
    go(shell, place);
}

fn change(shell: &mut Shell, what: &str, body: Value) {
    let path = format!("/api/files/{what}");
    shell.call("POST", path, body, |shell, _| again(shell));
}

fn choose(shell: &mut Shell, entry: &Value) {
    let mine = &mut shell.there.files;
    let path = entry.text("path").to_string();
    mine.preview = None;
    if mine.chosen.as_ref() == Some(&path) {
        mine.chosen = None;
        return;
    }
    mine.chosen = Some(path.clone());
    if entry.text("kind") != "file" {
        return;
    }
    let ask = format!("/api/files/text?path={path}");
    shell.call_or("GET", ask, Value::Null, move |shell, text| {
        let mine = &mut shell.there.files;
        if mine.chosen.as_ref() == Some(&path) {
            mine.preview = Some(Arc::new(text.unwrap_or_default()));
        }
    });
}

pub fn download(shell: &mut Shell, path: &str, folder: bool) {
    let near = shell.downloads.clone();
    let name = decode(path);
    let name = name.trim_end_matches('/').rsplit('/').next();
    let name = name.filter(|n| !n.is_empty()).unwrap_or("server");
    let name = pick::free_name(&near, name);
    add(
        shell,
        Transfer {
            name,
            down: true,
            local: near,
            far: path.to_string(),
            folder,
            ..Transfer::default()
        },
    );
}

/// Send files and folders of this computer into the folder that is open.
pub fn send_files(shell: &mut Shell, files: Vec<PathBuf>) {
    let folder = shell.there.files.place.path.clone();
    send_into(shell, files, folder, false);
}

/// Choose files and folders for the agent. They go into the home folder of the
/// server, and the message says where they are.
pub fn send_with_message(shell: &mut Shell) {
    shell.pick_many(t("app.sendFiles"), |shell, files| {
        shell.call("GET", "/api/files", Value::Null, |shell, home| {
            send_into(shell, files, home.text("path").to_string(), true);
        });
    });
}

pub fn send_into(shell: &mut Shell, files: Vec<PathBuf>, far: String, named: bool) {
    for file in files {
        let name = file
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string);
        let meta = std::fs::metadata(&file).ok();
        let meta = meta.filter(|m| m.is_file() || m.is_dir());
        match (name, meta) {
            (Some(name), Some(meta)) => {
                let next = Transfer {
                    name,
                    local: file,
                    far: far.clone(),
                    folder: meta.is_dir(),
                    named,
                    size: if meta.is_dir() { 0 } else { meta.len() },
                    ..Transfer::default()
                };
                add(shell, next);
            }
            _ => shell.say(t("fileErrors.wrong_kind")),
        }
    }
}

fn add(shell: &mut Shell, next: Transfer) {
    let mine = &mut shell.there.files;
    mine.next += 1;
    mine.transfers.push(Transfer {
        id: mine.next,
        have: 0,
        stop: Arc::default(),
        end: None,
        ..next
    });
    if mine.transfers.iter().filter(|t| t.end.is_none()).count() == 1 {
        start(shell);
    }
}

/// Begin the next transfer. They go one after the other: together they would
/// only share the same line.
fn start(shell: &mut Shell) {
    let next = shell.there.files.transfers.iter().find(|t| t.end.is_none());
    let Some(next) = next else { return };
    let (id, stop, down) = (next.id, next.stop.clone(), next.down);
    let (name, local, far) = (next.name.clone(), next.local.clone(), next.far.clone());
    let (size, replace, folder) = (next.size, next.replace, next.folder);
    let teller = shell.work.teller();
    shell.with_server(
        move |client| {
            if folder && !down {
                let size = folders::measure(&local);
                teller.tell(move |shell| {
                    let list = &mut shell.there.files.transfers;
                    if let Some(transfer) = list.iter_mut().find(|t| t.id == id) {
                        transfer.size = size;
                    }
                });
            }
            let mut progress = progress(teller, id, stop);
            Ok(if folder {
                carry(client, &name, &local, &far, down, replace, &mut progress)
            } else if down {
                receive(client, &name, &local, &far, &mut progress)
            } else {
                send(client, &name, &local, &far, size, replace, &mut progress)
            })
        },
        move |shell, end| {
            let mine = &mut shell.there.files;
            if let Some(transfer) = mine.transfers.iter_mut().find(|t| t.id == id) {
                transfer.end = Some(end.and_then(|e| e));
                if let (true, Some(Ok(done))) = (transfer.named, &transfer.end) {
                    let draft = &mut shell.there.chat.draft;
                    if !draft.is_empty() && !draft.ends_with('\n') {
                        draft.push('\n');
                    }
                    draft.push_str(&done.place);
                    draft.push('\n');
                }
            }
            let place = &mine.place;
            if !down && shell.page == Page::Files && !place.trash && place.wanted.is_empty() {
                again(shell);
            }
            start(shell);
        },
    );
}

/// Tells the window how far a transfer is, but not for every piece.
fn progress(teller: Teller, id: u64, stop: Arc<AtomicBool>) -> impl FnMut(u64) -> bool {
    let mut told = Instant::now();
    move |have| {
        if told.elapsed() > Duration::from_millis(120) {
            told = Instant::now();
            teller.tell(move |shell| {
                let list = &mut shell.there.files.transfers;
                if let Some(transfer) = list.iter_mut().find(|t| t.id == id) {
                    transfer.have = have;
                }
            });
        }
        !stop.load(Ordering::Relaxed)
    }
}

fn broke(why: &cortex_core::CortexError) -> Refused {
    let detail = why.to_string();
    let code = if detail.ends_with("stopped") {
        "stopped"
    } else {
        ""
    };
    Refused {
        code: code.into(),
        detail,
    }
}

fn receive(
    client: &Client,
    name: &str,
    folder: &std::path::Path,
    path: &str,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<Done, Refused> {
    let body = json!({ "path": path });
    let made = ask_server(client, "POST", "/api/files/download", &body)?;
    let done = client.receive(made.text("ticket"), name, folder, progress);
    done.map(|path| Done {
        place: path.display().to_string(),
        sum: None,
    })
    .map_err(|e| broke(&e))
}

/// A folder with everything below it, to the server or back.
fn carry(
    client: &Client,
    name: &str,
    local: &std::path::Path,
    far: &str,
    down: bool,
    replace: bool,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<Done, Refused> {
    let done = if down {
        let target = local.join(name);
        let got = client.receive_folder(far, &target, progress);
        got.map(|sum| (target.display().to_string(), sum))
    } else {
        let sent = client.send_folder(local, far, replace, progress);
        sent.map(|(place, sum)| (decode(&place), sum))
    };
    done.map(|(place, sum)| Done {
        place,
        sum: Some(sum),
    })
    .map_err(|e| broke(&e))
}

fn send(
    client: &Client,
    name: &str,
    file: &std::path::Path,
    folder: &str,
    size: u64,
    replace: bool,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<Done, Refused> {
    let body = json!({ "folder": folder, "name": name, "size": size, "replace": replace });
    let up = ask_server(client, "POST", "/api/files/upload", &body)?;
    let mut file = File::open(file).map_err(|e| broke(&e.into()))?;
    let done = client.send_pieces(&mut file, up, progress);
    let folder = decode(folder);
    done.map(|()| Done {
        place: format!("{}/{name}", folder.trim_end_matches('/')),
        sum: None,
    })
    .map_err(|e| broke(&e))
}

fn copy(shell: &mut Shell, input: Value) {
    shell.call("POST", "/api/files/copy", input, |shell, _| {
        if !std::mem::replace(&mut shell.there.files.watching, true) {
            watch_copies(shell, 0);
        }
    });
}

/// Ask how far the copies on the server are, as long as one runs.
fn watch_copies(shell: &mut Shell, before: usize) {
    shell.call_or(
        "GET",
        "/api/files/copies",
        Value::Null,
        move |shell, found| {
            let Ok(found) = found else {
                shell.there.files.watching = false;
                return;
            };
            let copies = found.list("copies").iter();
            let runs = copies.filter(|c| c.text("state") == "running").count();
            shell.there.files.copies = Some(Arc::new(found));
            if runs < before && shell.page == Page::Files {
                again(shell);
            }
            if runs == 0 {
                shell.there.files.watching = false;
                return;
            }
            shell.work.run(
                || std::thread::sleep(Duration::from_millis(700)),
                move |shell, ()| watch_copies(shell, runs),
            );
        },
    );
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    transfers(ui, shell);
    let Some(shown) = shell.there.files.shown.clone() else {
        look::waits(ui);
        return;
    };
    let place = shell.there.files.place.clone();
    look::panel(ui, |ui| {
        if place.trash {
            look::line(
                ui,
                |ui| look::title_text(ui, t("trash")),
                |ui| {
                    if look::small_button(ui, t("back")) {
                        enter(shell, &place.path);
                    }
                },
            );
            look::note(ui, t("trashText"));
            thrown(ui, shell, &shown);
            return;
        }
        path_line(ui, shell, &place);
        toolbar(ui, shell, &place);
        let entries = shown.list("entries");
        if !place.wanted.is_empty() {
            let key = if shown.is("whole") {
                "found"
            } else {
                "found.no"
            };
            ui.label(&tf(key, &[&entries.len()]));
        }
        if entries.is_empty() {
            let key = match (place.wanted.is_empty(), place.inside) {
                (true, _) => "folderEmpty",
                (_, true) => "nothingInside",
                _ => "nothingFound",
            };
            look::note(ui, t(key));
        }
        for (i, entry) in entries.iter().enumerate() {
            ui.separator();
            ui.scope_id(Id::new("entry").with(i), |ui| {
                ui.spacing = 6.0;
                entry_row(ui, shell, &place, entry);
            });
        }
        below(ui, shell, &place, &shown);
    });
}

fn below(ui: &mut Ui, shell: &mut Shell, place: &Place, shown: &Value) {
    let have = shown.list("entries").len();
    let more = shown.count("total").saturating_sub(have as u64);
    let hidden = shown.count("hidden");
    ui.horizontal(|ui| {
        if place.wanted.is_empty()
            && more > 0
            && look::small_button(ui, &tf("moreFiles", &[&number(more)]))
        {
            let from = have;
            go(
                shell,
                Place {
                    from,
                    ..place.clone()
                },
            );
        }
        if hidden > 0 || (place.dots && place.wanted.is_empty()) {
            let text = if place.dots {
                t("hideDots").to_string()
            } else {
                tf("showDots", &[&hidden])
            };
            if look::small_button(ui, &text) {
                let dots = !place.dots;
                go(
                    shell,
                    Place {
                        dots,
                        ..place.clone()
                    },
                );
            }
        }
    });
    if let Some(free) = shown["free"].as_u64() {
        look::small(ui, &tf("freeSpace", &[&size(free)]));
    }
}

fn path_line(ui: &mut Ui, shell: &mut Shell, place: &Place) {
    ui.horizontal(|ui| {
        ui.spacing = 2.0;
        if ui.add(Button::new("/").small().plain()).clicked() {
            enter(shell, "/");
        }
        let mut path = String::new();
        for part in place.path.split('/').filter(|p| !p.is_empty()) {
            path = format!("{path}/{part}");
            let name = decode(part);
            let step = Button::new(&name).small().plain();
            if ui.add(step.id(Id::new("step").with(&path))).clicked() {
                enter(shell, &path);
            }
        }
    });
}

fn toolbar(ui: &mut Ui, shell: &mut Shell, place: &Place) {
    ui.horizontal(|ui| {
        if look::main_button(ui, t("app.sendFiles")) {
            shell.pick_many(t("app.sendFiles"), send_files);
        }
        if look::small_button(ui, t("newFolder")) {
            let folder = place.path.clone();
            shell.prompt(t("folderName"), "", t("save"), move |shell, name| {
                change(shell, "folder", json!({ "folder": folder, "name": name }));
            });
        }
        if look::small_button(ui, t("trash")) {
            let trash = true;
            go(
                shell,
                Place {
                    trash,
                    ..place.clone()
                },
            );
        }
        let names = SORTS.map(|s| words::find(&format!("sorts.{s}")).unwrap_or(s));
        let mut sort = place.sort;
        if ComboBox::new(&mut sort, &names).show(ui) {
            go(
                shell,
                Place {
                    sort,
                    ..place.clone()
                },
            );
        }
    });
    ui.horizontal(|ui| {
        use rust_glass::input::Key;
        let field = Fill::new().min(160.0).show(ui, |ui| {
            let mine = &mut shell.there.files.typed;
            let width = ui.available_width();
            ui.add(
                TextEdit::new(mine)
                    .width(width)
                    .search()
                    .hint(t("findHere")),
            )
        });
        ui.ctx.access_label(field.id, t("findHere"));
        let enter = field.focused && ui.ctx.input.key(Key::Enter);
        let mut inside = usize::from(place.inside);
        let names = [t("inNames"), t("inContents")];
        if ComboBox::new(&mut inside, &names).show(ui) {
            shell.there.files.place.inside = inside == 1;
        }
        if look::small_button(ui, t("findIt")) || enter {
            let wanted = shell.there.files.typed.trim().to_string();
            shell.say(t("searching"));
            let inside = inside == 1;
            go(
                shell,
                Place {
                    wanted,
                    inside,
                    ..place.clone()
                },
            );
        }
    });
}

fn icon(entry: &Value) -> Icon {
    match entry.text("kind") {
        "folder" => Icon::Folder,
        "link" => Icon::Link,
        "file" => Icon::Copy,
        _ => Icon::Gear,
    }
}

fn entry_row(ui: &mut Ui, shell: &mut Shell, place: &Place, entry: &Value) {
    let name = entry.text("name");
    let folder = entry.text("kind") == "folder" || entry.is("leadsToFolder");
    let open = shell.there.files.chosen.as_deref() == Some(entry.text("path"));
    let mut about = Vec::new();
    if entry.text("kind") == "file" {
        about.push(size(entry.count("size")));
    }
    about.push(when(entry.whole("modified")));
    if !place.wanted.is_empty() {
        about.push(decode(entry.text("path")));
    }
    let mut toggle = false;
    let mut into = false;
    let mut more = false;
    look::line(
        ui,
        |ui| {
            if look::row(ui, icon(entry), name, false) {
                into = folder;
                toggle = !folder;
            }
            look::small(ui, &about.join(" · "));
        },
        |ui| {
            let button = ui.add(Button::icon_only(Icon::Ellipsis).small());
            ui.ctx.access_label(button.id, tf("actionsOf", &[&name]));
            more = button.clicked();
        },
    );
    if into {
        enter(shell, entry.text("path"));
    } else if toggle || more {
        choose(shell, entry);
    }
    if entry.whole("line") > 0 {
        let line = tf("lineNumber", &[&entry.whole("line")]);
        ui.label(&format!("{line} {}", entry.text("text")));
    }
    if open {
        actions(ui, shell, place, entry);
        preview(ui, shell, entry);
    }
}

fn actions(ui: &mut Ui, shell: &mut Shell, place: &Place, entry: &Value) {
    let path = entry.text("path").to_string();
    let name = entry.text("name").to_string();
    let here = decode(&place.path);
    let kind = entry.text("kind");
    ui.horizontal(|ui| {
        if kind == "file" && look::main_button(ui, t("download")) {
            download(shell, &path, false);
        }
        if kind == "folder" && look::main_button(ui, t("download")) {
            download(shell, &path, true);
        }
        if kind == "folder" && look::small_button(ui, t("downloadZip")) {
            download(shell, &path, false);
        }
        if look::small_button(ui, t("rename")) {
            let path = path.clone();
            shell.prompt(
                tf("newName", &[&name]),
                &name,
                t("rename"),
                move |shell, name| {
                    change(shell, "rename", json!({ "path": path, "name": name }));
                },
            );
        }
        if look::small_button(ui, t("move")) {
            let (path, name) = (path.clone(), name.clone());
            shell.prompt(
                tf("moveTo", &[&name]),
                &here,
                t("move"),
                move |shell, folder| {
                    move_to(
                        shell,
                        json!({ "path": path, "name": name, "folder": encode(&folder) }),
                    );
                },
            );
        }
        if look::small_button(ui, t("copy")) {
            let (path, name, here) = (path.clone(), name.clone(), here.clone());
            shell.prompt(tf("copyTo", &[&name]), &here, t("copy"), {
                let here = here.clone();
                move |shell, folder| {
                    let target = encode(&folder);
                    if folder != here {
                        let input = json!({ "path": path, "name": name, "folder": target });
                        return copy(shell, input);
                    }
                    let title = tf("newName", &[&name]);
                    let copied = tf("copyName", &[&name]);
                    shell.prompt(title, copied, t("copy"), move |shell, name| {
                        copy(
                            shell,
                            json!({ "path": path, "name": name, "folder": target }),
                        );
                    });
                }
            });
        }
        if look::danger_button(ui, t("toTrash")) {
            throw_away(shell, path.clone(), name.clone());
        }
    });
    let mut about = tf("rights", &[&format!("{:03o}", entry.count("mode"))]);
    if !entry.text("target").is_empty() {
        about = format!("{about} · → {}", entry.text("target"));
    }
    look::small(ui, &about);
}

fn move_to(shell: &mut Shell, target: Value) {
    let input = target.clone();
    shell.call_or(
        "POST",
        "/api/files/rename",
        input,
        |shell, moved| match moved {
            Ok(_) => again(shell),
            // Another disk has to get a copy first.
            Err(why) if why.code == "other_disk" => {
                let mut target = target;
                target["move"] = true.into();
                copy(shell, target);
            }
            Err(why) => shell.say(why.words()),
        },
    );
}

fn throw_away(shell: &mut Shell, path: String, name: String) {
    let input = json!({ "path": path });
    shell.call_or(
        "POST",
        "/api/files/trash",
        input,
        move |shell, thrown| match thrown {
            Ok(_) => {
                shell.say(tf("thrown", &[&name]));
                again(shell);
            }
            Err(why) if why.code == "no_trash" => {
                let question = format!("{} {}", why.words(), tf("deleteForGood", &[&name]));
                shell.confirm(question, t("deleteNow"), move |shell| {
                    change(shell, "delete", json!({ "path": path }));
                });
            }
            Err(why) => shell.say(why.words()),
        },
    );
}

fn preview(ui: &mut Ui, shell: &Shell, entry: &Value) {
    if entry.text("kind") != "file" {
        return;
    }
    let Some(preview) = &shell.there.files.preview else {
        ui.spinner();
        return;
    };
    match preview["text"].as_str() {
        None => {
            look::note(ui, t("noPreview"));
        }
        Some(text) => {
            look::pre(ui, "preview", text);
            if !preview.is("whole") {
                look::note(ui, t("onlyBeginning"));
            }
        }
    }
}

fn thrown(ui: &mut Ui, shell: &mut Shell, shown: &Value) {
    let things = shown.list("things");
    if things.is_empty() {
        look::note(ui, t("trashEmpty"));
    }
    for thing in things {
        ui.separator();
        let path = thing.text("path").to_string();
        let name = match thing.text("from") {
            "" => decode(&path),
            from => from.to_string(),
        };
        let mut about = thing.text("deleted").replace('T', " ");
        if !thing.is("folder") {
            about = format!("{about} · {}", size(thing.count("size")));
        }
        look::line(
            ui,
            |ui| {
                ui.label(&name);
                look::small(ui, &about);
            },
            |ui| {
                if look::small_button(ui, t("restore")) {
                    change(shell, "trash/restore", json!({ "path": path }));
                }
                if look::danger_button(ui, t("deleteNow")) {
                    let question = tf("deleteForGood", &[&name]);
                    let path = path.clone();
                    shell.confirm(question, t("deleteNow"), move |shell| {
                        change(shell, "trash/delete", json!({ "path": path }));
                    });
                }
            },
        );
    }
}

fn share(have: u64, size: u64) -> f64 {
    have as f64 / size.max(1) as f64
}

/// What moves between the two computers, and what the server copies itself.
pub fn transfers(ui: &mut Ui, shell: &mut Shell) {
    let copies = shell.there.files.copies.clone();
    let copies = copies.as_ref().map_or(&[][..], |c| c.list("copies"));
    if copies.is_empty() && shell.there.files.transfers.is_empty() {
        return;
    }
    let mut closed = None;
    let mut again = None;
    look::panel(ui, |ui| {
        for copy in copies {
            copy_row(ui, shell, copy);
        }
        for transfer in &shell.there.files.transfers {
            let (pressed, replace) = transfer_row(ui, transfer);
            if pressed {
                closed = Some(transfer.id);
            }
            if replace {
                again = Some(transfer.id);
            }
        }
    });
    let mine = &mut shell.there.files;
    if let Some(at) = mine.transfers.iter().position(|t| Some(t.id) == closed) {
        if mine.transfers[at].end.is_some() {
            mine.transfers.remove(at);
        } else {
            mine.transfers[at].stop.store(true, Ordering::Relaxed);
        }
    }
    if let Some(at) = mine.transfers.iter().position(|t| Some(t.id) == again) {
        let old = mine.transfers.remove(at);
        let replace = true;
        add(shell, Transfer { replace, ..old });
    }
}

/// What became of the files of a folder.
fn summary(sum: &Sum) -> String {
    const TOLD: usize = 4;
    let names = |all: &[String]| {
        let more = if all.len() > TOLD { ", …" } else { "" };
        all[..all.len().min(TOLD)].join(", ") + more
    };
    let mut parts = vec![tf(
        "app.folder.files",
        &[&number(sum.files), &size(sum.bytes)],
    )];
    if sum.same > 0 {
        parts.push(tf("app.folder.same", &[&number(sum.same)]));
    }
    if sum.skipped > 0 {
        parts.push(tf("app.folder.links", &[&number(sum.skipped)]));
    }
    if !sum.other.is_empty() {
        let count = number(sum.other.len() as u64);
        parts.push(tf("app.folder.other", &[&count, &names(&sum.other)]));
    }
    if !sum.failed.is_empty() {
        let failed = sum
            .failed
            .iter()
            .map(|(name, why)| format!("{name} ({why})"));
        let failed: Vec<_> = failed.take(TOLD + 1).collect();
        let count = number(sum.failed.len() as u64);
        parts.push(tf("app.folder.failed", &[&count, &names(&failed)]));
    }
    parts.join("\n")
}

/// Whether it is to end or go from the list, and whether to replace the file
/// that is there.
fn transfer_row(ui: &mut Ui, transfer: &Transfer) -> (bool, bool) {
    let mut close = false;
    let mut replace = false;
    let taken = match &transfer.end {
        Some(Err(why)) => why.code == "exists",
        Some(Ok(done)) => !transfer.down && done.sum.as_ref().is_some_and(|s| !s.other.is_empty()),
        None => false,
    };
    let text = match &transfer.end {
        None if transfer.size > 0 => {
            format!("{} / {}", size(transfer.have), size(transfer.size))
        }
        None => size(transfer.have),
        Some(Ok(done)) => {
            let key = if transfer.down {
                "app.savedAs"
            } else {
                "app.sentAs"
            };
            let place = tf(key, &[&done.place]);
            let sum = done.sum.as_ref().map(summary);
            sum.map_or(place.clone(), |sum| format!("{place}\n{sum}"))
        }
        Some(Err(why)) if why.code == "stopped" => t("transferEnd.stopped").to_string(),
        Some(Err(_)) if taken => tf("replace", &[&transfer.name]),
        Some(Err(why)) => {
            let key = if transfer.down {
                "app.notFetched"
            } else {
                "transferEnd.failed"
            };
            format!("{}: {}", t(key), why.words())
        }
    };
    look::line(
        ui,
        |ui| {
            ui.label(&transfer.name);
            look::small(ui, &text);
        },
        |ui| {
            replace = taken && look::small_button(ui, t("app.replace"));
            let button = if transfer.end.is_some() {
                "close"
            } else {
                "cancel"
            };
            close = look::small_button(ui, t(button));
        },
    );
    if transfer.end.is_none() && transfer.size > 0 {
        look::bar(ui, share(transfer.have, transfer.size), look::VIOLET);
    }
    (close, replace)
}

fn copy_row(ui: &mut Ui, shell: &mut Shell, copy: &Value) {
    let state = copy.text("state");
    let runs = state == "running";
    let (have, all) = (copy.count("have"), copy.count("size"));
    let end = if runs {
        format!("{} / {}", size(have), size(all))
    } else {
        let known = words::find(&format!("copyEnd.{state}"));
        known.map_or_else(|| words::named("fileErrors", state), str::to_string)
    };
    let what = t(if copy.is("moves") { "move" } else { "copy" });
    look::line(
        ui,
        |ui| {
            ui.label(copy.text("name"));
            look::small(ui, &format!("{what}: {end}"));
        },
        |ui| {
            if look::small_button(ui, t(if runs { "cancel" } else { "close" })) {
                let path = format!("/api/files/copies/{}", copy.whole("id"));
                shell.call("DELETE", path, Value::Null, |shell, _| {
                    if !shell.there.files.watching {
                        watch_copies(shell, 0);
                    }
                });
            }
        },
    );
    if runs {
        look::bar(ui, share(have, all), look::VIOLET);
    }
}
