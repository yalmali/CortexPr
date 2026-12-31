//! Programs that offer tools over MCP, and skills.

use std::collections::BTreeSet;
use std::sync::Arc;

use rust_glass::prelude::*;
use serde_json::{Value, json};

use crate::look;
use crate::shell::{Shell, ask_server};
use crate::value::{Read, exact};
use crate::when::when;
use crate::words::{self, t, tf};

const USES: [&str; 3] = ["ask", "free", "off"];

struct NewProgram {
    name: String,
    place: String,
    secret_name: String,
    secret: String,
    folders: String,
    network: bool,
}

impl Default for NewProgram {
    fn default() -> Self {
        Self {
            name: String::new(),
            place: String::new(),
            secret_name: String::new(),
            secret: String::new(),
            folders: String::new(),
            network: true,
        }
    }
}

/// The settings of the open program while somebody types.
#[derive(Default)]
struct Typed {
    secret_name: String,
    secret: String,
    folders: String,
}

#[derive(Default)]
pub struct State {
    /// Programs, skills and packs.
    found: Option<Arc<(Value, Value, Value)>>,
    pub open: Option<i64>,
    /// For which program `typed` is.
    typed_for: Option<i64>,
    typed: Typed,
    new: NewProgram,
    list: String,
    skill: Option<Arc<Value>>,
    place: String,
    /// More than one skill lies at the place: which ones?
    choices: Vec<Value>,
    chosen: BTreeSet<String>,
}

pub fn load(shell: &mut Shell) {
    shell.with_server(
        |client| {
            let programs = ask_server(client, "GET", "/api/connections", &Value::Null)?;
            let skills = ask_server(client, "GET", "/api/skills", &Value::Null)?;
            let packs = ask_server(client, "GET", "/api/packs", &Value::Null)?;
            Ok((programs, skills, packs))
        },
        |shell, found| match found {
            Ok(found) => shell.there.tools.found = Some(Arc::new(found)),
            Err(why) => shell.say(why.words()),
        },
    );
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    let Some(found) = shell.there.tools.found.clone() else {
        look::waits(ui);
        return;
    };
    super::packs::show(ui, shell, found.2.list("packs"));
    programs(ui, shell, found.0.list("connections"));
    skills(ui, shell, found.1.list("skills"));
}

fn lines(text: &str) -> Vec<&str> {
    let lines = text.lines().map(str::trim);
    lines.filter(|l| !l.is_empty()).collect()
}

fn problem_words(problem: &str) -> String {
    exact(&words::named("toolProblems", problem))
}

fn programs(ui: &mut Ui, shell: &mut Shell, all: &[Value]) {
    look::section(ui, t("toolPrograms"), |ui| {
        look::note(ui, t("toolText"));
        if all.is_empty() {
            look::note(ui, t("noTools"));
        }
        for one in all {
            let id = Id::new("program").with(one.whole("id"));
            ui.scope_id(id, |ui| {
                ui.spacing = 6.0;
                program(ui, shell, one);
            });
            ui.separator();
        }
        let new = &mut shell.there.tools.new;
        look::field(ui, t("toolName"), &mut new.name, "");
        let hint = "npx -y @modelcontextprotocol/server-everything";
        look::field(ui, t("toolPlace"), &mut new.place, hint);
        look::folded(ui, t("toolMore"), |ui| {
            look::field(ui, t("toolSecretName"), &mut new.secret_name, "API_KEY");
            look::key_field(ui, t("toolSecret"), &mut new.secret);
            look::note(ui, t("toolSecretText"));
            look::area(ui, t("toolFolders"), &mut new.folders, 3);
            ui.add(Toggle::new(&mut new.network).label(t("toolNetwork")));
        });
        if look::main_button(ui, t("connectTool")) {
            add_program(shell);
        }
        look::folded(ui, t("toolList"), |ui| {
            look::area(ui, "mcpServers", &mut shell.there.tools.list, 6);
            if look::small_button(ui, t("connectTool")) {
                let input = json!({ "text": shell.there.tools.list });
                shell.say(t("lookingThere"));
                shell.call("POST", "/api/connections/list", input, |shell, told| {
                    shell.there.tools.list.clear();
                    let (added, refused) = (told.list("added"), told.list("refused"));
                    shell.say(tf("toolListRead", &[&added.len(), &refused.len()]));
                    load(shell);
                });
            }
        });
    });
}

fn add_program(shell: &mut Shell) {
    let new = &shell.there.tools.new;
    let place = new.place.trim();
    let is_address = place.starts_with("https://") || place.starts_with("http://");
    let mut secrets = json!({});
    if !new.secret_name.trim().is_empty() {
        secrets[new.secret_name.trim()] = new.secret.clone().into();
    }
    let input = json!({
        "name": new.name, "secrets": secrets, "folders": lines(&new.folders),
        if is_address { "url" } else { "command" }: place, "network": new.network,
    });
    shell.say(t("lookingThere"));
    shell.call("POST", "/api/connections", input, |shell, made| {
        let mine = &mut shell.there.tools;
        mine.new = NewProgram::default();
        mine.open = Some(made.whole("id"));
        shell.say(if made.text("state") == "works" {
            tf("sourceAdded", &[&made.text("name")])
        } else {
            let why = problem_words(made.text("problem"));
            format!("{}: {why}", t("toolStates.broken"))
        });
        load(shell);
    });
}

fn program(ui: &mut Ui, shell: &mut Shell, one: &Value) {
    let id = one.whole("id");
    let open = shell.there.tools.open == Some(id);
    let state = match (one.is("on"), one.text("state")) {
        (false, _) => "off",
        (true, "") => "new",
        (true, state) => state,
    };
    let tools = one.list("tools");
    let mut about = vec![
        words::named("toolStates", state),
        tf("toolCount", &[&tools.len()]),
    ];
    if let Some(at) = one["okAt"].as_i64() {
        about.push(tf("lastWorked", &[&when(at)]));
    }
    let new = tools.iter().filter(|t| t.text("use") == "new").count();
    if new > 0 {
        about.push(tf("toolNew", &[&new]));
    }
    let color = match state {
        "works" => look::GREEN,
        "broken" => look::RED,
        _ => look::SKY,
    };
    look::line(
        ui,
        |ui| {
            ui.horizontal(|ui| {
                look::dot(ui, color);
                look::strong(ui, one.text("name"));
            });
            look::small(ui, &about.join(" · "));
        },
        |ui| {
            if look::small_button(ui, t(if open { "close" } else { "app.more" })) {
                shell.there.tools.open = (!open).then_some(id);
            }
        },
    );
    if !one.text("problem").is_empty() {
        look::wrong(ui, &problem_words(one.text("problem")));
    }
    if open {
        program_settings(ui, shell, one);
        if !tools.is_empty() {
            look::note(ui, t("toolFreeText"));
        }
        for tool in tools {
            ui.separator();
            ui.scope_id(Id::new("tool").with(tool.text("name")), |ui| {
                ui.spacing = 6.0;
                known_tool(ui, shell, id, tool);
            });
        }
    }
}

fn change(shell: &mut Shell, path: String, input: Value) {
    shell.call("POST", path, input, |shell, _| {
        shell.there.tools.typed_for = None;
        shell.say(t("saved"));
        load(shell);
    });
}

fn program_settings(ui: &mut Ui, shell: &mut Shell, one: &Value) {
    let id = one.whole("id");
    let path = format!("/api/connections/{id}");
    let is_program = one.text("url").is_empty();
    let place = if is_program { "command" } else { "url" };
    look::note(ui, &exact(one.text(place)));
    ui.horizontal(|ui| {
        let on = one.is("on");
        if on && look::small_button(ui, t("toolCheck")) {
            shell.say(t("lookingThere"));
            shell.call("POST", format!("{path}/check"), json!({}), |shell, _| {
                load(shell)
            });
        }
        if look::turn_button(ui, on) {
            change(shell, path.clone(), json!({ "on": !on }));
        }
        if look::danger_button(ui, t("remove")) {
            let question = tf("removeTool", &[&one.text("name")]);
            let path = path.clone();
            shell.confirm(question, t("remove"), move |shell| {
                shell.call("DELETE", path, Value::Null, |shell, _| load(shell));
            });
        }
    });
    let mine = &mut shell.there.tools;
    if mine.typed_for != Some(id) {
        let folders = one.list("folders").iter().filter_map(Value::as_str);
        mine.typed = Typed {
            folders: folders.collect::<Vec<_>>().join("\n"),
            ..Typed::default()
        };
        mine.typed_for = Some(id);
    }
    look::folded(ui, t("toolMore"), |ui| {
        for name in one.list("secrets").iter().filter_map(Value::as_str) {
            look::line(
                ui,
                |ui| {
                    ui.label(name);
                },
                |ui| {
                    if look::danger_button(ui, t("remove")) {
                        let input = json!({ "name": name, "secret": "" });
                        change(shell, format!("{path}/secret"), input);
                    }
                },
            );
        }
        let typed = &mut shell.there.tools.typed;
        look::field(ui, t("toolSecretName"), &mut typed.secret_name, "API_KEY");
        look::key_field(ui, t("toolSecret"), &mut typed.secret);
        if look::small_button(ui, t("save")) {
            let input = json!({ "name": typed.secret_name.trim(), "secret": typed.secret });
            change(shell, format!("{path}/secret"), input);
        }
        if is_program {
            let folders = &mut shell.there.tools.typed.folders;
            look::area(ui, t("toolFolders"), folders, 3);
            if look::small_button(ui, t("saveFolders")) {
                let input = json!({ "folders": lines(folders) });
                change(shell, path.clone(), input);
            }
            let mut network = one.is("network");
            let toggle = ui.add(Toggle::new(&mut network).label(t("toolNetwork")));
            if toggle.changed() {
                change(shell, path.clone(), json!({ "network": network }));
            }
        }
    });
}

fn known_tool(ui: &mut Ui, shell: &mut Shell, program: i64, tool: &Value) {
    let name = tool.text("name");
    look::strong(ui, name);
    if tool.is("onlyReads") {
        look::small(ui, t("toolReads"));
    }
    let now = USES.iter().position(|u| *u == tool.text("use"));
    if now.is_none() {
        look::wrong(ui, t("toolUses.new"));
    }
    ui.label(&exact(tool.text("description")));
    ui.horizontal(|ui| {
        for (at, one) in USES.iter().enumerate() {
            let title = words::named("toolUses", one);
            let pressed = if now == Some(at) {
                look::main_button(ui, &title)
            } else {
                look::small_button(ui, &title)
            };
            if pressed && now != Some(at) {
                let path = format!("/api/connections/{program}/tools");
                let input = json!({ "tool": name, "use": one });
                shell.call("POST", path, input, |shell, _| load(shell));
            }
        }
    });
}

fn skills(ui: &mut Ui, shell: &mut Shell, all: &[Value]) {
    look::section(ui, t("skills"), |ui| {
        look::note(ui, t("skillText"));
        if all.is_empty() {
            look::note(ui, t("noSkills"));
        }
        for one in all {
            let id = Id::new("skill").with(one.whole("id"));
            ui.scope_id(id, |ui| {
                ui.spacing = 6.0;
                skill(ui, shell, one);
            });
            ui.separator();
        }
        let mine = &mut shell.there.tools;
        if look::field(ui, t("skillPlace"), &mut mine.place, "") {
            mine.choices.clear();
        }
        if mine.choices.is_empty() {
            if look::main_button(ui, t("addSkill")) {
                add_skills(shell, None);
            }
            return;
        }
        look::note(ui, &tf("skillsFound", &[&mine.choices.len()]));
        for one in &mine.choices {
            let name = one.text("name");
            let mut on = mine.chosen.contains(name);
            if ui.add(Toggle::new(&mut on).label(name)).changed() {
                if on {
                    mine.chosen.insert(name.to_string());
                } else {
                    mine.chosen.remove(name);
                }
            }
            look::small(ui, one.text("about"));
            if one.is("careful") {
                look::wrong(ui, t("skillCareful"));
            }
        }
        if look::main_button(ui, t("addChosen")) && !mine.chosen.is_empty() {
            let names = mine.chosen.iter().cloned().collect();
            add_skills(shell, Some(names));
        }
    });
}

fn add_skills(shell: &mut Shell, names: Option<Vec<String>>) {
    let input = json!({ "place": shell.there.tools.place, "names": names });
    shell.say(t("lookingThere"));
    shell.call("POST", "/api/skills", input, |shell, told| {
        let mine = &mut shell.there.tools;
        let added = told.whole("added");
        mine.chosen.clear();
        if added == 0 {
            mine.choices = told.list("found").to_vec();
            return;
        }
        mine.choices.clear();
        mine.place.clear();
        shell.say(tf("skillAdded", &[&added]));
        load(shell);
    });
}

fn skill(ui: &mut Ui, shell: &mut Shell, one: &Value) {
    let id = one.whole("id");
    let open = shell.there.tools.skill.clone();
    let open = open.filter(|s| s.whole("id") == id);
    look::line(
        ui,
        |ui| {
            look::strong(ui, one.text("name"));
            let off = if one.is("on") { "" } else { t("isOff") };
            let about = [off, one.text("about")];
            let about: Vec<&str> = about.into_iter().filter(|a| !a.is_empty()).collect();
            look::small(ui, &about.join(" · "));
        },
        |ui| {
            let button = if open.is_some() { "close" } else { "app.more" };
            if look::small_button(ui, t(button)) {
                shell.there.tools.skill = None;
                if open.is_none() {
                    let path = format!("/api/skills/{id}");
                    shell.call("GET", path, Value::Null, move |shell, mut read| {
                        read["id"] = id.into();
                        shell.there.tools.skill = Some(Arc::new(read));
                    });
                }
            }
        },
    );
    if one.is("changed") {
        look::wrong(ui, t("skillChanged"));
    }
    if one.is("careful") {
        look::wrong(ui, t("skillCareful"));
    }
    let Some(open) = open else { return };
    look::note(ui, &exact(one.text("place")));
    look::pre(ui, "skill", &exact(open.text("text")));
    let files: Vec<&str> = open
        .list("files")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    if files.len() > 1 {
        look::small(ui, &exact(&files.join(", ")));
    }
    let path = format!("/api/skills/{id}");
    ui.horizontal(|ui| {
        if one.is("changed") && look::main_button(ui, t("skillAccept")) {
            change(shell, path.clone(), json!({ "accept": true }));
        }
        let on = one.is("on");
        if look::turn_button(ui, on) {
            change(shell, path.clone(), json!({ "on": !on }));
        }
        if look::small_button(ui, t("skillUpdate")) {
            let input = json!({ "place": one.text("place"), "names": [one.text("name")] });
            shell.there.tools.skill = None;
            change(shell, "/api/skills".into(), input);
        }
        if look::danger_button(ui, t("remove")) {
            let question = tf("removeSkill", &[&one.text("name")]);
            shell.confirm(question, t("remove"), move |shell| {
                shell.call("DELETE", path, Value::Null, |shell, _| load(shell));
            });
        }
    });
}
