use std::fs;

use cortex_core::config::CorePaths;
use cortex_core::eval::{run_trigram_eval, trigram_fixture_hash, trigram_fixtures};
use cortex_core::model::RememberInput;
use cortex_core::store::Store;

fn fixture() -> (tempfile::TempDir, Store, String) {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let p = store.ensure_project_at(&ws).unwrap();
    (dir, store, p.id)
}

#[test]
fn trigram_flag_defaults_off_and_indexes_sync_on_write_update_delete() {
    let (_dir, store, pid) = fixture();
    assert!(!store.setting_bool("retrieval.trigram"));
    let outcome = store
        .remember(
            &pid,
            RememberInput {
                kind: Some("fact".into()),
                title: "SQLite WAL busy_timeout".into(),
                content: "busy_timeout retries SQLITE_BUSY; roll_compact keeps prefixes.".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let node = outcome.node;
    let tri_count: i64 = store
        .conn()
        .query_row("SELECT COUNT(*) FROM node_fts_tri", [], |r| r.get(0))
        .unwrap();
    assert_eq!(tri_count, 1);
    let schema: String = store
        .conn()
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name='node_fts_tri'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(schema.contains("content=''"), "{schema}");
    assert!(schema.contains("contentless_delete=1"), "{schema}");
    assert!(schema.contains("trigram"), "{schema}");

    // Default flag off: exact-token BM25 cannot match a typo.
    assert!(
        store
            .fts_candidates(&pid, "busy_timout", 5)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .hybrid_search(&pid, "busy_timout", None, 5)
            .unwrap()
            .iter()
            .all(|h| h.lexical == 0.0),
        "lexical must stay zero for typo while flag is off"
    );
    // Trigram query itself reaches the typo even while the flag is off.
    assert_eq!(
        store.trigram_candidates(&pid, "busy_timout", 5).unwrap(),
        vec![node.id.clone()]
    );

    store.set_setting_str("retrieval.trigram", "true").unwrap();
    let hits = store.hybrid_search(&pid, "busy_timout", None, 5).unwrap();
    assert_eq!(hits[0].node.id, node.id);
    assert!(hits[0].lexical > 0.0);
    let pack = store
        .build_context_pack(&pid, "busy_timout retry", 700, &[])
        .unwrap();
    assert!(pack.text.contains(&node.id), "{}", pack.text);

    // Update replaces both FTS rows at the same stable seq.
    store
        .update_node(
            &pid,
            &node.id,
            Some("Rolling prefix notes"),
            Some("roll_compact immutable prefix blocks"),
            None,
            None,
            None,
        )
        .unwrap();
    assert!(
        store
            .trigram_candidates(&pid, "busy_timout", 5)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store.trigram_candidates(&pid, "roll_compac", 5).unwrap(),
        vec![node.id.clone()]
    );
    // Delete removes both rows.
    store.delete_node(&pid, &node.id).unwrap();
    let tri_left: i64 = store
        .conn()
        .query_row("SELECT COUNT(*) FROM node_fts_tri", [], |r| r.get(0))
        .unwrap();
    assert_eq!(tri_left, 0);
    assert!(
        store
            .trigram_candidates(&pid, "roll_compact", 5)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn trigram_respects_project_review_and_validity_filters() {
    let (_dir, store, pid) = fixture();
    store.set_setting_str("retrieval.trigram", "true").unwrap();
    let other_dir = _dir.path().join("other");
    fs::create_dir_all(&other_dir).unwrap();
    let other = store.ensure_project_at(&other_dir).unwrap().id;
    let pending = store
        .remember(
            &pid,
            RememberInput {
                kind: Some("fact".into()),
                title: "Pending trigram capture".into(),
                content: "captured_secret_identifier stays pending".into(),
                ..Default::default()
            },
        )
        .unwrap();
    store
        .remember(
            &pid,
            RememberInput {
                kind: Some("fact".into()),
                title: "Approved trigram fact".into(),
                content: "captured_secret_identifier approved in project".into(),
                ..Default::default()
            },
        )
        .unwrap();
    // `remember` is approved unless capture is requested; create a pending item directly.
    store
        .conn()
        .execute(
            "INSERT INTO review_items(node_id, project_id, state, created_at) VALUES (?1, ?2, 'pending', 1)",
            rusqlite::params![pending.node.id, pid],
        )
        .unwrap();
    let tri = store
        .trigram_candidates(&pid, "captured_secret", 10)
        .unwrap();
    assert!(
        tri.iter().all(|id| id != &pending.node.id),
        "pending review item leaked into trigram: {tri:?}"
    );
    assert!(!tri.is_empty());
    let hits = store
        .hybrid_search(&pid, "captured_secret_identifier", None, 10)
        .unwrap();
    assert!(hits.iter().all(|h| h.node.id != pending.node.id));
    // Other project isolation.
    let other_hits = store
        .trigram_candidates(&other, "captured_secret", 10)
        .unwrap();
    assert!(other_hits.is_empty());

    // Superseded / expired node is filtered by bitemporal bounds.
    let old = store
        .remember(
            &pid,
            RememberInput {
                kind: Some("fact".into()),
                title: "Old valid facts".into(),
                content: "expired_window_marker".into(),
                ..Default::default()
            },
        )
        .unwrap();
    store
        .conn()
        .execute(
            "UPDATE nodes SET valid_to = 1 WHERE id = ?1",
            [&old.node.id],
        )
        .unwrap();
    assert!(
        store
            .trigram_candidates(&pid, "expired_window_marker", 10)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn rrf_fuse_lists_orders_by_rank_and_breaks_ties_deterministically() {
    let a = vec!["a".to_string(), "b".to_string()];
    let b = vec!["b".to_string(), "c".to_string()];
    let fused = Store::rrf_fuse_lists(60.0, &[&a, &b]);
    assert_eq!(fused, vec!["b", "a", "c"]);
    // Equal rank scores tie-break by id ascending regardless of list order.
    let x = vec!["z".to_string()];
    let y = vec!["m".to_string()];
    assert_eq!(Store::rrf_fuse_lists(60.0, &[&x, &y]), vec!["m", "z"]);
    // Missing entries are simply absent; k changes relative fusion.
    assert!(Store::rrf_fuse_lists(10.0, &[&x]).len() == 1);
    assert_eq!(Store::rrf_fuse_lists(60.0, &[&[], &[]]).len(), 0);
}

#[test]
fn trigger_eval_reports_kept_only_when_all_preregistered_gates_pass() {
    let suite = trigram_fixtures().unwrap();
    assert!(suite.nodes.len() >= 40);
    assert!(suite.queries.len() >= 24);
    assert!(suite.queries.iter().any(|q| q.expected_key.is_none()));
    let report = run_trigram_eval().unwrap();
    eprintln!("{}", report.note);
    assert_eq!(report.fixture_hash, trigram_fixture_hash());
    assert_eq!(report.nodes, suite.nodes.len());
    assert_eq!(report.queries, suite.queries.len());
    assert_eq!(report.frozen_queries, 14);
    assert_eq!(report.frozen_passed, 14, "frozen eval must stay 14/14");
    assert_eq!(report.frozen_hash, cortex_core::eval::fixture_hash());
    assert_eq!(
        report.baseline.positives,
        suite
            .queries
            .iter()
            .filter(|q| q.expected_key.is_some())
            .count()
    );
    assert_eq!(
        report.baseline.negatives,
        suite
            .queries
            .iter()
            .filter(|q| q.expected_key.is_none())
            .count()
    );
    let all_gates = report.recall_gate
        && report.mrr_gate
        && report.negative_gate
        && report.frozen_gate
        && report.latency_gate
        && report.db_growth_gate;
    assert_eq!(report.kept, all_gates);
    assert!(
        report.note.contains(&format!("kept={}", report.kept)),
        "{}",
        report.note
    );
    // Flag remains opt-in regardless of the decision.
    let (_dir, store, _pid) = fixture();
    assert!(!store.setting_bool("retrieval.trigram"));
}
