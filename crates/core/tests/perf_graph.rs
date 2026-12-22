//! PERF-3: the GUI brain-map payload must stay light and bounded.
//!
//! Red before the fix: `graph_data` loaded every node's full `content`/`meta`
//! and returned *all* nodes, so a 25k-node project produced a multi-megabyte
//! JSON payload. These tests pin the light query (no `content`/`meta`), the
//! 5 000-node cap and the `shown`/`total` counts the GUI renders.

use cortex_core::api::{GRAPH_MAX_NODES, graph_data};
use cortex_core::config::CorePaths;
use cortex_core::store::Store;

const PAYLOAD_BUDGET_BYTES: usize = 1_500_000;

fn store_with_project() -> (tempfile::TempDir, Store, String) {
    let dir = tempfile::tempdir().unwrap();
    let paths = CorePaths::new(dir.path().join("data"));
    let store = Store::open(&paths).unwrap();
    let ws = dir.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let project = store.ensure_project_at(&ws).unwrap();
    (dir, store, project.id)
}

/// Bulk-insert `count` nodes directly (the schema's NOT NULL columns only) so
/// the cap test does not pay for 5 000 full `remember` round trips.
fn seed_nodes(store: &Store, project_id: &str, count: usize, content_len: usize) {
    let seq0: i64 = store
        .conn()
        .query_row("SELECT COALESCE(MAX(seq), 0) FROM nodes", [], |r| r.get(0))
        .unwrap();
    let tx = store.conn().unchecked_transaction().unwrap();
    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO nodes (id, seq, project_id, kind, title, content, summary, status,
                                    confidence, file_path, content_hash, tags, meta, importance,
                                    access_count, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 'note', ?4, ?5, NULL, 'active', 0.5, ?6, ?7, '[]', '{}', ?8, 0, ?9, ?9)",
            )
            .unwrap();
        let filler = "lorem ipsum dolor sit amet ".repeat(content_len / 27 + 1);
        for i in 0..count {
            let content: String = filler.chars().take(content_len).collect();
            let importance = if i + 2 >= count { 0.1 } else { 0.5 };
            stmt.execute(rusqlite::params![
                format!("perf_{i:07}"),
                seq0 + i as i64 + 1,
                project_id,
                format!("node {i}"),
                content,
                format!("src/file{i}.rs"),
                format!("h{i:07}"),
                importance,
                1_700_000_000_000i64 + i as i64,
            ])
            .unwrap();
        }
    }
    tx.commit().unwrap();
}

#[test]
fn graph_payload_is_light_and_does_not_carry_node_content() {
    let (_dir, store, project) = store_with_project();
    // 300 nodes x 8 KB of content: the old implementation serialized ~2.4 MB
    // of memory text into the graph payload.
    seed_nodes(&store, &project, 300, 8_192);

    let graph = graph_data(&store, &project).unwrap();
    assert_eq!(
        graph.total, 300,
        "total must report every node in the project"
    );
    assert_eq!(graph.shown, 300, "all nodes fit under the cap");
    for node in &graph.nodes {
        assert!(
            node.summary.chars().count() <= 400,
            "summary must stay a short prefix, got {} chars",
            node.summary.chars().count()
        );
    }
    let json = serde_json::to_string(&graph).unwrap();
    assert!(
        json.len() <= PAYLOAD_BUDGET_BYTES,
        "graph payload {} bytes exceeds the {} byte budget",
        json.len(),
        PAYLOAD_BUDGET_BYTES
    );
}

#[test]
fn graph_caps_nodes_and_reports_shown_and_total() {
    let (_dir, store, project) = store_with_project();
    seed_nodes(&store, &project, GRAPH_MAX_NODES + 200, 64);

    let graph = graph_data(&store, &project).unwrap();
    assert_eq!(graph.total, GRAPH_MAX_NODES + 200);
    assert_eq!(graph.shown, GRAPH_MAX_NODES);
    assert_eq!(graph.nodes.len(), GRAPH_MAX_NODES);
}

#[test]
fn graph_edges_only_reference_shown_nodes() {
    let (_dir, store, project) = store_with_project();
    // Two nodes carry the lowest importance and therefore fall outside the cap.
    seed_nodes(&store, &project, GRAPH_MAX_NODES + 2, 64);
    let visible = graph_data(&store, &project).unwrap();
    let shown_ids: std::collections::HashSet<String> =
        visible.nodes.iter().map(|n| n.id.clone()).collect();
    let hidden_id = format!("perf_{:07}", GRAPH_MAX_NODES + 1);
    assert!(
        !shown_ids.contains(&hidden_id),
        "node must be outside the cap"
    );

    let edge = |from: &str, to: &str| {
        store
            .conn()
            .execute(
                "INSERT INTO edges(project_id, from_id, to_id, relation, weight, created_at)
                 VALUES (?1, ?2, ?3, 'relates_to', 1.0, 1)",
                rusqlite::params![project, from, to],
            )
            .unwrap();
    };
    let first_shown = visible.nodes[0].id.clone();
    edge(&first_shown, &hidden_id); // hidden target -> dropped
    edge(&hidden_id, &first_shown); // hidden source -> dropped
    edge(&first_shown, &visible.nodes[1].id.clone()); // shown <-> shown -> kept

    let graph = graph_data(&store, &project).unwrap();
    let known: std::collections::HashSet<&str> =
        graph.nodes.iter().map(|n| n.id.as_str()).collect();
    for e in &graph.edges {
        assert!(
            known.contains(e.source.as_str()) && known.contains(e.target.as_str()),
            "edge {} -> {} must reference shown nodes only",
            e.source,
            e.target
        );
    }
    assert_eq!(
        graph.edges.len(),
        1,
        "only the shown-to-shown edge survives"
    );
}

#[test]
fn graph_hard_budget_trims_memory_layer_when_alone_over_budget() {
    let (_dir, store, project) = store_with_project();
    let seq0: i64 = store
        .conn()
        .query_row("SELECT COALESCE(MAX(seq), 0) FROM nodes", [], |r| r.get(0))
        .unwrap();
    let tx = store.conn().unchecked_transaction().unwrap();
    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO nodes (id, seq, project_id, kind, title, content, summary, status,
                                    confidence, file_path, content_hash, tags, meta, importance,
                                    access_count, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 'note', ?4, ?5, NULL, 'active', 0.5, ?6, ?7, '[]', '{}', 0.5, 0, ?8, ?8)",
            )
            .unwrap();
        let title = "long-title ".repeat(26);
        let content = "lorem ipsum dolor sit amet ".repeat(12);
        for i in 0..GRAPH_MAX_NODES {
            stmt.execute(rusqlite::params![
                format!("huge_{i:07}"),
                seq0 + i as i64 + 1,
                project,
                title,
                content,
                format!("src/file{i}.rs"),
                format!("h{i:07}"),
                1_700_000_000_000i64 + i as i64,
            ])
            .unwrap();
        }
    }
    tx.commit().unwrap();
    let graph = graph_data(&store, &project).unwrap();
    let json = serde_json::to_string(&graph).unwrap();
    assert!(
        json.len() <= PAYLOAD_BUDGET_BYTES,
        "memory-only payload {} bytes exceeds the {} byte budget",
        json.len(),
        PAYLOAD_BUDGET_BYTES
    );
    assert_eq!(graph.total, GRAPH_MAX_NODES);
    assert_eq!(graph.shown, graph.nodes.len());
    assert!(graph.shown < GRAPH_MAX_NODES, "trimming must have occurred");
    let known: std::collections::HashSet<&str> =
        graph.nodes.iter().map(|n| n.id.as_str()).collect();
    for edge in &graph.edges {
        assert!(known.contains(edge.source.as_str()) && known.contains(edge.target.as_str()));
    }
}

/// Release-mode budget check (PERF-3 acceptance at 25k nodes).
/// Run with: `cargo test --release -p cortex-core --test perf_graph -- --ignored --nocapture`
#[test]
#[ignore = "release perf budget; run explicitly with --release"]
fn graph_at_25k_nodes_meets_payload_and_time_budget() {
    let (_dir, store, project) = store_with_project();
    seed_nodes(&store, &project, 25_000, 320);

    let mut timings: Vec<u128> = Vec::new();
    let mut payload = 0usize;
    let mut shown = 0usize;
    let mut total = 0usize;
    for _ in 0..5 {
        let started = std::time::Instant::now();
        let graph = graph_data(&store, &project).unwrap();
        timings.push(started.elapsed().as_millis());
        payload = serde_json::to_string(&graph).unwrap().len();
        shown = graph.shown;
        total = graph.total;
    }
    timings.sort_unstable();
    let median = timings[timings.len() / 2];
    let max = timings[timings.len() - 1];
    println!(
        "graph 25k: shown={shown} total={total} payload={payload} B median={median} ms max={max} ms"
    );
    assert_eq!(total, 25_000);
    assert_eq!(shown, GRAPH_MAX_NODES);
    assert!(
        payload <= PAYLOAD_BUDGET_BYTES,
        "payload {payload} bytes exceeds the {PAYLOAD_BUDGET_BYTES} byte budget"
    );
    assert!(
        median <= 200,
        "median graph build {median} ms exceeds 200 ms"
    );
}
