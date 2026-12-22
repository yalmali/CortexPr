use cortex_core::api::{boot, brain_position, graph_data, node_detail, overview, search_lite};
use cortex_core::config::CorePaths;
use cortex_core::demo::seed_demo;
use cortex_core::model::{NodeKind, RememberInput};
use cortex_core::store::Store;

#[test]
fn brain_positions_are_deterministic_and_in_volume() {
    for kind in NodeKind::ALL {
        let p1 = brain_position("n_0123456789abcdef", kind);
        let p2 = brain_position("n_0123456789abcdef", kind);
        assert_eq!(p1, p2);
        assert!(p1[0].abs() <= 1.05 + 1e-6);
        assert!(p1[1].abs() <= 0.96 + 1e-6);
        assert!(p1[2].abs() <= 1.08 + 1e-6);
    }
}

#[test]
fn demo_seeds_rich_graph_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let paths = CorePaths::new(dir.path().join("data"));
    let store = Store::open(&paths).unwrap();
    let project = seed_demo(&store).unwrap();
    assert_eq!(project.name, "Cortex Demo");
    let stats = store.stats(&project.id).unwrap();
    assert!(stats.total_nodes >= 35, "nodes: {}", stats.total_nodes);
    assert!(stats.total_edges >= 40, "edges: {}", stats.total_edges);
    assert!(stats.claims_verified >= 4);
    assert!(stats.checkpoints >= 1);
    assert!(stats.verifications >= 1);

    // Idempotent
    let again = seed_demo(&store).unwrap();
    assert_eq!(again.id, project.id);
    assert_eq!(
        store.stats(&project.id).unwrap().total_nodes,
        stats.total_nodes
    );

    // Graph data is non-empty and connected
    let graph = graph_data(&store, &project.id).unwrap();
    assert_eq!(graph.nodes.len() as i64, stats.total_nodes);
    assert!(
        graph.edges.iter().any(|e| e.semantic),
        "expected semantic edges"
    );
    assert!(graph.edges.iter().any(|e| e.relation == "contradicts"));
    let node = graph.nodes.iter().max_by_key(|n| n.degree).unwrap();
    let detail = node_detail(&store, &project.id, &node.id).unwrap();
    assert!(!detail.links.is_empty());
    assert_eq!(detail.node.id, node.id);

    // Overview & search
    let ov = overview(&store, &project.id).unwrap();
    assert!(ov.verified_ratio > 0.5);
    assert_eq!(ov.recent.len(), 8);
    let hits = search_lite(&store, &project.id, "WAL concurrent readers", None, 5).unwrap();
    assert!(!hits.is_empty());

    // Context pack works on demo
    let pack = store
        .build_context_pack(
            &project.id,
            "fix WAL busy timeout in store.rs",
            1000,
            &["crates/core/src/store.rs".into()],
        )
        .unwrap();
    assert!(pack.items_count >= 3);
    assert!(pack.text.contains("Dead Ends") || pack.text.contains("WAL"));

    // Hygiene finds the demo junk file
    let report = store.hygiene_scan(&project.id).unwrap();
    assert!(
        report.issues.iter().any(|i| i.path == "notes.tmp"),
        "expected notes.tmp junk"
    );

    // Boot payload
    let b = boot(&store, "0.1.0").unwrap();
    assert_eq!(b.projects.len(), 1);
    assert_eq!(b.mcp_tool_count, 14);
    assert!(
        b.mcp_tool_tokens <= 3400,
        "tool catalog too heavy: {} tokens",
        b.mcp_tool_tokens
    );
}

#[test]
fn graph_data_is_isolated_per_project() {
    let dir = tempfile::tempdir().unwrap();
    let paths = CorePaths::new(dir.path().join("data"));
    let store = Store::open(&paths).unwrap();
    let ws_a = dir.path().join("project-a");
    let ws_b = dir.path().join("project-b");
    std::fs::create_dir_all(&ws_a).unwrap();
    std::fs::create_dir_all(&ws_b).unwrap();
    let pa = store.ensure_project_at(&ws_a).unwrap();
    let pb = store.ensure_project_at(&ws_b).unwrap();
    assert_ne!(pa.id, pb.id);
    for (pid, title) in [(&pa.id, "alpha-only fact"), (&pb.id, "beta-only fact")] {
        store
            .remember(
                pid,
                RememberInput {
                    kind: Some("note".into()),
                    title: title.into(),
                    content: format!("{title} belongs to its own project graph"),
                    ..Default::default()
                },
            )
            .unwrap();
    }
    let ga = graph_data(&store, &pa.id).unwrap();
    let gb = graph_data(&store, &pb.id).unwrap();
    assert_eq!(ga.nodes.len(), 1);
    assert_eq!(gb.nodes.len(), 1);
    assert!(ga.nodes[0].title.contains("alpha-only"));
    assert!(gb.nodes[0].title.contains("beta-only"));
    assert!(ga.nodes.iter().all(|n| !n.title.contains("beta-only")));
    assert!(gb.nodes.iter().all(|n| !n.title.contains("alpha-only")));
    let b = boot(&store, "0.1.0").unwrap();
    assert_eq!(b.projects.len(), 2);
    assert!(b.projects.iter().any(|p| p.id == pa.id));
    assert!(b.projects.iter().any(|p| p.id == pb.id));
}
