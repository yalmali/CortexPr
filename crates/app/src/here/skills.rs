//! The skills that are installed on this computer.

use cortex_core::skills::{SkillCategoryNode, SkillHit, SkillStats};
use rust_glass::prelude::*;

use super::{Found, number};
use crate::look;
use crate::shell::Shell;
use crate::words::{t, tf};

const LIMIT: usize = 200;

#[derive(Default)]
pub struct State {
    found: Found<Skills>,
    search: String,
    /// Path of the chosen category; empty for all.
    category: String,
    /// Name and text of the one that is read.
    body: Option<(String, String)>,
    busy: bool,
}

struct Skills {
    stats: SkillStats,
    /// Path, and its name with how many are in it.
    categories: Vec<(String, String)>,
    hits: Vec<SkillHit>,
}

fn flat(nodes: &[SkillCategoryNode], depth: usize, out: &mut Vec<(String, String)>) {
    for node in nodes {
        let name = format!(
            "{}{} ({})",
            "   ".repeat(depth),
            node.name,
            node.subtree_count
        );
        out.push((node.path.clone(), name));
        flat(&node.children, depth + 1, out);
    }
}

pub fn load(shell: &mut Shell) {
    let mine = &shell.here.skills;
    let search = mine.search.trim().to_string();
    let category = mine.category.clone();
    shell.read_any(
        "skills_list",
        |s| &mut s.skills.found,
        move |store| {
            let mut categories = Vec::new();
            flat(&store.skill_tree()?, 0, &mut categories);
            let category = Some(category.as_str()).filter(|c| !c.is_empty());
            Ok(Skills {
                stats: store.skill_stats()?,
                categories,
                hits: store.search_skills_all(&search, category, LIMIT)?,
            })
        },
    );
}

/// Something that changes the skills; meanwhile the buttons rest.
fn change<T: Send + 'static>(
    shell: &mut Shell,
    name: &'static str,
    work: impl FnOnce(&cortex_core::Store) -> cortex_core::Result<T> + Send + 'static,
    text: impl FnOnce(&T) -> String + Send + 'static,
) {
    shell.here.skills.busy = true;
    shell.with_store_or(name, work, move |shell, result| {
        shell.here.skills.busy = false;
        match result {
            Ok(done) => shell.say(text(&done)),
            Err(why) => shell.say(super::problem(&why)),
        }
        load(shell);
    });
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    let mut again = false;
    let found = shell.here.skills.found.draw(ui, &mut again);
    if again {
        load(shell);
    }
    let Some(found) = found else { return };
    top(ui, shell, &found.stats);
    look::panel(ui, |ui| {
        let mine = &mut shell.here.skills;
        let mut changed = look::search(ui, t("p3.skills.searchPlaceholder"), &mut mine.search);
        let mut names = vec![t("p3.skills.allCategories")];
        names.extend(found.categories.iter().map(|(_, name)| name.as_str()));
        let at = found
            .categories
            .iter()
            .position(|(path, _)| *path == mine.category);
        let mut at = at.map_or(0, |at| at + 1);
        if look::choose(ui, t("p3.skills.categories"), &mut at, &names) {
            let chosen = at.checked_sub(1).map(|at| found.categories[at].0.clone());
            mine.category = chosen.unwrap_or_default();
            changed = true;
        }
        let asks_nothing = mine.search.trim().is_empty() && mine.category.is_empty();
        if changed {
            load(shell);
        }
        look::small(ui, &tf("p3.skills.count", &[&found.hits.len()]));
        if found.hits.is_empty() {
            let (title, text) = if asks_nothing {
                ("p3.skills.emptyTitle", "p3.skills.emptyBody")
            } else {
                ("p3.skills.noMatch", "truth.emptyDesc")
            };
            look::strong(ui, t(title));
            look::note(ui, t(text));
        }
        for hit in &found.hits {
            ui.separator();
            ui.scope_id(Id::new(&hit.skill.id), |ui| one(ui, shell, hit));
        }
    });
}

fn top(ui: &mut Ui, shell: &mut Shell, stats: &SkillStats) {
    look::section(ui, t("p3.tab.skills"), |ui| {
        look::note(ui, t("p3.skills.desc"));
        super::figures(
            ui,
            &[
                (number(stats.total), t("p3.skills.statTotal"), look::VIOLET),
                (
                    number(stats.enabled),
                    t("p3.skills.statEnabled"),
                    look::GREEN,
                ),
                (number(stats.managed), t("p3.skills.statManaged"), look::SKY),
                (
                    number(stats.host_visible),
                    t("p3.skills.statHost"),
                    look::AMBER,
                ),
                (
                    number(stats.catalog_tokens_all),
                    t("p3.skills.statCatalogTok"),
                    look::VIOLET,
                ),
                (
                    number(stats.body_tokens_total),
                    t("p3.skills.statBodyTok"),
                    look::VIOLET,
                ),
            ],
        );
        let busy = shell.here.skills.busy;
        ui.horizontal(|ui| {
            ui.add_enabled(!busy, |ui| {
                if look::main_button(ui, t("p3.skills.sync")) {
                    sync(shell);
                }
            });
            ui.add_enabled(!busy && stats.host_visible > 0, |ui| {
                if look::small_button(ui, t("p3.skills.adopt")) {
                    let button = t("p3.skills.adopt");
                    shell.confirm(t("p3.skills.adoptConfirm"), button, |shell| {
                        change(
                            shell,
                            "skills_adopt",
                            |store| store.adopt_skills("global"),
                            |done| report("p3.skills.adoptDone", done),
                        );
                    });
                }
            });
            ui.add_enabled(!busy && stats.managed > 0, |ui| {
                if look::small_button(ui, t("p3.skills.restore")) {
                    let button = t("p3.skills.restore");
                    shell.confirm(t("p3.skills.restoreConfirm"), button, |shell| {
                        change(
                            shell,
                            "skills_restore",
                            |store| store.restore_skills(None),
                            |done| report("p3.skills.restoreDone", done),
                        );
                    });
                }
            });
        });
    });
}

fn report(key: &str, done: &cortex_core::skills::SkillMutationReport) -> String {
    let text = tf(key, &[&done.changed, &done.skipped]);
    match done.errors.first() {
        Some(why) => format!("{text}. {why}"),
        None => text,
    }
}

fn sync(shell: &mut Shell) {
    let root = super::root(shell);
    change(
        shell,
        "skills_sync",
        move |store| store.sync_skills(root.as_deref()),
        |r| {
            let ms = r.duration_ms;
            tf(
                "p3.skills.syncDone",
                &[
                    &r.scanned_files,
                    &r.added,
                    &r.updated,
                    &r.unchanged,
                    &r.removed,
                    &ms,
                ],
            )
        },
    );
}

fn one(ui: &mut Ui, shell: &mut Shell, hit: &SkillHit) {
    let skill = &hit.skill;
    let mut on = skill.enabled;
    let mut turned = false;
    let mut about = vec![
        skill.category_path.clone(),
        skill.source_kind.clone(),
        tf("p3.skills.bodyTokens", &[&number(skill.body_tokens)]),
    ];
    if skill.managed {
        about.push(t("p3.skills.managed").into());
    }
    if skill.use_count > 0 {
        about.push(tf("p3.skills.used", &[&skill.use_count]));
    }
    let busy = shell.here.skills.busy;
    ui.spacing = 5.0;
    look::line(
        ui,
        |ui| {
            look::strong(ui, &skill.name);
            look::small(ui, &about.join(" · "));
        },
        |ui| {
            ui.add_enabled(!busy, |ui| {
                let toggle = ui.add(Toggle::new(&mut on));
                let name = format!("{}: {}", t("p3.skills.enabled"), skill.name);
                ui.ctx.access_label(toggle.id, &name);
                turned = toggle.changed();
            });
        },
    );
    let description = skill.description.trim();
    let missing = description.is_empty();
    look::note(
        ui,
        if missing {
            t("p3.skills.noDescription")
        } else {
            description
        },
    );
    if turned {
        let id = skill.id.clone();
        change(
            shell,
            "skills_set_enabled",
            move |store| store.set_skill_enabled(&id, on),
            |_| t("saved").into(),
        );
    }
    let is_open = shell
        .here
        .skills
        .body
        .as_ref()
        .is_some_and(|(id, _)| *id == skill.id);
    ui.horizontal(|ui| {
        let text = if is_open {
            "common.close"
        } else {
            "p3.skills.inspect"
        };
        if look::small_button(ui, t(text)) {
            if is_open {
                shell.here.skills.body = None;
            } else {
                let id = skill.id.clone();
                shell.with_store(
                    "skills_load",
                    move |store| store.load_skill_body(&id),
                    |shell, (skill, body)| shell.here.skills.body = Some((skill.id, body)),
                );
            }
        }
        if look::small_button(ui, t("p3.skills.changeCategory")) {
            let id = skill.id.clone();
            let (text, now) = (t("p3.skills.categoryInput"), skill.category_path.clone());
            shell.prompt(text, now, t("p3.save"), move |shell, category| {
                change(
                    shell,
                    "skills_set_category",
                    move |store| store.set_skill_category(&id, &category),
                    |_| t("p3.skills.categorySaved").into(),
                );
            });
        }
    });
    if let Some((_, body)) = shell.here.skills.body.as_ref().filter(|_| is_open) {
        look::pre(ui, "skill body", body);
    }
}
