//! Facts, claims and sources with what speaks for and against them.

use std::collections::HashMap;

use cortex_core::api::{GraphNode, graph_data_with_code};
use rust_glass::prelude::*;

use super::{Found, ago, number, review};
use crate::look;
use crate::shell::Shell;
use crate::words::{self, t, tf};

/// So many are drawn at once; a search finds the others.
const SHOWN: usize = 200;

#[derive(Default)]
pub struct State {
    found: Found<Vec<Row>>,
    tab: usize,
    search: String,
}

struct Row {
    node: GraphNode,
    evidence: usize,
    against: usize,
}

impl Row {
    fn is_disputed(&self) -> bool {
        self.against > 0 || self.node.status == "refuted"
    }

    fn is_in(&self, tab: usize) -> bool {
        match tab {
            1 => matches!(self.node.status.as_str(), "unverified" | "hypothesis"),
            2 => self.node.status == "verified",
            3 => self.is_disputed(),
            _ => true,
        }
    }

    fn has(&self, wanted: &str) -> bool {
        let n = &self.node;
        let texts = [&n.title, &n.summary, &n.kind, &n.status];
        let mut texts = texts.into_iter().chain(&n.tags);
        wanted.is_empty() || texts.any(|text| text.to_lowercase().contains(wanted))
    }
}

pub fn load(shell: &mut Shell) {
    shell.read(
        "graph",
        |p| &mut p.ledger.found,
        |store, project| {
            let graph = graph_data_with_code(store, project, false)?;
            let mut evidence: HashMap<&str, usize> = HashMap::new();
            let mut against: HashMap<&str, usize> = HashMap::new();
            for edge in &graph.edges {
                match edge.relation.as_str() {
                    "supports" => *evidence.entry(&edge.target).or_default() += 1,
                    "contradicts" => {
                        *against.entry(&edge.source).or_default() += 1;
                        *against.entry(&edge.target).or_default() += 1;
                    }
                    _ => {}
                }
            }
            let rows = graph
                .nodes
                .iter()
                .filter(|n| matches!(n.kind.as_str(), "fact" | "claim" | "source"));
            let mut rows: Vec<Row> = rows
                .map(|node| Row {
                    evidence: evidence.get(node.id.as_str()).copied().unwrap_or(0),
                    against: against.get(node.id.as_str()).copied().unwrap_or(0),
                    node: node.clone(),
                })
                .collect();
            rows.sort_by_key(|r| {
                std::cmp::Reverse((r.is_disputed(), r.against, r.node.updated_at))
            });
            Ok(rows)
        },
    );
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    super::heading(ui, t("truth.title"), t("truth.subtitle"));
    review::show(ui, shell);
    look::section(ui, t("truth.bannerTitle"), |ui| {
        look::note(ui, t("truth.banner"));
    });
    let mut again = false;
    let found = shell.here.pages.ledger.found.draw(ui, &mut again);
    if again {
        load(shell);
    }
    let Some(rows) = found else { return };
    look::panel(ui, |ui| table(ui, shell, &rows));
}

fn table(ui: &mut Ui, shell: &mut Shell, rows: &[Row]) {
    if rows.is_empty() {
        look::strong(ui, t("truth.emptyAllTitle"));
        look::note(ui, t("truth.emptyAllDesc"));
        return;
    }
    let said = |status: &str| {
        let list = rows
            .iter()
            .filter(|r| r.node.kind != "source" && r.node.status == status);
        number(list.count() as i64)
    };
    let disputed = rows.iter().filter(|r| r.is_disputed()).count() as i64;
    super::figures(
        ui,
        &[
            (said("verified"), t("truth.stat.verified"), look::GREEN),
            (said("derived"), t("truth.stat.derived"), look::SKY),
            (said("hypothesis"), t("truth.stat.hypotheses"), look::AMBER),
            (number(disputed), t("truth.stat.disputed"), look::RED),
        ],
    );
    let names: Vec<String> = ["all", "needs", "verified", "disputed"]
        .iter()
        .enumerate()
        .map(|(tab, name)| {
            let count = rows.iter().filter(|r| r.is_in(tab)).count();
            format!("{} ({count})", t(&format!("truth.tab.{name}")))
        })
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mine = &mut shell.here.pages.ledger;
    look::tabs(ui, &mut mine.tab, &names);
    look::search(ui, t("truth.searchPlaceholder"), &mut mine.search);
    let wanted = mine.search.trim().to_lowercase();
    let list: Vec<&Row> = rows
        .iter()
        .filter(|r| r.is_in(mine.tab) && r.has(&wanted))
        .collect();
    look::small(
        ui,
        &tf(
            "truth.filteredCount",
            &[&list.len().min(SHOWN), &rows.len()],
        ),
    );
    look::small(ui, t("truth.sortNote"));
    if list.is_empty() {
        look::strong(ui, t("truth.emptyTitle"));
        look::note(ui, t("truth.emptyDesc"));
    }
    for row in list.into_iter().take(SHOWN) {
        let node = &row.node;
        let mut about = vec![
            words::named("kind", &node.kind),
            words::named("status", &node.status),
            words::percent(node.confidence),
        ];
        if row.is_disputed() {
            about.push(t("truth.disputedTag").into());
        }
        if row.evidence > 0 {
            about.push(tf("truth.evidenceTitle", &[&row.evidence]));
        }
        if row.against > 0 {
            about.push(tf("truth.contradictionsTitle", &[&row.against]));
        }
        about.push(ago(node.updated_at));
        let color = super::status_color(if row.is_disputed() {
            "refuted"
        } else {
            &node.status
        });
        if look::entry(ui, color, &node.title, &about.join(" · "), &node.summary) {
            super::memory::open(shell, &node.id);
        }
    }
}
