//! Settings of this computer: the window itself, features, skills, code,
//! extensions and rolling context.

use cortex_core::diag::{DiagExportOutcome, ExportOptions, write_export};
use cortex_core::store::StorageOptimizeReport;
use rust_glass::prelude::*;

use super::{code, extensions, features, number, rolling, skills};
use crate::look;
use crate::shell::{Page, Shell};
use crate::words::{self, t, tf};

/// Names of the tabs, as they are kept until the next start.
pub const TABS: [&str; 6] = [
    "general",
    "features",
    "skills",
    "code",
    "extensions",
    "rolling",
];
const BRAIN_CREDIT: &str = "Kristen Browne; Heidi Schlehlein. 2023. 3D Reference Organ for Brain, \
                            Male v1.3. https://doi.org/10.48539/HBM929.XKCL.339.";

#[derive(Default)]
pub struct State {
    tab: Option<usize>,
    stored: Option<StorageOptimizeReport>,
    exported: Option<DiagExportOutcome>,
}

fn tab(shell: &mut Shell) -> usize {
    if let Some(tab) = shell.here.settings.tab {
        return tab;
    }
    let kept = shell.kept("tab").as_str().unwrap_or_default();
    let tab = TABS.iter().position(|t| *t == kept).unwrap_or(0);
    shell.here.settings.tab = Some(tab);
    tab
}

pub fn go(shell: &mut Shell, name: &str) {
    if let Some(tab) = TABS.iter().position(|t| *t == name) {
        shell.here.settings.tab = Some(tab);
        shell.keep("tab", name.into());
    }
    shell.show(Page::Settings);
}

pub fn opened(shell: &mut Shell) {
    match TABS[tab(shell)] {
        "features" => features::load(shell),
        "skills" => skills::load(shell),
        "code" => code::load(shell),
        "extensions" => extensions::load(shell),
        "rolling" => rolling::load(shell),
        _ => crate::update::load(shell),
    }
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    super::heading(ui, t("settings.title"), t("settings.subtitle"));
    let mut at = tab(shell);
    let names = TABS.map(|name| t(&format!("p3.tab.{name}")));
    if look::tabs(ui, &mut at, &names) {
        go(shell, TABS[at]);
    }
    ui.scope_id(Id::new("tab").with(at), |ui| {
        ui.spacing = 14.0;
        match TABS[at] {
            "features" => features::show(ui, shell),
            "skills" => skills::show(ui, shell),
            "code" => code::show(ui, shell),
            "extensions" => extensions::show(ui, shell),
            "rolling" => rolling::show(ui, shell),
            _ => general(ui, shell),
        }
    });
}

fn general(ui: &mut Ui, shell: &mut Shell) {
    look::section(ui, t("settings.language"), |ui| {
        look::note(ui, t("settings.languageDesc"));
        let mut at = usize::from(words::is_turkish());
        if look::tabs(ui, &mut at, &["English", "Türkçe"]) {
            shell.change_language();
        }
    });
    crate::feel::show(ui, shell);
    look::section(ui, t("settings.colors"), |ui| {
        let mut on = look::has_safe_colors();
        if ui
            .add(Toggle::new(&mut on).label(t("settings.safeColors")))
            .changed()
        {
            look::use_safe_colors(on);
            shell.keep("safeColors", on.into());
            super::map::load(shell);
        }
        look::small(ui, t("settings.safeColorsDesc"));
    });
    look::card(
        ui,
        t("settings.shortcuts"),
        |ui| {
            if look::small_button(ui, t("app.more")) {
                shell.here.palette.keys = true;
            }
        },
        |ui| {
            look::note(ui, t("settings.shortcutsDesc"));
        },
    );
    crate::update::show(ui, shell, false);
    data(ui, shell);
    look::section(ui, t("settings.diagnostics"), |ui| {
        look::note(ui, t("settings.diagnosticsDesc"));
        look::small(ui, t("settings.diagnosticsPrivacy"));
        if look::small_button(ui, t("settings.diagnosticsBtn")) {
            export(shell);
        }
        look::small(ui, t("settings.diagnosticsHint"));
        if let Some(done) = &shell.here.settings.exported {
            look::small(ui, t("settings.diagnosticsPath"));
            look::copy_box(ui, &done.path);
        }
    });
    look::section(ui, t("settings.reset"), |ui| {
        look::note(ui, t("app.resetText"));
        if look::small_button(ui, t("settings.resetBtn")) {
            shell.confirm(t("app.resetText"), t("settings.resetBtn"), |shell| {
                shell.forget_kept();
                shell.here.settings.tab = Some(0);
                shell.say(t("settings.resetDone"));
            });
        }
    });
    look::section(ui, t("settings.about"), |ui| {
        look::note(ui, t("settings.aboutDesc"));
        look::small(
            ui,
            &format!("{}: {}", t("settings.version"), env!("CARGO_PKG_VERSION")),
        );
        look::small(
            ui,
            &format!("{}: {}", t("settings.license"), t("settings.licenseValue")),
        );
        look::small(ui, &tf("settings.credits", &[&BRAIN_CREDIT]));
    });
}

fn data(ui: &mut Ui, shell: &mut Shell) {
    look::section(ui, t("settings.data"), |ui| {
        look::note(ui, t("settings.dataDesc"));
        let Some(boot) = shell.here.boot.get() else {
            return;
        };
        look::small(ui, t("settings.dataDir"));
        look::copy_box(ui, &boot.data_dir);
        let mut line = |key: &str, value: &str| {
            look::small(ui, &format!("{}: {value}", t(key)));
        };
        line("settings.dbSize", &words::size(boot.db_bytes));
        let dim = boot.embedding_dim;
        let embedding = tf("settings.embeddingValue", &[&boot.embedding_model, &dim]);
        line("settings.embedding", &embedding);
        let tools = tf("settings.mcpTools", &[&boot.mcp_tool_count]);
        let tokens = tf(
            "settings.mcpTokens",
            &[&number(boot.mcp_tool_tokens as i64)],
        );
        line("settings.mcp", &format!("{tools} · {tokens}"));
        look::small(ui, t("settings.localNote"));
        ui.separator();
        look::note(ui, t("p3.storage.desc"));
        if look::small_button(ui, t("p3.storage.optimize")) {
            shell.with_store(
                "optimize_storage",
                |store| store.optimize_storage(),
                |shell, done| {
                    let freed = words::size(done.saved_bytes.max(0) as u64);
                    shell.say(tf("p3.storage.done", &[&freed]));
                    shell.here.settings.stored = Some(done);
                    super::load_boot(shell);
                },
            );
        }
        if let Some(done) = &shell.here.settings.stored {
            let (before, after) = (
                words::size(done.db_bytes_before),
                words::size(done.db_bytes_after),
            );
            let text = tf(
                "p3.storage.result",
                &[&before, &after, &done.embeddings_requantized],
            );
            look::small(ui, &text);
        }
    });
}

fn export(shell: &mut Shell) {
    shell.with_own_store(
        "diagnostics_export",
        |store| {
            write_export(
                store,
                env!("CARGO_PKG_VERSION"),
                None,
                ExportOptions::default(),
            )
        },
        |shell, result| match result {
            Ok(done) => {
                let size = words::size(done.bytes);
                shell.say(tf("settings.diagnosticsDone", &[&done.file_name, &size]));
                shell.here.settings.exported = Some(done);
            }
            Err(why) => shell.say(super::problem(&why)),
        },
    );
}
