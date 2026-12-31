//! Deterministic demo workspace so new users (and screenshots/tests) can see a
//! populated brain, context pack, truth ledger, checkpoint and hygiene report
//! without touching any real project.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use rusqlite::params;
use serde::Deserialize;

use crate::config::restrict_file;
use crate::error::Result;
use crate::model::{Project, RememberInput};
use crate::store::Store;

/// Ordered demo content: nodes, links and workspace fixtures live in one file
/// so the seeder stays a loop and the data is easy to review.
pub const DEMO_DATA: &str = include_str!("demo_data.json");

#[derive(Deserialize)]
struct DemoNode {
    key: String,
    kind: String,
    title: String,
    content: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    confidence: Option<f64>,
    #[serde(default)]
    source_url: Option<String>,
    #[serde(default)]
    file_path: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    evidence: Vec<String>,
    #[serde(default)]
    contradicts: Vec<String>,
    #[serde(default)]
    meta: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct DemoLink(String, String, String, Option<String>);

#[derive(Deserialize)]
struct DemoVerification {
    name: String,
    command: Option<String>,
    result: String,
    notes: Option<String>,
}

#[derive(Deserialize)]
struct DemoData {
    name: String,
    files: Vec<[String; 2]>,
    restrict: String,
    nodes: Vec<DemoNode>,
    links: Vec<DemoLink>,
    checkpoint: [String; 2],
    verification: DemoVerification,
    junk: [String; 2],
}

fn write_file(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, content)?;
    Ok(())
}

pub fn seed_demo(store: &Store) -> Result<Project> {
    let data: DemoData = serde_json::from_str(DEMO_DATA)?;
    let ws = store.paths().root.join("demo-workspace");
    if ws.is_dir() {
        // Seeded before: what the user changed there stays.
        let project = store.ensure_project_at(&ws)?;
        if store.stats(&project.id)?.total_nodes > 0 {
            return Ok(project);
        }
    }
    for [path, content] in &data.files {
        write_file(&ws.join(path), content)?;
    }
    let mut project = store.ensure_project_at(&ws)?;
    store.conn.execute(
        "UPDATE projects SET name = ?1 WHERE id = ?2",
        params![&data.name, &project.id],
    )?;
    let _ = restrict_file(&ws.join(&data.restrict));

    let mut ids: HashMap<String, String> = HashMap::new();
    for n in &data.nodes {
        let outcome = store.remember(
            &project.id,
            RememberInput {
                kind: Some(n.kind.clone()),
                title: n.title.clone(),
                content: n.content.clone(),
                status: n.status.clone(),
                confidence: n.confidence,
                source_url: n.source_url.clone(),
                file_path: n.file_path.clone(),
                tags: n.tags.clone(),
                evidence_ids: n
                    .evidence
                    .iter()
                    .filter_map(|k| ids.get(k).cloned())
                    .collect(),
                contradicts_ids: n
                    .contradicts
                    .iter()
                    .filter_map(|k| ids.get(k).cloned())
                    .collect(),
                meta: n.meta.clone(),
                ..Default::default()
            },
        )?;
        ids.insert(n.key.clone(), outcome.node.id);
    }
    for DemoLink(from, to, relation, note) in &data.links {
        if let (Some(f), Some(t)) = (ids.get(from), ids.get(to)) {
            store.link(&project.id, f, t, relation, note.as_deref())?;
        }
    }

    let cp =
        store.create_checkpoint(&project.id, Some(&data.checkpoint[0]), &data.checkpoint[1])?;
    store.record_verification(
        &project.id,
        Some(&cp.id),
        &data.verification.name,
        data.verification.command.as_deref(),
        &data.verification.result,
        data.verification.notes.as_deref(),
        None,
    )?;
    // A harmless junk file so the Workspace view has something real to find/clean.
    write_file(&ws.join(&data.junk[0]), &data.junk[1])?;

    project = store.require_project(&project.id)?;
    Ok(project)
}
