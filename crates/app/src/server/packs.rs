//! Packs of others: what is in one, adding it, and its screens.

use rust_glass::prelude::*;
use serde_json::{Value, json};

use super::calendar::plan_text;
use super::tools::load;
use crate::look;
use crate::shell::Shell;
use crate::value::{Read, exact};
use crate::words::{t, tf};

/// Buttons of screens beside each other.
const IN_ROW: usize = 4;

#[derive(Default)]
pub struct State {
    place: String,
    /// What lies at `place`, before it is added.
    shown: Option<Value>,
    screen: Option<Screen>,
}

/// The open screen of a pack.
struct Screen {
    pack: i64,
    number: usize,
    typed: Vec<String>,
    came: Option<Value>,
}

pub fn show(ui: &mut Ui, shell: &mut Shell, all: &[Value]) {
    look::section(ui, t("packs.title"), |ui| {
        look::note(ui, t("packs.text"));
        for one in all {
            ui.scope_id(Id::new("pack").with(one.whole("id")), |ui| {
                ui.spacing = 6.0;
                pack(ui, shell, one);
            });
            ui.separator();
        }
        if let Some(shown) = shell.there.packs.shown.clone() {
            before(ui, shell, &shown);
            return;
        }
        let mine = &mut shell.there.packs;
        look::field(ui, t("packs.place"), &mut mine.place, "");
        if look::main_button(ui, t("packs.look")) {
            let place = mine.place.trim().to_string();
            look_at(shell, place);
        }
        look::note(ui, t("packs.own"));
        look::copy_box(ui, "cortex-server pack new my-pack");
    });
}

fn look_at(shell: &mut Shell, place: String) {
    let input = json!({ "place": place });
    shell.say(t("lookingThere"));
    shell.call("POST", "/api/packs", input, |shell, shown| {
        shell.there.packs.place = place;
        shell.there.packs.shown = Some(shown);
    });
}

fn titled(content: &Value) -> String {
    exact(&format!(
        "{} {}",
        content.text("name"),
        content.text("version")
    ))
}

/// What a pack brings, in plain words.
fn before(ui: &mut Ui, shell: &mut Shell, shown: &Value) {
    let content = &shown["content"];
    look::strong(ui, &titled(content));
    look::note(ui, &exact(content.text("about")));
    look::small(ui, &exact(&shell.there.packs.place));
    if shown.is("careful") {
        look::wrong(ui, t("packs.careful"));
    }
    for tool in content.list("tool") {
        let is_far = !tool.text("url").is_empty();
        look::strong(
            ui,
            t(match (is_far, tool.is("network")) {
                (true, _) => "packs.far",
                (false, true) => "packs.runsOpen",
                (false, false) => "packs.runsShut",
            }),
        );
        let place = tool.text(if is_far { "url" } else { "command" });
        look::small(ui, &exact(place));
        let secrets = tool.list("secrets").iter().filter_map(Value::as_str);
        let secrets = secrets.collect::<Vec<_>>().join(", ");
        if !secrets.is_empty() {
            look::small(ui, &tf("packs.wants", &[&exact(&secrets)]));
        }
    }
    for job in content.list("job") {
        let (title, plan) = (exact(job.text("title")), plan_text(&job["when"]));
        look::strong(ui, &tf("packs.job", &[&title, &plan]));
        look::small(ui, &exact(job.text("text")));
    }
    for feed in content.list("feed") {
        let reads = feed.is("reads");
        look::strong(
            ui,
            t(if reads {
                "packs.feedReads"
            } else {
                "packs.feed"
            }),
        );
        look::small(ui, &exact(feed.text("address")));
    }
    for skill in shown.list("skills") {
        look::strong(ui, &tf("packs.skill", &[&exact(skill.text("name"))]));
        look::small(ui, &exact(skill.text("about")));
    }
    for screen in content.list("screen") {
        look::strong(ui, &tf("packs.screen", &[&exact(screen.text("title"))]));
    }
    let files = shown.list("files").iter().filter_map(Value::as_str);
    let files = files.collect::<Vec<_>>().join(", ");
    look::small(ui, &tf("packs.files", &[&exact(&files)]));
    ui.horizontal(|ui| {
        let add = if shown.is("replaces") {
            "packs.replace"
        } else {
            "packs.add"
        };
        if look::main_button(ui, t(add)) {
            let input = json!({ "place": shell.there.packs.place, "mark": shown["mark"] });
            shell.say(t("lookingThere"));
            shell.call("POST", "/api/packs", input, |shell, _| {
                shell.there.packs = State::default();
                shell.say(t("saved"));
                load(shell);
            });
        }
        if look::small_button(ui, t("cancel")) {
            shell.there.packs.shown = None;
        }
    });
}

fn pack(ui: &mut Ui, shell: &mut Shell, one: &Value) {
    let (id, content) = (one.whole("id"), &one["content"]);
    look::strong(ui, &titled(content));
    look::small(ui, &exact(content.text("about")));
    if one.is("changed") {
        look::wrong(ui, t("packs.changed"));
    }
    let screens = content.list("screen");
    let open = shell.there.packs.screen.as_ref();
    let open = open.filter(|s| s.pack == id).map(|s| s.number);
    // The kit does not wrap lines of buttons.
    for (row, some) in screens.chunks(IN_ROW).enumerate() {
        ui.horizontal(|ui| {
            for (at, screen) in some.iter().enumerate() {
                screen_button(ui, shell, id, row * IN_ROW + at, screen);
            }
        });
    }
    if let Some(screen) = open.and_then(|number| screens.get(number)) {
        screen_view(ui, shell, screen);
    }
    ui.horizontal(|ui| {
        if look::small_button(ui, t("packs.renew")) {
            look_at(shell, one.text("place").to_string());
        }
        if look::danger_button(ui, t("remove")) {
            let question = tf("packs.remove", &[&content.text("name")]);
            shell.confirm(question, t("remove"), move |shell| {
                let path = format!("/api/packs/{id}");
                shell.call("DELETE", path, Value::Null, |shell, _| {
                    shell.there.packs.screen = None;
                    load(shell);
                });
            });
        }
    });
}

fn screen_button(ui: &mut Ui, shell: &mut Shell, pack: i64, number: usize, screen: &Value) {
    let title = exact(screen.text("title"));
    let open = shell.there.packs.screen.as_ref();
    let is_open = open.is_some_and(|s| (s.pack, s.number) == (pack, number));
    let pressed = if is_open {
        look::main_button(ui, &title)
    } else {
        look::small_button(ui, &title)
    };
    if !pressed {
        return;
    }
    shell.there.packs.screen = None;
    if is_open {
        return;
    }
    let typed = vec![String::new(); screen.list("field").len()];
    let asks = !typed.is_empty();
    shell.there.packs.screen = Some(Screen {
        pack,
        number,
        typed,
        came: None,
    });
    if !asks {
        fetch(shell, screen);
    }
}

fn fetch(shell: &mut Shell, screen: &Value) {
    let Some(open) = &shell.there.packs.screen else {
        return;
    };
    let mut input = json!({});
    for (field, typed) in screen.list("field").iter().zip(&open.typed) {
        input[field.text("name")] = json!(typed);
    }
    let (pack, number) = (open.pack, open.number);
    let path = format!("/api/packs/{pack}/screens/{number}");
    shell.call(
        "POST",
        path,
        json!({ "input": input }),
        move |shell, came| {
            let open = shell.there.packs.screen.as_mut();
            if let Some(open) = open.filter(|s| (s.pack, s.number) == (pack, number)) {
                open.came = Some(came);
            }
        },
    );
}

fn screen_view(ui: &mut Ui, shell: &mut Shell, screen: &Value) {
    let Some(open) = &mut shell.there.packs.screen else {
        return;
    };
    let fields = screen.list("field");
    for (field, typed) in fields.iter().zip(&mut open.typed) {
        look::field(ui, &exact(field.text("label")), typed, "");
    }
    let came = open.came.clone();
    let asks = !fields.is_empty();
    let pressed = if asks {
        look::main_button(ui, t("packs.show"))
    } else {
        look::small_button(ui, t("packs.again"))
    };
    if pressed {
        fetch(shell, screen);
    }
    let Some(came) = came else { return };
    let table = &came["table"];
    if came.is("failed") {
        look::wrong(ui, &exact(came.text("text")));
    } else if table.is_null() {
        look::pre(ui, "screen", &exact(came.text("text")));
    } else {
        look::pre(ui, "screen", &in_columns(table));
        let (shown, all) = (table.list("rows").len(), table.whole("all"));
        if (shown as i64) < all {
            look::small(ui, &tf("packs.first", &[&shown, &all]));
        }
    }
}

/// A table as text of equal width.
fn in_columns(table: &Value) -> String {
    const WIDEST: usize = 60;
    let cells = |row: &Value| -> Vec<String> {
        let cells = row.as_array().into_iter().flatten();
        let cells = cells.map(|c| exact(c.as_str().unwrap_or_default()).replace('\n', " "));
        cells.collect()
    };
    let mut rows = vec![cells(&table["columns"])];
    rows.extend(table.list("rows").iter().map(cells));
    let width = |at: usize| {
        let widths = rows.iter().filter_map(|r| r.get(at));
        let widest = widths.map(|c| c.chars().count()).max();
        widest.unwrap_or_default().min(WIDEST)
    };
    let widths: Vec<usize> = (0..rows[0].len()).map(width).collect();
    let lines = rows.iter().map(|row| {
        let cells = row.iter().zip(&widths);
        let line: Vec<String> = cells.map(|(c, width)| format!("{c:<width$}")).collect();
        line.join("  ").trim_end().to_string()
    });
    lines.collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_stands_in_columns() {
        let table = json!({ "columns": ["day", "name"], "rows": [["1", "Çay"], ["2222", "b\nc"]] });
        assert_eq!(in_columns(&table), "day   name\n1     Çay\n2222  b c");
    }
}
