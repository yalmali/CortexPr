//! What Cortex adds to a session must be the same bytes for the same state.
//! A provider's prompt cache ends at the first byte that differs, and the rest
//! of the conversation is then billed again.

use std::fs;

use cortex_core::config::CorePaths;
use cortex_core::hooks::session_start_context;
use cortex_core::mcp::{call_tool, handle_rpc};
use cortex_core::store::Store;
use serde_json::{Value, json};

fn rpc(store: &Store, pid: &str, method: &str) -> String {
    let msg = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": {
        "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": {"name": "t", "version": "1"},
    }});
    handle_rpc(store, pid, &msg, "0").unwrap().to_string()
}

fn text(answer: &Value) -> String {
    answer["content"][0]["text"].as_str().unwrap().to_string()
}

#[test]
fn the_same_state_gives_the_same_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    fs::create_dir_all(ws.join("src")).unwrap();
    for i in 0..8 {
        fs::write(
            ws.join(format!("src/part{i}.rs")),
            format!(
                "/// Loads order {i}.\npub fn load_order_{i}() {{ helper() }}\nfn helper() {{}}\n"
            ),
        )
        .unwrap();
    }
    let open = || Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let store = open();
    let pid = store.ensure_project_at(&ws).unwrap().id;
    for i in 0..12 {
        call_tool(
            &store,
            &pid,
            "remember",
            Some(json!({
                "kind": if i % 2 == 0 { "fact" } else { "decision" },
                "title": format!("Order rule {i}"),
                "content": format!("Orders are loaded in batches of {i} rows."),
                "file_path": format!("src/part{}.rs", i % 8),
            })),
        );
    }
    store.index_code(&pid).unwrap();
    // Each open store seeds its hash maps anew, like a new server process.
    let read = |store: &Store| {
        vec![
            rpc(store, &pid, "initialize"),
            rpc(store, &pid, "tools/list"),
            session_start_context(store, &ws)
                .unwrap()
                .unwrap_or_default(),
            text(&call_tool(
                store,
                &pid,
                "search",
                Some(json!({"query": "load orders in batches"})),
            )),
            text(&call_tool(
                store,
                &pid,
                "context_pack",
                Some(json!({"task": "change how orders are loaded"})),
            )),
            text(&call_tool(
                store,
                &pid,
                "code",
                Some(json!({"action": "search", "query": "where are orders loaded"})),
            )),
        ]
    };
    let first = read(&store);
    for (text, part) in first.iter().zip([
        "protocolVersion",
        "context_pack",
        "Order rule",
        "Order rule",
        "Order rule",
        "load_order",
    ]) {
        assert!(text.contains(part), "{part} not in {text}");
    }
    for _ in 0..5 {
        let again = read(&open());
        for (a, b) in first.iter().zip(&again) {
            assert_eq!(a, b);
        }
    }

    // A memory written during the session leaves the tool list alone.
    call_tool(
        &store,
        &pid,
        "remember",
        Some(json!({"kind": "fact", "title": "New", "content": "Something new."})),
    );
    assert_eq!(first[1], rpc(&store, &pid, "tools/list"));
    assert_eq!(first[0], rpc(&store, &pid, "initialize"));
}
