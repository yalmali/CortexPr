//! FLOW-5 core side: the search handler clamps `limit` to the advertised
//! MCP/schema bound (25). Agent-flow owns the schema; this pins the handler.

use std::fs;

use cortex_core::config::CorePaths;
use cortex_core::model::RememberInput;
use cortex_core::store::{MAX_SEARCH_LIMIT, Store};

#[test]
fn hybrid_search_limit_is_clamped_to_advertised_max() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let pid = store.ensure_project_at(&ws).unwrap().id;
    for i in 0..40 {
        store
            .remember(
                &pid,
                RememberInput {
                    kind: Some("fact".into()),
                    title: format!("alpha topic note {i}"),
                    content: format!("alpha topic detail number {i}"),
                    ..Default::default()
                },
            )
            .unwrap();
    }
    assert_eq!(MAX_SEARCH_LIMIT, 25);
    let hits = store.hybrid_search(&pid, "alpha topic", None, 100).unwrap();
    assert_eq!(hits.len(), MAX_SEARCH_LIMIT);
    let small = store.hybrid_search(&pid, "alpha topic", None, 3).unwrap();
    assert_eq!(small.len(), 3);
}
