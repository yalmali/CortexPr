use std::fs;

use cortex_core::config::CorePaths;
use cortex_core::mcp::{
    McpSession, call_tool, handle_rpc_with_session, tool_catalog_hash, tool_definitions,
};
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
    store.set_setting_str("rolling.enabled", "true").unwrap();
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

#[test]
fn catalog_stays_within_byte_pin_and_publishes_batch_item_schemas() {
    let f = fixture();
    let tools = tool_definitions();
    let payload = serde_json::to_string(&json!({ "tools": tools })).unwrap();
    eprintln!("tools/list payload: {} bytes", payload.len());
    assert!(
        payload.len() <= 13_500,
        "tools/list payload too heavy: {}",
        payload.len()
    );
    for name in ["remember", "task"] {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        let item = &tool["inputSchema"]["properties"]["items"]["items"];
        assert_eq!(item["type"], "object", "{name}");
        assert_eq!(item["additionalProperties"], false, "{name}");
        assert_eq!(item["required"], json!(["kind"]), "{name}");
        let props = item["properties"]
            .as_object()
            .expect("{name} item properties");
        assert!(props.contains_key("kind") && props.contains_key("content"));
        // Agents mark single items as unsure; refusing the field lost the batch.
        assert!(props.contains_key("capture"), "{name} per-item capture");
    }
    let search = tools.iter().find(|t| t["name"] == "search").unwrap();
    assert_eq!(
        search["inputSchema"]["properties"]["queries"]["items"]["type"],
        "string"
    );
    let code = tools.iter().find(|t| t["name"] == "code").unwrap();
    assert_eq!(
        code["inputSchema"]["properties"]["queries"]["items"]["type"],
        "string"
    );
    assert_eq!(
        code["inputSchema"]["properties"]["reads"]["items"]["type"],
        "object"
    );
    let bad = call_tool(
        &f.store,
        &f.pid,
        "remember",
        Some(json!({"items": [{"kind": "fact", "evidence": "x"}]})),
    );
    assert_eq!(bad["isError"], true, "{bad}");
    let hint = bad["structuredContent"]["hint"].as_str().unwrap();
    assert!(hint.contains("meta"), "truncated serde error: {hint}");
}
