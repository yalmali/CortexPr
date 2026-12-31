//! Connects the coding tools of this computer to Cortex. Nothing is written
//! before the user has seen the change and said yes.

use cortex_core::integrations::{
    ApplyOutcome, IntegrationInfo, IntegrationPaths, IntegrationPreview, SKILL_MD,
    integration_apply, integration_infos, integration_preview, integration_revoke,
};
use cortex_core::mcp::{tool_definitions_for, tool_list_tokens_for};
use rust_glass::prelude::*;

use super::{Found, number};
use crate::look;
use crate::shell::Shell;
use crate::words::{self, t, tf};

const HOST: &str = "opencode";

#[derive(Default)]
pub struct State {
    found: Found<Hosts>,
    preview: Option<IntegrationPreview>,
    wrong: String,
    done: Option<ApplyOutcome>,
}

struct Hosts {
    hosts: Vec<IntegrationInfo>,
    tools: Vec<String>,
    tokens: usize,
}

/// With a project its own instruction files are looked after too. A folder that
/// is gone must not turn into "for the whole computer".
fn paths(root: Option<&std::path::Path>) -> cortex_core::Result<IntegrationPaths> {
    let mut paths = IntegrationPaths::from_env();
    if let Some(root) = root {
        paths.project_root = Some(cortex_core::config::canonicalize_path(root)?);
    }
    Ok(paths)
}

/// The page also works when no project is open yet.
fn with_paths<T: Send + 'static>(
    shell: &mut Shell,
    name: &'static str,
    work: impl FnOnce(&IntegrationPaths) -> cortex_core::Result<T> + Send + 'static,
    then: impl FnOnce(&mut Shell, Result<T, String>) + Send + 'static,
) {
    let root = super::root(shell);
    let turn = shell.here.turn;
    shell.with_own_store(
        name,
        move |_| work(&paths(root.as_deref())?),
        move |shell, result| {
            if shell.here.turn == turn {
                then(shell, result);
            }
        },
    );
}

pub fn load(shell: &mut Shell) {
    let asked = shell.here.pages.tools.found.ask();
    let root = super::root(shell);
    let turn = shell.here.turn;
    shell.with_store_or(
        "integrations",
        move |store| {
            let tools = tool_definitions_for(store);
            let tools = tools.iter().filter_map(|tool| tool["name"].as_str());
            Ok(Hosts {
                hosts: integration_infos(&paths(root.as_deref())?),
                tools: tools.map(str::to_string).collect(),
                tokens: tool_list_tokens_for(store),
            })
        },
        move |shell, result| {
            if shell.here.turn == turn {
                shell.here.pages.tools.found.take(asked, result);
            }
        },
    );
}

fn look_first(shell: &mut Shell) {
    shell.here.pages.tools.wrong.clear();
    with_paths(
        shell,
        "integration_preview",
        |paths| integration_preview(paths, HOST),
        |shell, result| {
            let mine = &mut shell.here.pages.tools;
            match result {
                Ok(preview) => mine.preview = Some(preview),
                Err(why) => mine.wrong = super::problem(&why),
            }
        },
    );
}

fn change(shell: &mut Shell, connect: bool) {
    let name = if connect {
        "integration_apply"
    } else {
        "integration_revoke"
    };
    with_paths(
        shell,
        name,
        move |paths| {
            if connect {
                integration_apply(paths, HOST)
            } else {
                integration_revoke(paths, HOST)
            }
        },
        move |shell, result| {
            let mine = &mut shell.here.pages.tools;
            match result {
                Ok(done) => {
                    mine.preview = None;
                    mine.done = connect.then_some(done);
                    shell.say(t(if connect {
                        "connect.applied"
                    } else {
                        "connect.revoked"
                    }));
                    load(shell);
                }
                Err(why) => mine.wrong = super::problem(&why),
            }
        },
    );
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    super::heading(ui, t("connect.title"), t("connect.subtitle"));
    let mut again = false;
    let found = shell.here.pages.tools.found.draw(ui, &mut again);
    if again {
        load(shell);
    }
    if let Some(found) = found {
        for host in found.hosts.iter().filter(|h| h.target == HOST) {
            first(ui, shell, host);
        }
        look::section(ui, t("connect.otherTitle"), |ui| {
            look::note(ui, t("connect.otherSubtitle"));
            for host in found.hosts.iter().filter(|h| h.target != HOST) {
                ui.separator();
                other(ui, host);
            }
        });
        let tokens = tf("connect.toolsCost", &[&number(found.tokens as i64)]);
        let count = tf("connect.toolsCount", &[&found.tools.len()]);
        look::section(ui, t("connect.toolsTitle"), |ui| {
            look::note(ui, t("connect.toolsSubtitle"));
            look::small(ui, &format!("{count} · {tokens}"));
            for tool in &found.tools {
                let about = words::find(&format!("tool.{tool}.desc")).unwrap_or("");
                look::fact(ui, look::VIOLET, tool, about, "");
            }
        });
    }
    look::folded(ui, t("connect.skillTitle"), |ui| {
        look::note(ui, t("connect.skillSubtitle"));
        if look::small_button(ui, t("connect.skillCopy")) {
            ui.ctx.copy_text(SKILL_MD);
            ui.ctx.toast(Some(Icon::Check), t("connect.skillCopied"));
        }
        look::pre(ui, "skill", SKILL_MD);
    });
    look::section(ui, t("connect.coreTitle"), |ui| {
        look::note(ui, t("connect.coreDesc"));
    });
}

fn state(ui: &mut Ui, good: bool, yes: &str, no: &str) {
    ui.horizontal(|ui| {
        look::dot(ui, if good { look::GREEN } else { look::AMBER });
        look::small(ui, t(if good { yes } else { no }));
    });
}

fn first(ui: &mut Ui, shell: &mut Shell, host: &IntegrationInfo) {
    let is_connected = host.configured || host.skill_installed;
    look::section(ui, &host.name, |ui| {
        look::note(ui, &tf("connect.hostDesc", &[&host.name]));
        ui.horizontal(|ui| {
            state(ui, host.detected, "connect.detected", "connect.notDetected");
            state(
                ui,
                host.configured,
                "connect.mcpConfigured",
                "connect.mcpNotConfigured",
            );
            state(
                ui,
                host.skill_installed,
                "connect.skillInstalled",
                "connect.skillNotInstalled",
            );
        });
        let there = |is: bool| {
            t(if is {
                "connect.exists"
            } else {
                "connect.missing"
            })
        };
        let config = there(host.config_exists);
        look::small(
            ui,
            &format!("{}: {} ({config})", t("connect.config"), host.config_path),
        );
        if let Some(path) = &host.skill_path {
            let skill = there(host.skill_installed);
            look::small(ui, &format!("{}: {path} ({skill})", t("connect.skill")));
        }
        let busy = shell.work.is_busy();
        let has_preview = shell.here.pages.tools.preview.is_some();
        ui.add_enabled(!busy, |ui| {
            ui.horizontal(|ui| {
                if has_preview {
                    if look::main_button(ui, t("connect.apply")) {
                        let text = [
                            "connect.applyModalTitle",
                            "connect.applyModalBody",
                            "connect.applyModalBackup",
                        ];
                        let text = text.map(t).join("\n\n");
                        shell.confirm(text, t("connect.applyModalConfirm"), |shell| {
                            change(shell, true);
                        });
                    }
                    if look::small_button(ui, t("common.cancel")) {
                        shell.here.pages.tools.preview = None;
                    }
                } else if look::main_button(ui, t("connect.preview")) {
                    look_first(shell);
                }
                if is_connected && look::danger_button(ui, t("connect.revoke")) {
                    let text = ["connect.revokeModalTitle", "connect.revokeModalBody"];
                    let text = text.map(t).join("\n\n");
                    shell.confirm(text, t("connect.revokeModalConfirm"), |shell| {
                        change(shell, false);
                    });
                }
            });
        });
        let mine = &shell.here.pages.tools;
        if !mine.wrong.is_empty() {
            look::wrong(ui, &mine.wrong);
        }
        match &mine.preview {
            Some(preview) => difference(ui, preview),
            None => {
                look::small(ui, t("connect.applyHint"));
            }
        }
        if let Some(done) = &mine.done {
            ui.separator();
            look::strong(ui, t("connect.applyOutcome"));
            ui.label(&done.message);
            for (key, path) in [
                ("connect.backupCreated", &done.backup_path),
                ("connect.skillWritten", &done.skill_path),
            ] {
                if let Some(path) = path {
                    look::small(ui, &tf(key, &[path]));
                }
            }
        }
    });
}

fn difference(ui: &mut Ui, preview: &IntegrationPreview) {
    look::strong(ui, t("connect.previewTitle"));
    if preview.already_configured {
        look::note(ui, t("connect.alreadyConfigured"));
    }
    for line in &preview.diff_summary {
        look::small(ui, &format!("• {line}"));
    }
    let note = if preview.config_exists {
        "connect.backupNote"
    } else {
        "connect.newFileNote"
    };
    look::small(ui, t(note));
    let text = preview.diff_preview.as_ref().unwrap_or(&preview.snippet);
    look::difference(ui, "connect", text);
}

fn other(ui: &mut Ui, host: &IntegrationInfo) {
    ui.scope_id(Id::new(&host.target), |ui| {
        ui.spacing = 6.0;
        look::line(
            ui,
            |ui| {
                look::strong(ui, &host.name);
                let known = if host.configured {
                    "connect.configured"
                } else {
                    "connect.notConfigured"
                };
                let there = if host.detected {
                    "connect.detected"
                } else {
                    "connect.notDetected"
                };
                look::small(ui, &format!("{} · {}", t(there), t(known)));
            },
            |ui| {
                if look::small_button(ui, t("connect.copySnippet")) {
                    ui.ctx.copy_text(&host.snippet);
                    ui.ctx.toast(Some(Icon::Check), t("copied"));
                }
            },
        );
        look::small(ui, &tf("connect.manualDesc", &[&host.target, &host.name]));
        ui.collapsing(t("connect.snippet"), |ui| {
            look::pre(ui, "snippet", &host.snippet);
            if let Some(hint) = host.apply_hint.as_ref().filter(|h| h.contains('\n')) {
                look::pre(ui, "hint", hint);
            }
        });
    });
}
