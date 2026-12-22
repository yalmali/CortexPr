use std::fs;

use cortex_core::config::CorePaths;
use cortex_core::mcp::{McpSession, handle_rpc_with_session, tool_catalog_hash, tool_definitions};
use cortex_core::store::Store;
use serde_json::{Value, json};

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

fn req(store: &Store, pid: &str, session: &mut McpSession, msg: Value) -> Value {
    handle_rpc_with_session(store, pid, &msg, "0.1.0", session)
        .expect("request must have a response")
}

fn tool_names(resp: &Value) -> Vec<String> {
    resp["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn tools_list_is_snapshotted_at_initialize_and_survives_setting_flips() {
    let f = fixture();
    let mut session = McpSession::new();
    let init = req(
        &f.store,
        &f.pid,
        &mut session,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "cortex");
    let list1 = req(
        &f.store,
        &f.pid,
        &mut session,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    );
    let names1 = tool_names(&list1);
    assert_eq!(names1.len(), 14, "{names1:?}");
    let hash1 = tool_catalog_hash(list1["result"]["tools"].as_array().unwrap());
    assert_eq!(
        session.catalog_hash().as_deref(),
        Some(hash1.as_str()),
        "session exposes the deterministic catalog hash"
    );

    // Flip settings mid-session (as another process/GUI would): the session
    // snapshot must not change and listChanged:false remains truthful.
    f.store.set_setting_str("code.enabled", "false").unwrap();
    f.store.set_setting_str("skills.enabled", "false").unwrap();
    f.store.set_setting_str("rolling.enabled", "false").unwrap();
    f.store
        .set_setting_str("extensions.enabled", "false")
        .unwrap();
    let list2 = req(
        &f.store,
        &f.pid,
        &mut session,
        json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}),
    );
    assert_eq!(tool_names(&list2), names1, "snapshot changed mid-session");
    let hash2 = tool_catalog_hash(list2["result"]["tools"].as_array().unwrap());
    assert_eq!(hash2, hash1);

    // A new session picks up the new settings at initialize.
    let mut next = McpSession::new();
    let _ = req(
        &f.store,
        &f.pid,
        &mut next,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
    );
    let list3 = req(
        &f.store,
        &f.pid,
        &mut next,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    );
    let names3 = tool_names(&list3);
    assert_eq!(names3.len(), 10, "{names3:?}");
    assert!(!names3.contains(&"code".to_string()));
    assert!(
        names3.contains(&"task".to_string()),
        "task is always visible"
    );
    let hash3 = tool_catalog_hash(list3["result"]["tools"].as_array().unwrap());
    assert_ne!(hash3, hash1);
    assert_eq!(next.catalog_hash().as_deref(), Some(hash3.as_str()));

    // In the old session the snapshot is still callable at the protocol layer
    // (the code tool itself may refuse because its feature flag is now off).
    let call = req(
        &f.store,
        &f.pid,
        &mut session,
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"code","arguments":{"action":"stats"}}}),
    );
    let msg = call["result"]["content"][0]["text"].as_str().unwrap_or("");
    assert!(
        !msg.contains("not available in current settings"),
        "snapshot-listed tool must not be rejected as unavailable: {msg}"
    );
    // In the new session the hidden tools are rejected.
    let denied = req(
        &f.store,
        &f.pid,
        &mut next,
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"code","arguments":{"action":"stats"}}}),
    );
    assert_eq!(denied["error"]["code"], -32602);
    assert!(
        denied["error"]["message"]
            .as_str()
            .unwrap()
            .contains("not available")
    );
}

#[test]
fn catalog_hash_is_deterministic_and_all_fourteen_tools_are_snapshotted_when_enabled() {
    let f = fixture();
    let defs = tool_definitions();
    let h1 = tool_catalog_hash(&defs);
    let h2 = tool_catalog_hash(&tool_definitions());
    assert_eq!(h1, h2);
    assert_eq!(h1.len(), 12, "short deterministic hash");

    let mut session = McpSession::new();
    let _ = req(
        &f.store,
        &f.pid,
        &mut session,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
    );
    let list = req(
        &f.store,
        &f.pid,
        &mut session,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    );
    let names = tool_names(&list);
    assert_eq!(names.len(), 14);
    for expected in [
        "context_pack",
        "remember",
        "search",
        "link",
        "checkpoint",
        "verify",
        "task",
        "workspace",
        "hygiene",
        "code",
        "skill",
        "settings",
        "ext",
        "roll",
    ] {
        assert!(names.contains(&expected.to_string()), "missing {expected}");
    }
    for name in &names {
        let resp = req(
            &f.store,
            &f.pid,
            &mut session,
            json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":name,"arguments":{}}}),
        );
        let text = resp["result"]["content"][0]["text"].as_str().unwrap_or("");
        assert!(
            !text.contains("not available in current settings"),
            "{name} rejected as unavailable in all-enabled session: {text}"
        );
    }
}
