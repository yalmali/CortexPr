//! Changing a memory: its text and state, joining it with another one that
//! says the same, and deleting it.

use cortex_core::api::{SearchLite, search_lite};
use cortex_core::everywhere::is_everywhere;
use cortex_core::model::{Node, NodeKind};
use rust_glass::prelude::*;

use super::{Found, memory};
use crate::look;
use crate::shell::Shell;
use crate::words::{self, t, tf};

const FOUND: usize = 9;

#[derive(Default, Clone, Copy, PartialEq)]
enum Step {
    #[default]
    None,
    Edit,
    Choose,
    Delete,
}

#[derive(Default)]
pub struct State {
    step: Step,
    node: Option<Node>,
    /// The memory that goes into this one.
    other: Option<Node>,
    title: String,
    content: String,
    tags: String,
    status: usize,
    confidence: f32,
    query: String,
    found: Found<Vec<SearchLite>>,
    busy: bool,
    wrong: String,
}

impl State {
    pub fn is_open(&self) -> bool {
        self.step != Step::None
    }

    fn begin(&mut self, step: Step, node: &Node) {
        let states = node.kind.allowed_statuses();
        *self = Self {
            step,
            node: Some(node.clone()),
            title: node.title.clone(),
            content: node.content.clone(),
            tags: node.tags.join(", "),
            status: states.iter().position(|s| *s == node.status).unwrap_or(0),
            confidence: node.confidence.unwrap_or(0.5) as f32,
            query: node.title.clone(),
            // Late answers to older questions are still dropped.
            found: std::mem::take(&mut self.found),
            ..Self::default()
        };
        self.found.read = None;
    }
}

/// Both texts, or the one that holds the other already.
fn joined(kept: &str, gone: &str) -> String {
    let (kept, gone) = (kept.trim(), gone.trim());
    if kept.contains(gone) {
        kept.to_string()
    } else if gone.contains(kept) {
        gone.to_string()
    } else {
        format!("{kept}\n\n{gone}")
    }
}

fn tags(text: &str) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    for tag in text.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if !tags.iter().any(|t| t == tag) {
            tags.push(tag.to_string());
        }
    }
    tags
}

pub fn buttons(ui: &mut Ui, shell: &mut Shell, node: &Node) {
    let mut step = None;
    ui.horizontal(|ui| {
        if look::small_button(ui, t("change.edit")) {
            step = Some(Step::Edit);
        }
        if look::small_button(ui, t("change.merge")) {
            step = Some(Step::Choose);
        }
        if look::small_button(ui, t("change.delete")) {
            step = Some(Step::Delete);
        }
    });
    everywhere(ui, shell, node);
    if let Some(step) = step {
        shell.here.pages.change.begin(step, node);
        if step == Step::Choose {
            search(shell);
        }
    }
}

/// A person's own press lets a memory out of its project, nothing else.
fn everywhere(ui: &mut Ui, shell: &mut Shell, node: &Node) {
    let is_on = is_everywhere(node);
    look::small(
        ui,
        t(if is_on {
            "everywhere.on"
        } else {
            "everywhere.off"
        }),
    );
    let press = if is_on {
        "everywhere.stop"
    } else {
        "everywhere.start"
    };
    if look::small_button(ui, t(press)) {
        let id = node.id.clone();
        shell.with_project(
            "everywhere",
            move |store, project| store.set_everywhere(project, &id, !is_on),
            |shell, _| {
                super::changed(shell);
                memory::again(shell);
            },
        );
    }
}

fn search(shell: &mut Shell) {
    let mine = &shell.here.pages.change;
    let Some(node) = &mine.node else { return };
    let (id, kind, text) = (node.id.clone(), node.kind, mine.query.trim().to_string());
    shell.read(
        "search_memories",
        |p| &mut p.change.found,
        move |store, project| {
            let mut found = match text.is_empty() {
                true => Vec::new(),
                false => search_lite(store, project, &text, Some(kind), FOUND)?,
            };
            found.retain(|hit| hit.node.id != id);
            Ok(found)
        },
    );
}

fn choose(shell: &mut Shell, id: String) {
    shell.with_project(
        "node_detail",
        move |store, project| store.get_node_scoped(project, &id),
        |shell, other| {
            let mine = &mut shell.here.pages.change;
            let Some(node) = mine.node.as_ref().filter(|_| mine.step == Step::Choose) else {
                return;
            };
            mine.content = joined(&node.content, &other.content);
            let all = [node.tags.clone(), other.tags.clone()].concat();
            mine.tags = tags(&all.join(",")).join(", ");
            mine.other = Some(other);
            mine.step = Step::Edit;
        },
    );
}

fn save(shell: &mut Shell) {
    let mine = &mut shell.here.pages.change;
    let Some(node) = &mine.node else { return };
    let (title, content) = (mine.title.trim(), mine.content.trim());
    let status = node.kind.allowed_statuses()[mine.status];
    let has_new_text = title != node.title || content != node.content.trim();
    let wrong = match (title, content) {
        ("", _) => "add.requiredTitle",
        (_, "") => "add.requiredContent",
        _ if has_new_text && NodeKind::status_requires_evidence(status) => "change.needsStatus",
        _ => "",
    };
    if !wrong.is_empty() {
        mine.wrong = t(wrong).to_string();
        return;
    }
    let text = has_new_text.then(|| (title.to_string(), content.to_string()));
    let sure = (f64::from(mine.confidence) * 100.0).round() / 100.0;
    let tags = tags(&mine.tags);
    let (id, other) = (node.id.clone(), mine.other.as_ref().map(|o| o.id.clone()));
    let is_merge = other.is_some();
    mine.busy = true;
    mine.wrong.clear();
    shell.with_project_or(
        "update_node",
        move |store, project| {
            let (title, content) = text.unzip();
            store.update_node(
                project,
                &id,
                title.as_deref(),
                content.as_deref(),
                Some(status),
                Some(sure),
                Some(tags),
            )?;
            match other {
                Some(other) => store.merge_nodes(project, &id, &other),
                None => store.get_node_scoped(project, &id),
            }
        },
        move |shell, result| {
            let said = if is_merge {
                "change.merged"
            } else {
                "change.saved"
            };
            ended(shell, result.map(|_| ()), said);
        },
    );
}

fn delete(shell: &mut Shell) {
    let mine = &mut shell.here.pages.change;
    let Some(id) = mine.node.as_ref().map(|n| n.id.clone()) else {
        return;
    };
    mine.busy = true;
    shell.with_project_or(
        "delete_node",
        move |store, project| store.delete_node(project, &id),
        |shell, result| {
            if result.is_ok() {
                memory::close(shell);
            }
            ended(shell, result, "change.deleted");
        },
    );
}

fn ended(shell: &mut Shell, result: Result<(), String>, said: &str) {
    let mine = &mut shell.here.pages.change;
    mine.busy = false;
    match result {
        Ok(()) => {
            mine.step = Step::None;
            shell.say(t(said));
            memory::again(shell);
            super::changed(shell);
        }
        Err(why) => mine.wrong = super::problem(&why),
    }
}

pub fn window(ctx: &mut Context, shell: &mut Shell) {
    let step = shell.here.pages.change.step;
    let height = (ctx.screen.height() - 190.0).clamp(200.0, 560.0);
    let mut open = step != Step::None;
    let mut close = false;
    modal(ctx, Id::new("change memory"), &mut open, 600.0, |ui| {
        ui.spacing = 8.0;
        let area = ScrollArea::new().id("change").height(height);
        match step {
            Step::Edit => {
                area.show(ui, |ui| form(ui, &mut shell.here.pages.change));
                close = decide(ui, shell);
            }
            Step::Choose => {
                area.show(ui, |ui| others(ui, shell));
                ui.horizontal_right(|ui| {
                    close = look::small_button(ui, t("common.cancel"));
                });
            }
            Step::Delete => {
                let title = shell.here.pages.change.title.clone();
                look::title_text(ui, t("change.deleteTitle"));
                look::strong(ui, &title);
                ui.label(t("change.deleteBody"));
                look::note(ui, t("change.deleteHint"));
                close = decide(ui, shell);
            }
            Step::None => {}
        }
    });
    if (close || !open) && !shell.here.pages.change.busy {
        shell.here.pages.change.step = Step::None;
    }
}

fn form(ui: &mut Ui, mine: &mut State) {
    ui.spacing = 8.0;
    let Some(node) = &mine.node else { return };
    match &mine.other {
        Some(other) => {
            look::title_text(ui, t("change.mergeTitle"));
            ui.label(&tf("change.mergeBody", &[&other.title]));
        }
        None => look::title_text(ui, t("change.editTitle")),
    }
    look::field(ui, t("add.titleLabel"), &mut mine.title, "");
    look::area(ui, t("add.content"), &mut mine.content, 8);
    let states = node.kind.allowed_statuses().iter();
    let states: Vec<String> = states.map(|s| words::named("status", s)).collect();
    let states: Vec<&str> = states.iter().map(String::as_str).collect();
    look::choose(ui, t("add.status"), &mut mine.status, &states);
    let sure = words::percent(f64::from(mine.confidence));
    look::small(ui, &format!("{}: {sure}", t("add.confidence")));
    let width = ui.available_width();
    let slider = Slider::new(&mut mine.confidence, 0.0..=1.0);
    let slider = ui.add(slider.step(0.05).width(width));
    ui.ctx.access_label(slider.id, t("add.confidence"));
    look::field(ui, t("add.tags"), &mut mine.tags, t("add.tagsPlaceholder"));
    look::small(ui, t("change.stays"));
}

/// The last line of a question; tells when it was called off.
fn decide(ui: &mut Ui, shell: &mut Shell) -> bool {
    let mine = &shell.here.pages.change;
    if !mine.wrong.is_empty() {
        look::wrong(ui, &mine.wrong);
    }
    let (busy, step, is_merge) = (mine.busy, mine.step, mine.other.is_some());
    let (mut close, mut yes) = (false, false);
    ui.horizontal_right(|ui| {
        ui.add_enabled(!busy, |ui| {
            close = look::small_button(ui, t("common.cancel"));
            yes = match step {
                Step::Delete => look::danger_button(ui, t("change.deleteYes")),
                _ if is_merge => look::danger_button(ui, t("change.mergeYes")),
                _ => look::main_button(ui, t("change.save")),
            };
        });
        if busy {
            ui.spinner();
        }
    });
    if yes {
        match step {
            Step::Delete => delete(shell),
            _ => save(shell),
        }
    }
    close
}

fn others(ui: &mut Ui, shell: &mut Shell) {
    ui.spacing = 8.0;
    look::title_text(ui, t("change.chooseTitle"));
    look::note(
        ui,
        &tf("change.chooseBody", &[&shell.here.pages.change.title]),
    );
    let query = &mut shell.here.pages.change.query;
    if look::field(ui, t("change.search"), query, "") {
        search(shell);
    }
    let mut again = false;
    let mut chosen = None;
    if let Some(found) = shell.here.pages.change.found.draw(ui, &mut again) {
        if found.is_empty() {
            look::note(ui, t("change.nothing"));
        }
        for hit in found.iter() {
            if look::row(ui, Icon::ChevronRight, &hit.node.title, false) {
                chosen = Some(hit.node.id.clone());
            }
            ui.padded(vec2(32.0, 0.0), |ui| look::small(ui, &hit.node.summary));
        }
    }
    if again {
        search(shell);
    }
    if let Some(id) = chosen {
        choose(shell, id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joined_texts_lose_nothing_and_repeat_nothing() {
        assert_eq!(joined("a b c", " b "), "a b c");
        assert_eq!(joined("b", "a b c"), "a b c");
        assert_eq!(joined("one", "two"), "one\n\ntwo");
        assert_eq!(tags("a, b ,,a"), ["a", "b"]);
    }
}
