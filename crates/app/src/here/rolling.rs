//! Streams of raw text that are folded together piece by piece.

use cortex_core::Store;
use cortex_core::rolling::{
    RollAttribution, RollChunkInput, RollDecisionInput, RollExpandReport, RollRenderReport,
    RollStreamSummary,
};
use rust_glass::prelude::*;

use super::{Found, number};
use crate::look;
use crate::shell::Shell;
use crate::words::{t, tf};

#[derive(Default)]
pub struct State {
    found: Found<Streams>,
    /// As it is typed; `key` makes a name of it.
    stream: String,
    kind: String,
    text: String,
    summary: String,
    topic: String,
    decision: String,
    supersedes: String,
    raw: Option<RollExpandReport>,
    busy: bool,
}

struct Streams {
    is_on: bool,
    all: Vec<RollStreamSummary>,
    /// The chosen one; an error is told, as the stream is there.
    text: Option<Result<RollRenderReport, String>>,
}

fn key(typed: &str) -> String {
    match typed.trim().to_lowercase() {
        name if name.is_empty() => "default".into(),
        name => name,
    }
}

pub fn load(shell: &mut Shell) {
    let stream = key(&shell.here.pages.rolling.stream);
    shell.read(
        "roll_list",
        |p| &mut p.rolling.found,
        move |store, project| {
            let settings = store.list_settings()?;
            let on = settings.iter().find(|s| s.key == "rolling.enabled");
            let is_on = on.is_none_or(|s| s.value != false);
            if !is_on {
                return Ok(Streams {
                    is_on,
                    all: Vec::new(),
                    text: None,
                });
            }
            let all = store.roll_list(project)?;
            let is_there = all.iter().any(|s| s.stream == stream);
            let text = is_there.then(|| {
                store
                    .roll_render(project, &stream)
                    .map_err(|e| e.to_string())
            });
            Ok(Streams { is_on, all, text })
        },
    );
}

/// Something with the chosen stream; `then` empties the form and tells it.
fn act<T: Send + 'static>(
    shell: &mut Shell,
    name: &'static str,
    label: &'static str,
    work: impl FnOnce(&Store, &str, &str) -> cortex_core::Result<T> + Send + 'static,
    then: impl FnOnce(&mut State, T) -> String + Send + 'static,
) {
    let mine = &mut shell.here.pages.rolling;
    mine.busy = true;
    mine.stream = key(&mine.stream);
    let stream = mine.stream.clone();
    shell.with_project_or(
        name,
        move |store, project| work(store, project, &stream),
        move |shell, result| {
            let mine = &mut shell.here.pages.rolling;
            mine.busy = false;
            match result {
                Ok(done) => {
                    let said = then(mine, done);
                    if !said.is_empty() {
                        shell.say(said);
                    }
                }
                Err(why) => {
                    let label = t(label).trim_end_matches('…');
                    shell.say(tf("p3.roll.actionFailed", &[&label, &super::problem(&why)]));
                }
            }
            load(shell);
        },
    );
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    if shell.here.project.is_none() {
        look::section(ui, t("p3.roll.title"), |ui| {
            look::note(ui, t("p3.roll.needProject"));
        });
        return;
    }
    let mut again = false;
    let found = shell.here.pages.rolling.found.draw(ui, &mut again);
    if again {
        load(shell);
    }
    let Some(found) = found else { return };
    if !found.is_on {
        look::section(ui, t("p3.roll.disabledTitle"), |ui| {
            look::note(ui, t("p3.roll.disabledDesc"));
            if look::main_button(ui, t("turnOn")) {
                shell.with_store(
                    "settings_set",
                    |store| store.save_setting("rolling.enabled", &true.into()),
                    |shell, _| load(shell),
                );
            }
        });
        return;
    }
    let name = key(&shell.here.pages.rolling.stream);
    let status = found.all.iter().find(|s| s.stream == name);
    top(ui, shell, &found.all, status);
    append(ui, shell);
    compact(ui, shell, status);
    decide(ui, shell);
    preview(ui, shell, &found, status);
    if let Some(status) = status {
        end(ui, shell, status);
    }
}

fn top(
    ui: &mut Ui,
    shell: &mut Shell,
    all: &[RollStreamSummary],
    status: Option<&RollStreamSummary>,
) {
    look::section(ui, t("p3.roll.title"), |ui| {
        look::note(ui, t("p3.roll.subtitle"));
        let mine = &mut shell.here.pages.rolling;
        look::field(ui, t("p3.roll.streamName"), &mut mine.stream, "default");
        let mut open = look::small_button(ui, t("p3.roll.reload"));
        if !all.is_empty() {
            look::small(ui, t("p3.roll.streams"));
        }
        for stream in all {
            let is_open = status.is_some_and(|s| s.stream == stream.stream);
            if look::row(ui, Icon::Layers, &stream.stream, is_open) {
                mine.stream = stream.stream.clone();
                open = true;
            }
        }
        if let Some(s) = status {
            let count = |n: usize| number(n as i64);
            super::figures(
                ui,
                &[
                    (count(s.blocks), t("p3.roll.blocks"), look::VIOLET),
                    (count(s.tail_chunks), t("p3.roll.tailChunks"), look::SKY),
                    (number(s.tail_tokens), t("p3.roll.tailTokens"), look::SKY),
                    (
                        count(s.archived_chunks),
                        t("p3.roll.archivedChunks"),
                        look::AMBER,
                    ),
                    (number(s.saved_tokens), t("p3.roll.saved"), look::GREEN),
                    (
                        count(s.active_decisions),
                        t("p3.roll.activeDecisions"),
                        look::VIOLET,
                    ),
                    (
                        count(s.superseded_decisions),
                        t("p3.roll.supersededDecisions"),
                        look::AMBER,
                    ),
                ],
            );
            let raw = number(s.compacted_source_tokens);
            let after = number(s.compacted_tokens);
            look::small(ui, &format!("{}: {raw} → {after}", t("p3.roll.compacted")));
            look::small(
                ui,
                &format!("{}: {}", t("p3.roll.prefixHash"), s.prefix_hash),
            );
            look::small(ui, t("p3.roll.cacheCaveat"));
            if s.rebase_suggested {
                look::note(ui, t("p3.roll.rebaseHint"));
            }
        }
        look::small(ui, t("p3.roll.how"));
        if open {
            shell.here.pages.rolling.raw = None;
            load(shell);
        }
    });
}

fn append(ui: &mut Ui, shell: &mut Shell) {
    look::section(ui, t("p3.roll.appendTitle"), |ui| {
        let mine = &mut shell.here.pages.rolling;
        look::field(ui, t("p3.roll.kind"), &mut mine.kind, "text");
        look::area(ui, t("p3.roll.appendLabel"), &mut mine.text, 4);
        let ready = !mine.busy && !mine.text.trim().is_empty();
        let mut go = false;
        ui.add_enabled(ready, |ui| {
            go = look::main_button(ui, t("p3.roll.appendBtn"))
        });
        if go {
            let kind = Some(mine.kind.trim().to_string()).filter(|k| !k.is_empty());
            let chunk = RollChunkInput {
                kind,
                text: mine.text.clone(),
            };
            act(
                shell,
                "roll_append",
                "p3.roll.appendBtn",
                move |store, project, stream| store.roll_append(project, stream, &[chunk]),
                |mine, done| {
                    mine.text.clear();
                    let (from, to) = (done.first_seq, done.last_seq);
                    tf(
                        "p3.roll.appended",
                        &[&done.appended, &from, &to, &done.redacted],
                    )
                },
            );
        }
    });
}

fn compact(ui: &mut Ui, shell: &mut Shell, status: Option<&RollStreamSummary>) {
    look::section(ui, t("p3.roll.compactTitle"), |ui| {
        let mine = &mut shell.here.pages.rolling;
        look::area(ui, t("p3.roll.summaryLabel"), &mut mine.summary, 4);
        look::small(ui, t("p3.roll.summaryHint"));
        let has_tail = !mine.busy && status.is_some_and(|s| s.tail_chunks > 0);
        let has_summary = !mine.summary.trim().is_empty();
        let mut with_summary = None;
        ui.horizontal(|ui| {
            ui.add_enabled(has_tail && has_summary, |ui| {
                if look::main_button(ui, t("p3.roll.compactSummaryBtn")) {
                    with_summary = Some(true);
                }
            });
            ui.add_enabled(has_tail, |ui| {
                if look::small_button(ui, t("p3.roll.compactExtractiveBtn")) {
                    with_summary = Some(false);
                }
            });
        });
        let Some(with_summary) = with_summary else {
            return;
        };
        let summary = with_summary.then(|| mine.summary.clone());
        act(
            shell,
            "roll_compact",
            "p3.roll.compactTitle",
            move |store, project, stream| {
                let who = RollAttribution::from_channel("gui");
                let summary = summary.as_deref();
                store.roll_compact_with_attribution(project, stream, summary, None, &[], &who)
            },
            |mine, done| {
                mine.summary.clear();
                let (before, after) = (number(done.source_tokens), number(done.summary_tokens));
                let saved = number(done.saved_tokens);
                let count = done.chunks_compacted;
                let block = done.block_seq;
                tf(
                    "p3.roll.compactedNotice",
                    &[&count, &block, &before, &after, &saved],
                )
            },
        );
    });
}

fn decide(ui: &mut Ui, shell: &mut Shell) {
    look::section(ui, t("p3.roll.decisionTitle"), |ui| {
        look::note(ui, t("p3.roll.decisionDesc"));
        let mine = &mut shell.here.pages.rolling;
        let hint = t("p3.roll.decisionKeyPlaceholder");
        look::field(ui, t("p3.roll.decisionKey"), &mut mine.topic, hint);
        let hint = t("p3.roll.decisionSupersedesPlaceholder");
        look::field(
            ui,
            t("p3.roll.decisionSupersedes"),
            &mut mine.supersedes,
            hint,
        );
        look::area(ui, t("p3.roll.decisionText"), &mut mine.decision, 2);
        let ready = !mine.busy && !mine.decision.trim().is_empty();
        let mut go = false;
        ui.add_enabled(ready, |ui| {
            go = look::main_button(ui, t("p3.roll.decisionBtn"))
        });
        if go {
            let old = mine
                .supersedes
                .split(',')
                .map(str::trim)
                .filter(|id| !id.is_empty());
            let input = RollDecisionInput {
                key: Some(mine.topic.trim().to_string()).filter(|k| !k.is_empty()),
                text: mine.decision.trim().to_string(),
                supersedes: old.map(str::to_string).collect(),
                ..Default::default()
            };
            act(
                shell,
                "roll_decide",
                "p3.roll.decisionBtn",
                move |store, project, stream| {
                    let who = RollAttribution::from_channel("gui");
                    store.roll_decide_with_attribution(project, stream, &input, &who)
                },
                |mine, done| {
                    mine.topic.clear();
                    mine.decision.clear();
                    mine.supersedes.clear();
                    tf("p3.roll.decisionRecorded", &[&done.id, &done.text])
                },
            );
        }
    });
}

fn preview(ui: &mut Ui, shell: &mut Shell, found: &Streams, status: Option<&RollStreamSummary>) {
    look::section(ui, t("p3.roll.previewTitle"), |ui| {
        match &found.text {
            None => {
                look::strong(ui, t("p3.roll.emptyPreview"));
                look::note(ui, t("p3.roll.emptyPreviewDetail"));
            }
            Some(Err(why)) => look::wrong(ui, &super::problem(why)),
            Some(Ok(text)) => {
                let numbers = [text.tokens, text.prefix_tokens, text.tail_tokens].map(number);
                let [all, prefix, tail] = &numbers;
                look::small(ui, &tf("p3.roll.previewMeta", &[all, prefix, tail]));
                if !text.hash_verified {
                    look::wrong(ui, t("p3.roll.hashWarning"));
                }
                look::pre(ui, "stream", &text.text);
            }
        }
        let mine = &shell.here.pages.rolling;
        if let Some(raw) = &mine.raw {
            let (block, tokens) = (raw.block_seq, number(raw.tokens));
            look::small(
                ui,
                &tf(
                    "p3.roll.expandedMeta",
                    &[&block, &tokens, &raw.chunks.len()],
                ),
            );
            let lines = raw
                .chunks
                .iter()
                .map(|c| format!("[{} {}]\n{}", c.seq, c.kind, c.text));
            look::pre(ui, "raw", &lines.collect::<Vec<_>>().join("\n\n"));
        }
        let ready = !mine.busy && status.is_some_and(|s| s.blocks > 0);
        ui.add_enabled(ready, |ui| {
            if look::small_button(ui, t("p3.roll.expandBtn")) {
                act(
                    shell,
                    "roll_expand",
                    "p3.roll.expandBtn",
                    |store, project, stream| store.roll_expand(project, stream, None),
                    |mine, raw| {
                        mine.raw = Some(raw);
                        String::new()
                    },
                );
            }
        });
    });
}

fn end(ui: &mut Ui, shell: &mut Shell, status: &RollStreamSummary) {
    look::section(ui, t("p3.roll.rebaseTitle"), |ui| {
        look::note(ui, t("p3.roll.rebaseDesc"));
        let busy = shell.here.pages.rolling.busy;
        ui.horizontal(|ui| {
            ui.add_enabled(!busy && status.blocks >= 2, |ui| {
                if look::small_button(ui, t("p3.roll.rebaseBtn")) {
                    let button = t("p3.roll.rebaseBtn").trim_end_matches('…');
                    shell.confirm(t("p3.roll.rebaseConfirm"), button, rebase);
                }
            });
            ui.add_enabled(!busy, |ui| {
                if look::danger_button(ui, t("p3.roll.resetBtn")) {
                    let text = tf("p3.roll.resetConfirm", &[&status.stream]);
                    let asked = status.stream.clone();
                    shell.confirm(text, t("p3.roll.resetBtn"), move |shell| {
                        reset(shell, asked)
                    });
                }
            });
        });
    });
}

fn rebase(shell: &mut Shell) {
    let summary = shell.here.pages.rolling.summary.trim().to_string();
    act(
        shell,
        "roll_rebase",
        "p3.roll.rebaseBtn",
        move |store, project, stream| {
            let summary = Some(summary.as_str()).filter(|s| !s.is_empty());
            store.roll_rebase(project, stream, summary)
        },
        |mine, done| {
            mine.summary.clear();
            mine.raw = None;
            let tokens = number(done.summary_tokens);
            tf(
                "p3.roll.rebasedNotice",
                &[&done.blocks_merged, &done.block_seq, &tokens],
            )
        },
    );
}

/// The stream that was asked about, whatever stands in the field by now.
fn reset(shell: &mut Shell, stream: String) {
    act(
        shell,
        "roll_reset",
        "p3.roll.resetBtn",
        move |store, project, _| store.roll_reset(project, &stream),
        |mine, done| {
            mine.raw = None;
            let chunks = done.removed_chunks + done.removed_archived;
            tf("p3.roll.resetDone", &[&done.removed_blocks, &chunks])
        },
    );
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_stream_name_is_lower_case_and_never_empty() {
        assert_eq!(super::key("  "), "default");
        assert_eq!(super::key(" Build "), "build");
    }
}
