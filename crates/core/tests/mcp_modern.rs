//! MCP 2026-07-28: `server/discover`, per-request metadata and cache hints,
//! next to the older `initialize` handshake.

use cortex_core::config::CorePaths;
use cortex_core::mcp::{McpSession, handle_rpc_with_session};
use cortex_core::store::Store;
use serde_json::{Value, json};

const MODERN: &str = "2026-07-28";

struct Server {
    _dir: tempfile::TempDir,
    store: Store,
    project: String,
    session: McpSession,
}

impl Server {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let project = store.ensure_project_at(&ws).unwrap().id;
        Self {
            _dir: dir,
            store,
            project,
            session: McpSession::new(),
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let msg = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
        handle_rpc_with_session(&self.store, &self.project, &msg, "9.9", &mut self.session).unwrap()
    }

    fn modern(&mut self, method: &str, mut params: Value) -> Value {
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": MODERN,
            "io.modelcontextprotocol/clientInfo": {"name": "claude-code", "version": "2.1"},
            "io.modelcontextprotocol/clientCapabilities": {}
        });
        self.call(method, params)
    }
}

#[test]
fn discover_answers_with_versions_identity_and_instructions() {
    let mut server = Server::new();
    let result = server.modern("server/discover", json!({}))["result"].clone();
    assert_eq!(result["resultType"], "complete");
    assert_eq!(result["supportedVersions"][0], MODERN);
    assert!(result["capabilities"]["tools"].is_object());
    let info = &result["_meta"]["io.modelcontextprotocol/serverInfo"];
    assert_eq!(info["name"], "cortex");
    assert_eq!(info["version"], "9.9");
    assert!(result["ttlMs"].as_u64().is_some());
    assert_eq!(result["cacheScope"], "private");
    let instructions = result["instructions"].as_str().unwrap();
    assert!(instructions.contains("context_pack"));
    // Claude Code cuts server instructions at 2,048 characters.
    assert!(instructions.chars().count() <= 2_048);
}

#[test]
fn modern_requests_work_without_a_handshake() {
    let mut server = Server::new();
    for (method, params, cacheable) in [
        ("tools/list", json!({}), true),
        ("resources/list", json!({}), true),
        ("resources/templates/list", json!({}), true),
        ("prompts/list", json!({}), true),
        ("resources/read", json!({"uri": "cortex://protocol"}), true),
        (
            "tools/call",
            json!({"name": "search", "arguments": {"query": "x"}}),
            false,
        ),
    ] {
        let reply = server.modern(method, params);
        let result = &reply["result"];
        assert_eq!(result["resultType"], "complete", "{method}: {reply}");
        assert_eq!(result.get("ttlMs").is_some(), cacheable, "{method}");
        assert_eq!(result.get("cacheScope").is_some(), cacheable, "{method}");
    }
    let missing = server.modern("resources/read", json!({"uri": "cortex://nope"}));
    assert_eq!(missing["error"]["code"], -32602);
}

#[test]
fn unsupported_or_incomplete_metadata_is_refused() {
    let mut server = Server::new();
    let version = "io.modelcontextprotocol/protocolVersion";
    let capabilities = "io.modelcontextprotocol/clientCapabilities";
    let reply = server.call(
        "tools/list",
        json!({"_meta": {version: "1900-01-01", capabilities: {}}}),
    );
    assert_eq!(reply["error"]["code"], -32022);
    assert_eq!(reply["error"]["data"]["requested"], "1900-01-01");
    let supported = reply["error"]["data"]["supported"].as_array().unwrap();
    assert!(supported.contains(&json!(MODERN)));

    for meta in [json!({version: MODERN}), json!({capabilities: {}})] {
        let reply = server.call("tools/list", json!({"_meta": meta}));
        assert_eq!(reply["error"]["code"], -32602, "{reply}");
    }
    let reply = server.call("server/discover", json!({}));
    assert_eq!(reply["error"]["code"], -32602, "{reply}");
}

#[test]
fn older_clients_see_no_change() {
    let mut server = Server::new();
    let init = server.call("initialize", json!({"protocolVersion": "2025-11-25"}));
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
    // The new version has no handshake, so it is never agreed on here.
    let init = server.call("initialize", json!({"protocolVersion": MODERN}));
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
    // Plain `_meta`, such as a progress token, stays an ordinary old request.
    let list = server.call("tools/list", json!({"_meta": {"progressToken": 1}}));
    let keys: Vec<&String> = list["result"].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["tools"]);
    let missing = server.call("resources/read", json!({"uri": "cortex://nope"}));
    assert_eq!(missing["error"]["code"], -32002);
}
