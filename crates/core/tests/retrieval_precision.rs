//! Retrieval precision regression (frozen-eval follow-up): semantic-only
//! candidates must clear a noise floor while genuine morphological matches
//! (zero exact token overlap) still retrieve through the semantic channel.

use std::fs;

use cortex_core::config::CorePaths;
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

fn remember(store: &Store, pid: &str, title: &str, content: &str) -> String {
    store
        .remember(
            pid,
            RememberInput {
                kind: Some("fact".into()),
                title: title.into(),
                content: content.into(),
                ..Default::default()
            },
        )
        .unwrap()
        .node
        .id
}

#[test]
fn semantic_only_morphological_match_retrieves_and_enters_pack() {
    let (_dir, store, pid) = fixture();
    let react = remember(
        &store,
        &pid,
        "React panel memoization",
        "Memoized selectors stop the inspector panel from rerendering every neuron when the selected node changes.",
    );
    let hits = store
        .hybrid_search(&pid, "memoizers rerenderability selectorless", None, 5)
        .unwrap();
    assert!(
        hits.iter().any(|h| h.node.id == react),
        "semantic-only morphological match missed: {hits:?}"
    );
    let hit = hits.iter().find(|h| h.node.id == react).unwrap();
    assert_eq!(hit.lexical, 0.0, "query must have zero exact token overlap");
    assert!(
        hit.semantic >= 0.25,
        "expected a real semantic signal, got {}",
        hit.semantic
    );
    let pack = store
        .build_context_pack(&pid, "memoizers rerenderability selectorless", 700, &[])
        .unwrap();
    assert!(pack.text.contains(&react), "{}", pack.text);
}

#[test]
fn relative_focus_path_suffix_admits_nested_file_without_lexical_or_semantic_signal() {
    let (_dir, store, pid) = fixture();
    let out = store
        .remember(
            &pid,
            RememberInput {
                kind: Some("file".into()),
                title: "Almanac".into(),
                content: "Tomatoes compost sunlight watering schedules raised beds mulch seedlings harvest baskets seasonal pruning soil acidity beneficial insects flowering herbs orchard rows greenhouse ventilation winter cover crops.".into(),
                file_path: Some("nested/src/rarepath.rs".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let pack = store
        .build_context_pack(&pid, "zzzxq plmnb vcxsd", 700, &["src/rarepath.rs".into()])
        .unwrap();
    assert_eq!(pack.items_count, 1, "{}", pack.text);
    assert!(pack.text.contains(&out.node.id), "{}", pack.text);
}

#[test]
fn fts_candidates_handles_zero_and_one_candidate_queries() {
    let (_dir, store, pid) = fixture();
    remember(
        &store,
        &pid,
        "SQLite WAL concurrent readers",
        "Write-ahead logging lets readers continue while a writer commits frames.",
    );
    assert!(
        store
            .fts_candidates(&pid, "zzzxq plmnb", 10)
            .unwrap()
            .is_empty()
    );
    let one = store.fts_candidates(&pid, "sqlite wal", 10).unwrap();
    assert_eq!(one.len(), 1);
}

#[test]
fn unrelated_query_does_not_leak_semantic_noise_into_search_or_pack() {
    let (_dir, store, pid) = fixture();
    remember(
        &store,
        &pid,
        "SQLite WAL concurrent readers",
        "Write-ahead logging lets readers continue while a writer commits frames; busy_timeout avoids SQLITE_BUSY.",
    );
    remember(
        &store,
        &pid,
        "Docker bridge networks",
        "User-defined bridge networks provide embedded DNS so containers resolve each other by name and stay isolated.",
    );
    remember(
        &store,
        &pid,
        "HTTP cache headers reduce downloads",
        "Cache-Control max-age and ETag validators let browsers reuse content-hashed assets; keep HTML no-cache.",
    );
    let hits = store
        .hybrid_search(&pid, "zzzxq plmnb vcxsd qwert", None, 5)
        .unwrap();
    assert!(
        hits.is_empty(),
        "noise query returned unrelated hits: {hits:?}"
    );
    let pack = store
        .build_context_pack(&pid, "zzzxq plmnb vcxsd qwert", 700, &[])
        .unwrap();
    assert_eq!(
        pack.items_count, 0,
        "noise query leaked items into pack: {}",
        pack.text
    );
}
