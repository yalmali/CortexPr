//! Read-only `code action=plan`: lexical callers, heuristic tests, related
//! approved memories, stale warnings, project isolation and no writes.

use std::fs;

use cortex_core::code_index::CodePlanTarget;
use cortex_core::mcp::call_tool;
use cortex_core::model::RememberInput;
use cortex_core::{CorePaths, Store};
use rusqlite::Connection;
use serde_json::{Value, json};

struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    pid: String,
    ws: std::path::PathBuf,
    paths: CorePaths,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::create_dir_all(ws.join("tests")).unwrap();
    fs::write(
        ws.join("src/lib.rs"),
        "pub fn target_fn(value: usize) -> usize {\n    value + 1\n}\n\npub fn caller_fn(value: usize) -> usize {\n    target_fn(value)\n}\n",
    )
    .unwrap();
    fs::write(
        ws.join("tests/lib_test.rs"),
        "use crate::target_fn;\n\npub fn test_target_fn() {\n    target_fn(1);\n}\n",
    )
    .unwrap();
    let paths = CorePaths::new(dir.path().join("data"));
    let store = Store::open(&paths).unwrap();
    let pid = store.ensure_project_at(&ws).unwrap().id;
    Fixture {
        dir,
        store,
        pid,
        ws,
        paths,
    }
}

fn remember(store: &Store, pid: &str, value: Value) -> cortex_core::model::RememberOutcome {
    store
        .remember(pid, serde_json::from_value::<RememberInput>(value).unwrap())
        .unwrap()
}

fn table_counts(paths: &CorePaths) -> Vec<(String, i64)> {
    let conn = Connection::open(&paths.db_path).unwrap();
    let mut out = Vec::new();
    for table in [
        "code_files",
        "code_symbols",
        "code_edges",
        "nodes",
        "edges",
        "review_items",
        "context_packs",
        "savings_events",
    ] {
        let n: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        out.push((table.to_string(), n));
    }
    out
}

fn mcp_text(v: &Value) -> String {
    v["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[test]
fn change_plan_reports_callers_tests_memory_and_staleness_without_writes() {
    let f = fixture();
    let rep = f.store.index_code(&f.pid).unwrap();
    assert!(rep.symbols >= 2, "index must contain symbols: {rep:?}");

    let dead_end = remember(
        &f.store,
        &f.pid,
        json!({
            "kind": "dead_end",
            "title": "DEAD_END_MARKER caching target_fn",
            "content": "Caching broke invalidation in src/lib.rs",
            "filePath": "src/lib.rs"
        }),
    );
    let decision = remember(
        &f.store,
        &f.pid,
        json!({
            "kind": "decision",
            "title": "INLINE_DECISION_MARKER use helper",
            "content": "Keep the helper in `src/lib.rs` before refactoring."
        }),
    );
    let fact = remember(
        &f.store,
        &f.pid,
        json!({
            "kind": "fact",
            "title": "APPROVED_FACT_MARKER",
            "content": "target_fn lives in src/lib.rs",
            "status": "verified",
            "sourceUrl": "https://example.test/fact"
        }),
    );
    let pending = remember(
        &f.store,
        &f.pid,
        json!({
            "kind": "note",
            "title": "PENDING_MARKER hidden src/lib.rs",
            "content": "pending capture about src/lib.rs",
            "capture": true
        }),
    );
    let rejected = remember(
        &f.store,
        &f.pid,
        json!({
            "kind": "note",
            "title": "REJECTED_MARKER hidden src/lib.rs",
            "content": "rejected capture about src/lib.rs",
            "capture": true
        }),
    );
    f.store
        .review_reject(&f.pid, &rejected.node.id, "not useful")
        .unwrap();
    remember(
        &f.store,
        &f.pid,
        json!({
            "kind": "decision",
            "title": "SECRET_MARKER hidden src/lib.rs",
            "content": "secret decision about src/lib.rs",
            "tags": ["secret"]
        }),
    );

    let before_db = table_counts(&f.paths);
    let lib_path = f.ws.join("src/lib.rs");
    let original = fs::read_to_string(&lib_path).unwrap();
    fs::write(
        &lib_path,
        // Inside `target_fn`, which the linked memories name.
        original.replacen("target_fn(", "target_fn(/* edited */", 1),
    )
    .unwrap();
    let modified = fs::read_to_string(&lib_path).unwrap();

    let plan = f
        .store
        .code_change_plan(
            &f.pid,
            CodePlanTarget {
                query: Some("target_fn".into()),
                ..Default::default()
            },
            None,
            8,
        )
        .unwrap();
    assert!(plan.contains("change plan (read-only"), "{plan}");
    assert!(plan.contains("target_fn"), "{plan}");
    assert!(plan.contains("src/lib.rs"), "{plan}");
    assert!(plan.contains("sha "), "file sha missing: {plan}");
    assert!(
        plan.contains("stale-index warning") && plan.contains("run code action=index"),
        "stale index warning missing: {plan}"
    );
    assert!(
        plan.contains("Callers/importers (lexical code graph"),
        "lexical label missing: {plan}"
    );
    assert!(
        plan.contains("caller_fn") && plan.contains("src/lib.rs:"),
        "caller file:line missing: {plan}"
    );
    assert!(
        plan.contains("test?") && plan.contains("tests/lib_test.rs"),
        "heuristic test candidate missing: {plan}"
    );
    assert!(
        plan.contains("test_target_fn"),
        "test symbol missing: {plan}"
    );
    assert!(plan.contains("Related memory"), "{plan}");
    assert!(
        plan.contains("dead_end/confirmed") && plan.contains("DEAD_END_MARKER"),
        "related dead end missing: {plan}"
    );
    assert!(
        plan.contains("INLINE_DECISION_MARKER"),
        "inline file reference memory missing: {plan}"
    );
    assert!(
        plan.contains("APPROVED_FACT_MARKER") && plan.contains("fact/verified"),
        "related fact missing: {plan}"
    );
    assert!(
        plan.contains("STALE: linked file changed since saved"),
        "stale memory flag missing: {plan}"
    );
    assert!(!plan.contains("PENDING_MARKER"), "{plan}");
    assert!(!plan.contains("REJECTED_MARKER"), "{plan}");
    assert!(!plan.contains("SECRET_MARKER"), "{plan}");
    assert!(!plan.contains(&pending.node.id), "{plan}");
    assert!(plan.contains(&dead_end.node.id), "{plan}");
    assert!(plan.contains(&decision.node.id), "{plan}");
    assert!(plan.contains(&fact.node.id), "{plan}");
    assert!(plan.len() <= 4_000, "plan too large: {} bytes", plan.len());
    assert_eq!(
        fs::read_to_string(&lib_path).unwrap(),
        modified,
        "plan must not edit workspace files"
    );
    assert_eq!(
        table_counts(&f.paths),
        before_db,
        "direct plan call must not write the DB"
    );

    // No target is invalid input.
    assert!(
        f.store
            .code_change_plan(&f.pid, CodePlanTarget::default(), None, 8)
            .is_err()
    );
}

#[test]
fn change_plan_handles_target_files_and_no_index_gaps() {
    let f = fixture();
    f.store.index_code(&f.pid).unwrap();
    remember(
        &f.store,
        &f.pid,
        json!({
            "kind": "dead_end",
            "title": "FILE_TARGET_MARKER",
            "content": "src/lib.rs must stay small"
        }),
    );
    let plan = f
        .store
        .code_change_plan(
            &f.pid,
            CodePlanTarget {
                files: vec!["src/lib.rs".into()],
                ..Default::default()
            },
            Some("refactor helper"),
            2,
        )
        .unwrap();
    assert!(plan.contains("target: file src/lib.rs"), "{plan}");
    assert!(plan.contains("FILE_TARGET_MARKER"), "{plan}");
    assert!(plan.contains("test?"), "{plan}");

    // A fresh project has no code index: gaps are explicit without auto-indexing.
    let ws2 = f.dir.path().join("ws2");
    fs::create_dir_all(ws2.join("src")).unwrap();
    fs::write(ws2.join("src/lib.rs"), "pub fn target_fn() {}\n").unwrap();
    fs::write(ws2.join("README.md"), "# docs\n").unwrap();
    let pid2 = f.store.ensure_project_at(&ws2).unwrap().id;
    let missing_id = f
        .store
        .search_code(&f.pid, "target_fn", None, None, 1)
        .unwrap()[0]
        .symbol
        .id
        .clone();
    let plan2 = f
        .store
        .code_change_plan(
            &pid2,
            CodePlanTarget {
                id: Some(missing_id),
                ..Default::default()
            },
            None,
            8,
        )
        .unwrap();
    assert!(plan2.contains("not indexed"), "{plan2}");
    assert!(
        plan2.contains("no callers/importers found in lexical code graph"),
        "{plan2}"
    );
    assert!(
        plan2.contains("no test candidate found (heuristic only)"),
        "{plan2}"
    );
    assert!(!plan2.contains("DEAD_END_MARKER"), "{plan2}");
    assert!(!plan2.contains("FILE_TARGET_MARKER"), "{plan2}");
    assert!(!plan2.contains("caller_fn"), "{plan2}");

    let plan2_file = f
        .store
        .code_change_plan(&pid2, "src/lib.rs", None, 8)
        .unwrap();
    assert!(
        plan2_file.contains("target file 'src/lib.rs' not indexed"),
        "{plan2_file}"
    );
    assert!(!plan2_file.contains("DEAD_END_MARKER"), "{plan2_file}");
    let plan2_unsupported = f
        .store
        .code_change_plan(&pid2, "README.md", None, 8)
        .unwrap();
    assert!(
        plan2_unsupported.contains("unsupported language"),
        "{plan2_unsupported}"
    );
    let plan2_query = f
        .store
        .code_change_plan(&pid2, "missing_symbol_name", None, 8)
        .unwrap();
    assert!(
        plan2_query.contains("matched no indexed symbol"),
        "{plan2_query}"
    );
    // Still no auto-index was triggered in project 2.
    assert_eq!(f.store.code_stats(&pid2).unwrap().files, 0);
}

#[test]
fn change_plan_mcp_action_is_wired_and_bounded() {
    let f = fixture();
    f.store.index_code(&f.pid).unwrap();
    let out = call_tool(
        &f.store,
        &f.pid,
        "code",
        Some(json!({"action":"plan","query":"target_fn","limit":2})),
    );
    assert_eq!(out["isError"], false, "{}", mcp_text(&out));
    let text = mcp_text(&out);
    assert!(text.contains("change plan"), "{text}");
    assert!(text.contains("test?"), "{text}");

    let empty = call_tool(&f.store, &f.pid, "code", Some(json!({"action":"plan"})));
    assert_eq!(empty["isError"], true, "{empty}");
    assert!(mcp_text(&empty).contains("requires id, query, file or files"));

    f.store.set_setting_str("code.enabled", "false").unwrap();
    let disabled = call_tool(
        &f.store,
        &f.pid,
        "code",
        Some(json!({"action":"plan","query":"target_fn"})),
    );
    assert_eq!(disabled["isError"], false, "{disabled}");
    assert!(mcp_text(&disabled).contains("disabled"));
}
