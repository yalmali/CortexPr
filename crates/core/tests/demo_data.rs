use std::collections::{BTreeSet, HashMap};

use cortex_core::config::CorePaths;
use cortex_core::demo::{DEMO_DATA, seed_demo};
use cortex_core::store::Store;
use rusqlite::params;
use serde_json::Value;

/// BLAKE3 of the seeded rows; it guards the data against an accidental edit.
const DIGEST: &str = "8cd869b989a95761a177fe8ca2f8b88d9195b71f58e7cd7bd46c1e5980fde56e";

fn edge_line(from: usize, to: usize, relation: &str, note: &str) -> String {
    format!("{from}\x1f{to}\x1f{relation}\x1f{note}")
}

fn seeded_lines(store: &Store, pid: &str) -> (Vec<String>, BTreeSet<String>) {
    let conn = store.conn();
    let mut stmt = conn
        .prepare(
            "SELECT id, kind, title, content, status, confidence, source_url, file_path, tags, meta
             FROM nodes WHERE project_id = ?1 ORDER BY seq",
        )
        .unwrap();
    let mut id_index = HashMap::new();
    let mut lines = Vec::new();
    for (i, row) in stmt
        .query_map(params![pid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<f64>>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, String>(9)?,
            ))
        })
        .unwrap()
        .enumerate()
    {
        let (id, kind, title, content, status, conf, url, fp, tags, meta) = row.unwrap();
        id_index.insert(id, i);
        lines.push(
            [
                kind,
                title,
                content,
                status,
                conf.map(|c| c.to_string()).unwrap_or_default(),
                url.unwrap_or_default(),
                fp.unwrap_or_default(),
                tags,
                meta,
            ]
            .join("\x1f"),
        );
    }
    assert_eq!(lines.len(), 44);

    let mut stmt = conn
        .prepare(
            "SELECT from_id, to_id, relation, note FROM edges
             WHERE project_id = ?1 AND relation <> 'similar_to'",
        )
        .unwrap();
    let mut edges = BTreeSet::new();
    for row in stmt
        .query_map(params![pid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })
        .unwrap()
    {
        let (from, to, relation, note) = row.unwrap();
        edges.insert(edge_line(
            id_index[&from],
            id_index[&to],
            &relation,
            note.as_deref().unwrap_or(""),
        ));
    }
    (lines, edges)
}

#[test]
fn demo_seed_digest_matches_present_data() {
    let dir = tempfile::tempdir().unwrap();
    let paths = CorePaths::new(dir.path().join("data"));
    let store = Store::open(&paths).unwrap();
    let project = seed_demo(&store).unwrap();
    let data: Value = serde_json::from_str(DEMO_DATA).unwrap();
    assert_eq!(data["nodes"].as_array().unwrap().len(), 44);
    assert_eq!(data["links"].as_array().unwrap().len(), 40);

    let seeded = seeded_lines(&store, &project.id);

    let joined = format!(
        "{}\x1e{}",
        seeded.0.join("\n"),
        seeded.1.iter().cloned().collect::<Vec<_>>().join("\n")
    );
    let digest = blake3::hash(joined.as_bytes()).to_hex().to_string();
    assert_eq!(digest, DIGEST, "the demo data changed");
}
