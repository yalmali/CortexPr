use std::fs;

use cortex_core::config::CorePaths;
use cortex_core::model::RememberInput;
use cortex_core::store::Store;

struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    pid: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let p = store.ensure_project_at(&ws).unwrap();
    Fixture {
        _dir: dir,
        store,
        pid: p.id,
    }
}

#[test]
fn node_fts_is_contentless_with_stable_seq_and_supports_search_update_delete() {
    let f = fixture();
    let schema: String = f
        .store
        .conn()
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name='node_fts'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(schema.contains("content=''"), "not contentless: {schema}");
    assert!(
        schema.contains("contentless_delete=1"),
        "contentless_delete missing: {schema}"
    );
    assert!(
        !schema.contains("node_id"),
        "contentless table must not store node_id: {schema}"
    );
    let seq_index: i64 = f
        .store
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='idx_nodes_seq'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(seq_index, 1);
    // Contentless FTS has no shadow content table storing duplicated text.
    let content_shadow: i64 = f
        .store
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'node_fts_content'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        content_shadow, 0,
        "contentful node_fts_content shadow still exists"
    );

    let node = f
        .store
        .remember(
            &f.pid,
            RememberInput {
                kind: Some("fact".into()),
                title: "Alpha marker".into(),
                content: "First searchable content with alphaword.".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .node;
    assert!(
        !f.store
            .fts_candidates(&f.pid, "alphaword", 5)
            .unwrap()
            .is_empty(),
        "insert not searchable"
    );
    let seq: i64 = f
        .store
        .conn()
        .query_row("SELECT seq FROM nodes WHERE id=?1", [&node.id], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(seq > 0);
    let fts_rowid: i64 = f
        .store
        .conn()
        .query_row(
            "SELECT rowid FROM node_fts WHERE node_fts MATCH 'alphaword' LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fts_rowid, seq, "FTS rowid must equal stable node seq");

    // Update replaces the FTS row at the same stable seq.
    f.store
        .update_node(
            &f.pid,
            &node.id,
            Some("Beta marker"),
            Some("Second content with betaword only."),
            None,
            None,
            None,
        )
        .unwrap();
    assert!(
        f.store
            .fts_candidates(&f.pid, "alphaword", 5)
            .unwrap()
            .is_empty(),
        "old term still matches after update"
    );
    assert_eq!(
        f.store.fts_candidates(&f.pid, "betaword", 5).unwrap(),
        vec![node.id.clone()]
    );
    let seq_after: i64 = f
        .store
        .conn()
        .query_row("SELECT seq FROM nodes WHERE id=?1", [&node.id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(seq_after, seq, "seq must remain stable across update");

    // Delete removes the FTS entry and leaves no dangling row.
    f.store.delete_node(&f.pid, &node.id).unwrap();
    assert!(
        f.store
            .fts_candidates(&f.pid, "betaword", 5)
            .unwrap()
            .is_empty()
    );
    let fts_count: i64 = f
        .store
        .conn()
        .query_row("SELECT COUNT(*) FROM node_fts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(fts_count, 0);

    // Next node gets a fresh monotonic seq (never reuses the deleted rowid).
    let node2 = f
        .store
        .remember(
            &f.pid,
            RememberInput {
                kind: Some("fact".into()),
                title: "Gamma".into(),
                content: "Third content gammaword.".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .node;
    let seq2: i64 = f
        .store
        .conn()
        .query_row("SELECT seq FROM nodes WHERE id=?1", [&node2.id], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(seq2 > 0);
    assert_eq!(
        f.store.fts_candidates(&f.pid, "gammaword", 5).unwrap(),
        vec![node2.id.clone()]
    );
    assert!(
        f.store
            .fts_candidates(&f.pid, "betaword", 5)
            .unwrap()
            .is_empty(),
        "reused stable seq must not resurrect deleted FTS content"
    );
}
