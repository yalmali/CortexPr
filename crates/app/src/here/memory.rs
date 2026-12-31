//! One memory with everything that belongs to it, and writing down a new one.

use cortex_core::api::{LinkView, NodeDetail, node_detail};
use cortex_core::model::{NodeKind, RememberInput, default_confidence};
use rust_glass::prelude::*;

use super::{Found, ago, region_color, status};
use crate::look;
use crate::shell::Shell;
use crate::when::when;
use crate::words::{self, t, tf};

#[derive(Default)]
pub struct State {
    open: bool,
    detail: Found<NodeDetail>,
    id: String,
    adding: bool,
    draft: Option<Draft>,
}

struct Draft {
    kind: usize,
    status: usize,
    confidence: f32,
    title: String,
    content: String,
    source: String,
    file: String,
    tags: String,
    wrong: &'static str,
    busy: bool,
}

const TITLE: usize = 300;

impl Draft {
    fn new(kind: usize) -> Self {
        let mut draft = Self {
            kind,
            status: 0,
            confidence: 0.0,
            title: String::new(),
            content: String::new(),
            source: String::new(),
            file: String::new(),
            tags: String::new(),
            wrong: "",
            busy: false,
        };
        draft.kind_chosen();
        draft
    }

    fn sort(&self) -> NodeKind {
        NodeKind::ALL[self.kind]
    }

    fn status(&self) -> &'static str {
        self.sort().allowed_statuses()[self.status]
    }

    fn kind_chosen(&mut self) {
        let kind = self.sort();
        let usual = kind.default_status();
        let known = kind.allowed_statuses().iter();
        self.status = known.take_while(|s| **s != usual).count();
        self.status_chosen();
    }

    fn status_chosen(&mut self) {
        self.confidence = default_confidence(self.sort(), self.status()) as f32;
    }

    fn input(&self) -> RememberInput {
        let given = |text: &str| Some(text.trim().to_string()).filter(|s| !s.is_empty());
        let mut tags: Vec<String> = Vec::new();
        for tag in self.tags.split(',').filter_map(given) {
            if !tags.contains(&tag) {
                tags.push(tag);
            }
        }
        RememberInput {
            kind: Some(self.sort().as_str().into()),
            title: self.title.trim().chars().take(TITLE).collect(),
            content: self.content.trim().into(),
            status: Some(self.status().into()),
            confidence: Some((f64::from(self.confidence) * 100.0).round() / 100.0),
            source_url: given(&self.source),
            file_path: given(&self.file),
            tags,
            ..Default::default()
        }
    }
}

/// Show one memory over the page.
impl State {
    pub fn is_open(&self) -> bool {
        self.open || self.adding
    }
}

pub fn open(shell: &mut Shell, id: &str) {
    let mine = &mut shell.here.pages.memory;
    if mine.id != id {
        mine.detail = Found::default();
        mine.id = id.to_string();
    }
    mine.open = true;
    let id = id.to_string();
    shell.read(
        "node_detail",
        |p| &mut p.memory.detail,
        move |store, project| node_detail(store, project, &id),
    );
}

pub fn close(shell: &mut Shell) {
    shell.here.pages.memory.open = false;
}

/// It was changed: read it once more, if it is on the screen.
pub fn again(shell: &mut Shell) {
    if shell.here.pages.memory.open {
        let id = shell.here.pages.memory.id.clone();
        open(shell, &id);
    }
}

pub fn add(shell: &mut Shell) {
    let mine = &mut shell.here.pages.memory;
    // What was typed and not saved is still there.
    mine.draft.get_or_insert_with(|| Draft::new(0));
    mine.adding = true;
}

pub fn windows(ctx: &mut Context, shell: &mut Shell) {
    let height = (ctx.screen.height() - 190.0).max(200.0);
    let mut is_open = shell.here.pages.memory.open;
    modal(ctx, Id::new("memory"), &mut is_open, 640.0, |ui| {
        let area = ScrollArea::new().id("memory").height(height);
        area.show(ui, |ui| {
            ui.spacing = 10.0;
            let mut again = false;
            let found = shell.here.pages.memory.detail.draw(ui, &mut again);
            if let Some(found) = found {
                detail(ui, shell, &found);
            }
            if again {
                let id = shell.here.pages.memory.id.clone();
                open(shell, &id);
            }
        });
        ui.horizontal_right(|ui| {
            if look::small_button(ui, t("common.close")) {
                shell.here.pages.memory.open = false;
            }
        });
    });
    shell.here.pages.memory.open &= is_open;

    let mut is_open = shell.here.pages.memory.adding;
    modal(ctx, Id::new("add memory"), &mut is_open, 600.0, |ui| {
        let area = ScrollArea::new().id("add").height(height.min(560.0));
        area.show(ui, |ui| {
            ui.spacing = 8.0;
            if let Some(mut draft) = shell.here.pages.memory.draft.take() {
                form(ui, &mut draft);
                shell.here.pages.memory.draft = Some(draft);
            }
        });
        buttons(ui, shell);
    });
    shell.here.pages.memory.adding &= is_open;
}

fn form(ui: &mut Ui, draft: &mut Draft) {
    look::title_text(ui, t("add.title"));
    look::note(ui, t("add.subtitle"));
    let kinds: Vec<String> = NodeKind::ALL
        .iter()
        .map(|k| words::named("kind", k.as_str()))
        .collect();
    let kinds: Vec<&str> = kinds.iter().map(String::as_str).collect();
    ui.grid(2, 14.0, |ui, i| {
        if i == 0 {
            if look::choose(ui, t("add.kind"), &mut draft.kind, &kinds) {
                draft.kind_chosen();
            }
            let region = words::named("region", draft.sort().region());
            look::small(ui, &tf("add.landsIn", &[&region]));
            return;
        }
        let states = draft.sort().allowed_statuses();
        let states: Vec<String> = states.iter().map(|s| words::named("status", s)).collect();
        let states: Vec<&str> = states.iter().map(String::as_str).collect();
        if look::choose(ui, t("add.status"), &mut draft.status, &states) {
            draft.status_chosen();
        }
    });
    look::field(
        ui,
        t("add.titleLabel"),
        &mut draft.title,
        t("add.titlePlaceholder"),
    );
    look::area(ui, t("add.content"), &mut draft.content, 5);
    look::small(ui, t("add.contentPlaceholder"));
    let sure = words::percent(f64::from(draft.confidence));
    look::small(ui, &format!("{}: {sure}", t("add.confidence")));
    let width = ui.available_width();
    let slider = ui.add(
        Slider::new(&mut draft.confidence, 0.0..=1.0)
            .step(0.05)
            .width(width),
    );
    ui.ctx.access_label(slider.id, t("add.confidence"));
    look::field(
        ui,
        t("add.sourceUrl"),
        &mut draft.source,
        t("add.sourceUrlPlaceholder"),
    );
    look::field(
        ui,
        t("add.filePath"),
        &mut draft.file,
        t("add.filePathPlaceholder"),
    );
    look::field(ui, t("add.tags"), &mut draft.tags, t("add.tagsPlaceholder"));
    look::small(ui, t("add.rule"));
}

fn buttons(ui: &mut Ui, shell: &mut Shell) {
    let Some(draft) = &shell.here.pages.memory.draft else {
        return;
    };
    let busy = draft.busy;
    if !draft.wrong.is_empty() {
        look::wrong(ui, t(draft.wrong));
    }
    ui.horizontal_right(|ui| {
        if look::small_button(ui, t("common.cancel")) {
            shell.here.pages.memory.adding = false;
        }
        ui.add_enabled(!busy, |ui| {
            let text = t(if busy { "add.saving" } else { "add.submit" });
            if look::main_button(ui, text) {
                save(shell);
            }
        });
    });
}

fn save(shell: &mut Shell) {
    let Some(draft) = &mut shell.here.pages.memory.draft else {
        return;
    };
    draft.wrong = match (draft.title.trim(), draft.content.trim()) {
        ("", _) => "add.requiredTitle",
        (_, "") => "add.requiredContent",
        _ => "",
    };
    if !draft.wrong.is_empty() {
        return;
    }
    draft.busy = true;
    let input = draft.input();
    shell.with_project_or(
        "remember",
        move |store, project| store.remember(project, input),
        |shell, result| {
            let mine = &mut shell.here.pages.memory;
            match result {
                Ok(saved) => {
                    mine.adding = false;
                    mine.draft = None;
                    let text = if saved.deduped {
                        "add.deduped"
                    } else {
                        "add.success"
                    };
                    shell.say(t(text));
                    if saved.redacted {
                        shell.say(t("add.redacted"));
                    }
                    super::changed(shell);
                    open(shell, &saved.node.id);
                }
                Err(why) => {
                    if let Some(draft) = &mut mine.draft {
                        draft.busy = false;
                    }
                    shell.say(super::problem(&why));
                }
            }
        },
    );
}

fn links(ui: &mut Ui, shell: &mut Shell, title: &str, list: &[&LinkView]) {
    if list.is_empty() {
        return;
    }
    look::small(ui, title);
    for link in list {
        let relation = words::named("relation", &link.edge.relation);
        let way = t(if link.direction == "out" {
            "detail.outgoing"
        } else {
            "detail.incoming"
        });
        let weight = words::percent(link.edge.weight);
        ui.scope(|ui| {
            ui.spacing = 0.0;
            if look::row(ui, Icon::ChevronRight, &link.other.title, false) {
                open(shell, &link.other.id);
            }
            let mut about = format!("{relation} · {way} · {weight}");
            if let Some(note) = link.edge.note.as_deref().filter(|n| !n.is_empty()) {
                about = format!("{about} · {note}");
            }
            ui.padded(vec2(32.0, 0.0), |ui| look::small(ui, &about));
        });
    }
}

/// Everything about one memory; also used next to the map.
pub fn detail(ui: &mut Ui, shell: &mut Shell, found: &NodeDetail) {
    let node = &found.node;
    let kind = node.kind;
    ui.horizontal(|ui| {
        look::dot(ui, region_color(kind.region()));
        look::small(ui, &words::named("kind", kind.as_str()));
        status(ui, &node.status);
    });
    look::title_text(ui, &node.title);
    let sure = node.confidence.unwrap_or(0.5);
    look::small(
        ui,
        &format!("{}: {}", t("detail.confidence"), words::percent(sure)),
    );
    look::bar(ui, sure, region_color(kind.region()));
    let summary = node.summary.as_deref().unwrap_or("").trim();
    if !summary.is_empty() && summary != node.content.trim() {
        look::note(ui, summary);
    }
    ui.label(&node.content);
    let count = |key, n: usize| tf(key, &[&n]);
    if found.evidence_count + found.contradiction_count > 0 {
        let evidence = count("truth.evidenceTitle", found.evidence_count);
        let against = count("truth.contradictionsTitle", found.contradiction_count);
        look::small(ui, &format!("{evidence} · {against}"));
    }
    if !node.tags.is_empty() {
        look::small(
            ui,
            &format!("{}: {}", t("detail.tags"), node.tags.join(", ")),
        );
    }
    if let Some(file) = &node.file_path {
        look::small(ui, t("detail.file"));
        look::copy_box(ui, file);
    }
    if let Some(address) = &node.source_url {
        look::small(ui, t("detail.source"));
        // Only a web page may be opened, whatever an agent wrote down.
        let is_web = address.starts_with("https://") || address.starts_with("http://");
        if is_web && ui.link(address).clicked() {
            shell.opens.push(address.clone());
        } else if !is_web {
            ui.label(address);
        }
    }
    ui.separator();
    look::strong(ui, t("detail.connections"));
    if found.links.is_empty() {
        look::note(ui, t("detail.noConnections"));
    }
    let group = |wanted: fn(&str) -> bool| -> Vec<&LinkView> {
        found
            .links
            .iter()
            .filter(|l| wanted(&l.edge.relation))
            .collect()
    };
    type Wanted = fn(&str) -> bool;
    let groups: [(&str, Wanted); 4] = [
        ("detail.group.evidence", |r| r == "supports"),
        ("detail.group.contradictions", |r| r == "contradicts"),
        ("detail.group.explicit", |r| {
            !matches!(r, "supports" | "contradicts" | "similar_to")
        }),
        ("detail.group.similar", |r| r == "similar_to"),
    ];
    for (title, wanted) in groups {
        links(ui, shell, t(title), &group(wanted));
    }
    let has_meta = node.meta.as_object().is_some_and(|m| !m.is_empty());
    if has_meta {
        ui.collapsing(t("detail.meta"), |ui| {
            let text = serde_json::to_string_pretty(&node.meta).unwrap_or_default();
            look::pre(ui, "meta", &text);
        });
    }
    ui.separator();
    let times = [
        ("detail.created", node.created_at),
        ("detail.updated", node.updated_at),
    ];
    for (key, at) in times {
        look::small(ui, &format!("{}: {} ({})", t(key), when(at), ago(at)));
    }
    look::small(ui, &tf("detail.accessed", &[&node.access_count]));
    look::copy_box(ui, &node.id);
    super::change::buttons(ui, shell, node);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_memory_begins_with_what_is_usual_for_its_kind() {
        for (at, kind) in NodeKind::ALL.into_iter().enumerate() {
            let draft = Draft::new(at);
            assert_eq!(draft.status(), kind.default_status());
        }
        let mut draft = Draft::new(0);
        draft.tags = "a, b ,, a".into();
        draft.file = "  ".into();
        let input = draft.input();
        assert_eq!(input.tags, ["a", "b"]);
        assert_eq!(input.file_path, None);
    }
}
