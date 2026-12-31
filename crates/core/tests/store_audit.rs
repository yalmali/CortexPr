use std::fs;
use std::path::PathBuf;

use cortex_core::config::CorePaths;
use cortex_core::embed::EMBEDDING_MODEL;
use cortex_core::model::{Node, RememberInput};
use cortex_core::store::Store;
use cortex_core::util::{collapse_ws, estimate_tokens, now_ms};
use rusqlite::{Connection, params};

struct Fixture {
    dir: tempfile::TempDir,
    ws: PathBuf,
    data: PathBuf,
    store: Store,
    pid: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    fs::create_dir_all(&ws).unwrap();
    let data = dir.path().join("data");
    let store = Store::open(&CorePaths::new(data.clone())).unwrap();
    let pid = store.ensure_project_at(&ws).unwrap().id;
    Fixture {
        dir,
        ws,
        data,
        store,
        pid,
    }
}

fn remember(store: &Store, pid: &str, kind: &str, title: &str, content: &str) -> Node {
    store
        .remember(
            pid,
            RememberInput {
                kind: Some(kind.into()),
                title: title.into(),
                content: content.into(),
                ..Default::default()
            },
        )
        .unwrap()
        .node
}

fn legacy_hash(kind: &str, title: &str, content: &str) -> String {
    cortex_core::ids::full_hash(
        format!(
            "{}\n{}\n{}",
            kind,
            collapse_ws(&title.to_lowercase()),
            collapse_ws(&content.to_lowercase())
        )
        .as_bytes(),
    )
}

#[test]
fn legacy_context_pack_baseline_uses_script_estimator() {
    let f = fixture();
    let node = remember(
        &f.store,
        &f.pid,
        "fact",
        "数据库索引",
        "数据库查询优化需要索引和事务管理数据库查询优化需要索引和事务管理",
    );
    let expected = estimate_tokens(&node.title) + estimate_tokens(&node.content);
    let legacy_est =
        node.title.chars().count().div_ceil(4) + node.content.chars().count().div_ceil(4);
    assert_ne!(
        expected, legacy_est,
        "test premise: scripts differ from chars/4"
    );
    let created = now_ms();
    f.store
        .record_context_pack(
            &f.pid,
            "k_legacy_script",
            "legacy",
            1200,
            50,
            99_999,
            &[(Some(node.id.clone()), "facts".into(), 50, 0.9)],
        )
        .unwrap();
    f.store
        .conn()
        .execute(
            "INSERT INTO savings_events(project_id, category, label, baseline_tokens, used_tokens, saved_tokens, overhead_tokens, net_saved_tokens, value_delivered, detail, created_at)
             VALUES (?1, 'context_pack', 'estimated', 99999, 50, 99949, 0, 99949, 1, 'old', ?2)",
            params![f.pid, created],
        )
        .unwrap();
    f.store
        .conn()
        .execute_batch("DELETE FROM settings WHERE key = '__cortex.maintenance_v2';")
        .unwrap();
    let data = f.data.clone();
    let pid = f.pid.clone();
    drop(f.store);

    let store = Store::open(&CorePaths::new(data)).unwrap();
    let packs = store.list_context_packs(&pid, 1).unwrap();
    assert_eq!(
        packs[0]["naiveTokensEst"].as_u64().unwrap() as usize,
        expected
    );
    let summary = store.savings_summary(&pid, 10).unwrap();
    let event = summary
        .recent
        .iter()
        .find(|e| e.category == "context_pack")
        .unwrap();
    assert_eq!(event.baseline_tokens as usize, expected);
    assert!(event.detail.contains("chars/4-tr-script@v3"));
}

#[test]
fn failed_maintenance_v3_keeps_committed_embedding_batches() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    fs::create_dir_all(&ws).unwrap();
    let data = dir.path().join("data");
    let store = Store::open(&CorePaths::new(data.clone())).unwrap();
    let pid = store.ensure_project_at(&ws).unwrap().id;
    let out = store
        .remember(
            &pid,
            RememberInput {
                kind: Some("fact".into()),
                title: "Stale embedding".into(),
                content: "Old vector must be replaced before skill backfill fails.".into(),
                ..Default::default()
            },
        )
        .unwrap();
    store
        .conn()
        .execute(
            "UPDATE embeddings SET model = 'cortex-hash-v1' WHERE node_id = ?1",
            params![out.node.id],
        )
        .unwrap();
    store
        .conn()
        .execute_batch(
            "DELETE FROM settings WHERE key = '__cortex.maintenance_v3';
             DROP TABLE skills;",
        )
        .unwrap();
    drop(store);

    assert!(Store::open(&CorePaths::new(data.clone())).is_err());
    let conn = Connection::open(data.join("cortex.db")).unwrap();
    let model: String = conn
        .query_row(
            "SELECT model FROM embeddings WHERE node_id = ?1",
            [&out.node.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(model, EMBEDDING_MODEL);
    let marker: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM settings WHERE key = '__cortex.maintenance_v3'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(marker, 0, "marker must be written only after all work");
}

#[test]
fn trigram_errors_are_propagated() {
    let f = fixture();
    remember(
        &f.store,
        &f.pid,
        "fact",
        "WAL busy_timeout",
        "busy_timeout retries",
    );
    f.store
        .conn()
        .execute_batch("DROP TABLE node_fts_tri;")
        .unwrap();
    assert!(
        f.store
            .trigram_candidates(&f.pid, "busy_timeout", 5)
            .is_err()
    );
    f.store
        .set_setting_str("retrieval.trigram", "true")
        .unwrap();
    assert!(f.store.lexical_candidates(&f.pid, "busy_timeout").is_err());
    assert!(
        f.store
            .hybrid_search(&f.pid, "busy_timeout", None, 5)
            .is_err()
    );
}

#[test]
fn turkish_i_variants_dedupe_by_folded_hash() {
    let f = fixture();
    let first = remember(&f.store, &f.pid, "fact", "İSTANBUL", "İSTANBUL içerik");
    let second = f
        .store
        .remember(
            &f.pid,
            RememberInput {
                kind: Some("fact".into()),
                title: "istanbul".into(),
                content: "istanbul içerik".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(second.deduped);
    assert_eq!(second.node.id, first.id);
    assert_eq!(f.store.all_nodes(&f.pid).unwrap().len(), 1);
}

#[test]
fn legacy_hash_migration_preserves_pins_and_dedupes() {
    let f = fixture();
    let evidence = remember(&f.store, &f.pid, "fact", "İSTANBUL", "İSTANBUL içerik");
    let target = remember(&f.store, &f.pid, "claim", "Claim", "Claim content");
    let captured = f
        .store
        .remember(
            &f.pid,
            RememberInput {
                kind: Some("note".into()),
                title: "İZMİR".into(),
                content: "İzmir notu".into(),
                capture: true,
                ..Default::default()
            },
        )
        .unwrap()
        .node;
    f.store
        .link(&f.pid, &evidence.id, &target.id, "supports", None)
        .unwrap();

    let ev_legacy = legacy_hash("fact", "İSTANBUL", "İSTANBUL içerik");
    let cap_legacy = legacy_hash("note", "İZMİR", "İzmir notu");
    assert_ne!(ev_legacy, evidence.content_hash);
    {
        let conn = f.store.conn();
        conn.execute(
            "UPDATE nodes SET content_hash = ?1 WHERE id = ?2",
            params![ev_legacy, evidence.id],
        )
        .unwrap();
        conn.execute(
            "UPDATE edges SET pinned_hash = ?1 WHERE from_id = ?2 AND relation = 'supports'",
            params![ev_legacy, evidence.id],
        )
        .unwrap();
        conn.execute(
            "UPDATE nodes SET content_hash = ?1 WHERE id = ?2",
            params![cap_legacy, captured.id],
        )
        .unwrap();
        conn.execute(
            "UPDATE review_items SET content_hash = ?1 WHERE node_id = ?2",
            params![cap_legacy, captured.id],
        )
        .unwrap();
        conn.execute_batch("DELETE FROM settings WHERE key = '__cortex.maintenance_v6';")
            .unwrap();
    }
    let data = f.data.clone();
    let pid = f.pid.clone();
    drop(f.store);

    let store = Store::open(&CorePaths::new(data)).unwrap();
    let ev_after = store.get_node(&evidence.id).unwrap().unwrap();
    assert_ne!(ev_after.content_hash, ev_legacy);
    let edge = store
        .node_edges(&pid, &evidence.id)
        .unwrap()
        .into_iter()
        .find(|e| e.relation == "supports")
        .unwrap();
    assert_eq!(
        edge.pinned_hash.as_deref(),
        Some(ev_after.content_hash.as_str())
    );
    let item = store.review_item(&pid, &captured.id).unwrap();
    assert_eq!(item.pin_state, "pinned");
    let deduped = store
        .remember(
            &pid,
            RememberInput {
                kind: Some("fact".into()),
                title: "istanbul".into(),
                content: "istanbul içerik".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(deduped.deduped);
    assert_eq!(deduped.node.id, evidence.id);
}

#[test]
fn project_activity_touches_updated_at_only_on_mutations() {
    let f = fixture();
    let other_ws = f.dir.path().join("other");
    fs::create_dir_all(&other_ws).unwrap();
    let p2 = f.store.ensure_project_at(&other_ws).unwrap();
    let conn = f.store.conn();
    conn.execute(
        "UPDATE projects SET updated_at = 100 WHERE id = ?1",
        params![f.pid],
    )
    .unwrap();
    conn.execute(
        "UPDATE projects SET updated_at = 200 WHERE id = ?1",
        params![p2.id],
    )
    .unwrap();
    let again = f.store.ensure_project_at(&f.ws).unwrap();
    assert_eq!(
        again.updated_at, 100,
        "read-only open must not touch project"
    );
    let projects = f.store.list_projects().unwrap();
    assert_eq!(projects[0].id, p2.id);
    assert_eq!(projects[1].updated_at, 100);

    conn.execute(
        "UPDATE projects SET root_path = 'old', updated_at = 1 WHERE id = ?1",
        params![f.pid],
    )
    .unwrap();
    let fixed = f.store.ensure_project_at(&f.ws).unwrap();
    assert_ne!(fixed.root_path.as_deref(), Some("old"));
    assert!(fixed.updated_at > 1);

    let node = remember(
        &f.store,
        &f.pid,
        "fact",
        "Touch probe",
        "Touch probe content",
    );
    conn.execute(
        "UPDATE projects SET updated_at = 2 WHERE id = ?1",
        params![f.pid],
    )
    .unwrap();
    let dup = f
        .store
        .remember(
            &f.pid,
            RememberInput {
                kind: Some("fact".into()),
                title: "Touch probe".into(),
                content: "Touch probe content".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(dup.deduped);
    let touched = |store: &Store, pid: &str, old: i64| -> i64 {
        store
            .project_by_id(pid)
            .unwrap()
            .unwrap()
            .updated_at
            .max(old)
    };
    assert!(touched(&f.store, &f.pid, 2) > 2);

    conn.execute(
        "UPDATE projects SET updated_at = 3 WHERE id = ?1",
        params![f.pid],
    )
    .unwrap();
    f.store
        .update_node(&f.pid, &node.id, Some("Renamed"), None, None, None, None)
        .unwrap();
    assert!(touched(&f.store, &f.pid, 3) > 3);

    let node2 = remember(
        &f.store,
        &f.pid,
        "fact",
        "Delete probe",
        "Delete probe content",
    );
    conn.execute(
        "UPDATE projects SET updated_at = 4 WHERE id = ?1",
        params![f.pid],
    )
    .unwrap();
    f.store.delete_node(&f.pid, &node2.id).unwrap();
    assert!(touched(&f.store, &f.pid, 4) > 4);

    conn.execute(
        "UPDATE projects SET updated_at = 5 WHERE id = ?1",
        params![f.pid],
    )
    .unwrap();
    f.store
        .record_context_pack(&f.pid, "k_touch", "task", 100, 10, 20, &[])
        .unwrap();
    assert!(touched(&f.store, &f.pid, 5) > 5);
}

#[test]
fn optimize_storage_propagates_vacuum_busy_error() {
    let f = fixture();
    let blocker = Connection::open(f.data.join("cortex.db")).unwrap();
    blocker
        .busy_timeout(std::time::Duration::from_millis(50))
        .unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE;").unwrap();
    f.store
        .conn()
        .busy_timeout(std::time::Duration::from_millis(0))
        .unwrap();
    let result = f.store.optimize_storage();
    let _ = blocker.execute_batch("ROLLBACK;");
    assert!(result.is_err(), "busy VACUUM must not report success");
}

#[test]
fn dedupe_tag_addition_refreshes_embedding() {
    let f = fixture();
    let node = remember(
        &f.store,
        &f.pid,
        "fact",
        "Quartz cache",
        "Quartz cache entry text unique",
    );
    let before: Vec<u8> = f
        .store
        .conn()
        .query_row(
            "SELECT vector FROM embeddings WHERE node_id = ?1",
            params![node.id],
            |r| r.get(0),
        )
        .unwrap();
    let outcome = f
        .store
        .remember(
            &f.pid,
            RememberInput {
                kind: Some("fact".into()),
                title: "Quartz cache".into(),
                content: "Quartz cache entry text unique".into(),
                tags: vec!["quartz_tag".into()],
                ..Default::default()
            },
        )
        .unwrap();
    assert!(outcome.deduped);
    assert!(outcome.node.tags.contains(&"quartz_tag".to_string()));
    let after: Vec<u8> = f
        .store
        .conn()
        .query_row(
            "SELECT vector FROM embeddings WHERE node_id = ?1",
            params![node.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_ne!(before, after, "new tags must refresh the embedding");
}

#[test]
fn post_redaction_limits_are_enforced() {
    let f = fixture();
    let secret = "password=123456";
    let title = format!("{} {}", "a".repeat(284), secret);
    assert_eq!(title.chars().count(), 300);
    assert!(
        f.store
            .remember(
                &f.pid,
                RememberInput {
                    kind: Some("fact".into()),
                    title: title.clone(),
                    content: "short".into(),
                    ..Default::default()
                },
            )
            .is_err()
    );
    let content = format!("{} {}", "a".repeat(31_984), secret);
    assert_eq!(content.chars().count(), 32_000);
    assert!(
        f.store
            .remember(
                &f.pid,
                RememberInput {
                    kind: Some("fact".into()),
                    title: "ok".into(),
                    content,
                    ..Default::default()
                },
            )
            .is_err()
    );
    let summary = format!("{} {}", "a".repeat(984), secret);
    assert_eq!(summary.chars().count(), 1_000);
    assert!(
        f.store
            .remember(
                &f.pid,
                RememberInput {
                    kind: Some("fact".into()),
                    title: "ok".into(),
                    content: "short".into(),
                    summary: Some(summary),
                    ..Default::default()
                },
            )
            .is_err()
    );
    let tag = format!("{} {}", "a".repeat(24), secret);
    assert_eq!(tag.chars().count(), 40);
    assert!(
        f.store
            .remember(
                &f.pid,
                RememberInput {
                    kind: Some("fact".into()),
                    title: "ok".into(),
                    content: "short".into(),
                    tags: vec![tag],
                    ..Default::default()
                },
            )
            .is_err()
    );
    let node = remember(&f.store, &f.pid, "fact", "small", "small content");
    assert!(
        f.store
            .update_node(
                &f.pid,
                &node.id,
                Some(title.as_str()),
                None,
                None,
                None,
                None
            )
            .is_err()
    );
}

#[test]
fn rrf_does_not_give_lexical_only_hits_semantic_rank() {
    let f = fixture();
    let node = remember(
        &f.store,
        &f.pid,
        "fact",
        "Quartz lexicon",
        "quarztoken unique lexical only",
    );
    f.store
        .conn()
        .execute(
            "DELETE FROM embeddings WHERE node_id = ?1",
            params![node.id],
        )
        .unwrap();
    f.store.set_setting_str("retrieval.rrf", "true").unwrap();
    let hits = f
        .store
        .hybrid_search(&f.pid, "quarztoken", None, 5)
        .unwrap();
    let hit = hits
        .iter()
        .find(|h| h.node.id == node.id)
        .expect("lexical hit");
    assert!(hit.lexical > 0.0);
    assert_eq!(hit.semantic, 0.0);
    assert!((hit.score - 0.5).abs() < 1e-6, "score {}", hit.score);
}
