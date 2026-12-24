//! R13 workspace tool via MCP: metadata/caps, tree, grep, preview/confirm,
//! policy token gate, checkpoint rollback and closed schema.

use std::fs;
use std::path::PathBuf;

use cortex_core::config::CorePaths;
use cortex_core::mcp::{
    all_tool_count, call_tool, tool_definitions, tool_definitions_for, tool_list_tokens,
};
use cortex_core::store::Store;
use serde_json::{Value, json};

struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    pid: String,
    ws: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::write(
        ws.join("src/lib.rs"),
        "pub fn greet() {\n    println!(\"hi\");\n}\n",
    )
    .unwrap();
    fs::write(ws.join("notes.txt"), "remember the milk\n").unwrap();
    fs::write(ws.join(".env"), "API_KEY=supersecretvalue123\n").unwrap();
    fs::write(ws.join(".gitignore"), "ignored.txt\n").unwrap();
    fs::write(ws.join("ignored.txt"), "hidden by ignore rules\n").unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let pid = store.ensure_project_at(&ws).unwrap().id;
    Fixture {
        _dir: dir,
        store,
        pid,
        ws,
    }
}

fn call(store: &Store, pid: &str, name: &str, args: Value) -> Value {
    call_tool(store, pid, name, Some(args))
}

fn text_of(resp: &Value) -> String {
    resp["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

/// The approval token as an agent reads it from the answer.
fn token_of(resp: &Value) -> String {
    text_of(resp)
        .split(|c: char| !c.is_ascii_hexdigit())
        .find(|w| w.len() == 64)
        .expect("preview token in the answer")
        .to_string()
}

#[test]
fn workspace_tool_metadata_schema_and_caps_are_truthful() {
    let tools = tool_definitions();
    assert_eq!(all_tool_count(), 14);
    assert_eq!(tools.len(), 14);
    let ws = tools.iter().find(|t| t["name"] == "workspace").unwrap();
    assert_eq!(ws["title"], "Workspace");
    assert_eq!(ws["annotations"]["title"], "Workspace");
    assert_eq!(ws["annotations"]["destructiveHint"], true);
    assert_eq!(ws["annotations"]["openWorldHint"], false);
    assert!(
        ws["annotations"].get("idempotentHint").is_none(),
        "apply mutates so workspace cannot claim idempotentHint"
    );
    assert!(
        ws["annotations"].get("readOnlyHint").is_none(),
        "apply mutates so workspace cannot claim readOnlyHint"
    );
    assert_eq!(
        ws["inputSchema"]["properties"]["action"]["enum"],
        json!(["tree", "grep", "apply"])
    );
    assert_eq!(
        ws["inputSchema"]["properties"]["ops"]["maxItems"], 20,
        "ops cap matches core"
    );
    assert_eq!(ws["inputSchema"]["additionalProperties"], false);
    assert_eq!(ws["inputSchema"]["properties"]["preview"]["default"], true);
    assert_eq!(ws["inputSchema"]["required"], json!(["action"]));

    let payload = serde_json::to_string(&json!({ "tools": tools })).unwrap();
    assert!(
        payload.len() <= 13_500,
        "tools/list payload too heavy: {}",
        payload.len()
    );
    assert!(tool_list_tokens() <= 3_400, "tools/list tokens too heavy");

    // Disabling optional modules hides them but workspace stays visible.
    let f = fixture();
    f.store.set_setting_str("code.enabled", "false").unwrap();
    f.store.set_setting_str("skills.enabled", "false").unwrap();
    f.store
        .set_setting_str("extensions.enabled", "false")
        .unwrap();
    f.store.set_setting_str("rolling.enabled", "false").unwrap();
    let reduced = tool_definitions_for(&f.store);
    assert_eq!(reduced.len(), 10);
    assert!(
        reduced.iter().any(|t| t["name"] == "workspace"),
        "workspace always available"
    );
}

#[test]
fn workspace_closed_schema_rejects_unknown_fields_and_actions() {
    let f = fixture();
    let unknown_field = call(
        &f.store,
        &f.pid,
        "workspace",
        json!({"action": "tree", "bogus": true}),
    );
    assert_eq!(unknown_field["isError"], true);
    assert_eq!(
        unknown_field["structuredContent"]["code"],
        "invalid_arguments"
    );

    let unknown_action = call(&f.store, &f.pid, "workspace", json!({"action": "shell"}));
    assert_eq!(unknown_action["isError"], true);
    assert!(
        text_of(&unknown_action).contains("unknown workspace action"),
        "{}",
        text_of(&unknown_action)
    );

    let empty_ops = call(
        &f.store,
        &f.pid,
        "workspace",
        json!({"action": "apply", "ops": []}),
    );
    assert_eq!(empty_ops["isError"], true);
    assert!(text_of(&empty_ops).contains("must not be empty"));

    let too_many: Vec<Value> = (0..21)
        .map(|i| json!({"action": "create", "path": format!("f{i}.txt"), "content": "x"}))
        .collect();
    let over_cap = call(
        &f.store,
        &f.pid,
        "workspace",
        json!({"action": "apply", "ops": too_many}),
    );
    assert_eq!(over_cap["isError"], true);
    assert!(text_of(&over_cap).contains("20"), "{}", text_of(&over_cap));
}

#[test]
fn workspace_tree_lists_ignores_ignored_and_redacts_secret_preview() {
    let f = fixture();
    let tree = call(&f.store, &f.pid, "workspace", json!({"action": "tree"}));
    assert_eq!(tree["isError"], false, "{tree}");
    let text = text_of(&tree);
    assert!(text.contains("src/lib.rs"), "{text}");
    assert!(text.contains("notes.txt"), "{text}");
    assert!(
        !text.contains("ignored.txt"),
        "ignored must be hidden: {text}"
    );
    assert!(!text.contains("truncated"), "{text}");
    assert!(tree.get("structuredContent").is_none(), "{tree}");

    let sub = call(
        &f.store,
        &f.pid,
        "workspace",
        json!({"action": "tree", "path": "src"}),
    );
    let sub_text = text_of(&sub);
    assert!(sub_text.contains("src/lib.rs"), "{sub_text}");
    assert!(
        !sub_text.contains("notes.txt"),
        "prefix must filter: {sub_text}"
    );

    let small = call(
        &f.store,
        &f.pid,
        "workspace",
        json!({"action": "tree", "max_entries": 1}),
    );
    assert!(text_of(&small).contains("truncated"));
}

#[test]
fn workspace_grep_finds_lines_filters_glob_and_redacts() {
    let f = fixture();
    let hit = call(
        &f.store,
        &f.pid,
        "workspace",
        json!({"action": "grep", "pattern": "greet"}),
    );
    assert_eq!(hit["isError"], false, "{hit}");
    let text = text_of(&hit);
    assert!(text.contains("src/lib.rs:1:"), "{text}");
    assert!(text.contains("pub fn greet"), "{text}");

    let secret = call(
        &f.store,
        &f.pid,
        "workspace",
        json!({"action": "grep", "pattern": "supersecretvalue123"}),
    );
    let secret_text = text_of(&secret);
    assert!(
        !secret_text.contains("supersecretvalue123"),
        "secret must be redacted: {secret_text}"
    );

    let globbed = call(
        &f.store,
        &f.pid,
        "workspace",
        json!({"action": "grep", "pattern": "the", "glob": "src/**"}),
    );
    let globbed_text = text_of(&globbed);
    assert!(
        !globbed_text.contains("notes.txt"),
        "glob filter must exclude notes.txt: {globbed_text}"
    );

    let empty = call(
        &f.store,
        &f.pid,
        "workspace",
        json!({"action": "grep", "pattern": "   "}),
    );
    assert_eq!(empty["isError"], true);
}

#[test]
fn workspace_apply_preview_default_then_confirm_and_rollback() {
    let f = fixture();
    let original = fs::read_to_string(f.ws.join("src/lib.rs")).unwrap();

    // Default is preview: validates and returns a token without touching disk.
    let preview = call(
        &f.store,
        &f.pid,
        "workspace",
        json!({
            "action": "apply",
            "ops": [{
                "action": "replace",
                "path": "src/lib.rs",
                "old_text": "println!(\"hi\")",
                "new_text": "println!(\"hello\")"
            }]
        }),
    );
    assert_eq!(preview["isError"], false, "{preview}");
    let preview_text = text_of(&preview);
    assert!(preview_text.contains("preview only"), "{preview_text}");
    assert_eq!(
        fs::read_to_string(f.ws.join("src/lib.rs")).unwrap(),
        original,
        "preview must not change disk"
    );
    let token = token_of(&preview);
    assert_eq!(token.len(), 64);

    // Confirm with token applies, creates one checkpoint and records journal.
    let ops = json!([
        {
            "action": "replace",
            "path": "src/lib.rs",
            "old_text": "println!(\"hi\")",
            "new_text": "println!(\"hello\")"
        },
        {
            "action": "create",
            "path": "src/new.rs",
            "content": "pub fn added() {}\n"
        }
    ]);
    // The token above covers one op; it cannot approve a different batch.
    let refused = call(
        &f.store,
        &f.pid,
        "workspace",
        json!({"action": "apply", "confirm": true, "preview_token": token, "ops": ops}),
    );
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(!f.ws.join("src/new.rs").exists());
    let preview = call(
        &f.store,
        &f.pid,
        "workspace",
        json!({"action": "apply", "ops": ops}),
    );
    let token = token_of(&preview);
    let applied = call(
        &f.store,
        &f.pid,
        "workspace",
        json!({"action": "apply", "confirm": true, "preview_token": token, "ops": ops}),
    );
    assert_eq!(applied["isError"], false, "{applied}");
    let applied_text = text_of(&applied);
    assert!(!applied_text.contains("preview only"), "{applied_text}");
    let checkpoint = applied_text
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .find(|w| w.starts_with("c_") && w.len() == 18)
        .expect("checkpoint id in the answer")
        .to_string();
    assert!(
        fs::read_to_string(f.ws.join("src/lib.rs"))
            .unwrap()
            .contains("hello")
    );
    assert!(f.ws.join("src/new.rs").exists());

    let rolled = f
        .store
        .rollback_checkpoint(&f.pid, &checkpoint, true)
        .unwrap();
    assert_eq!(
        rolled.status,
        cortex_core::checkpoint::RollbackStatus::Complete
    );
    assert_eq!(
        fs::read_to_string(f.ws.join("src/lib.rs")).unwrap(),
        original,
        "rollback restores original file"
    );
    assert!(
        !f.ws.join("src/new.rs").exists(),
        "rollback removes created file"
    );
}

#[test]
fn workspace_apply_require_preview_gate_and_policy_write_globs() {
    let f = fixture();
    f.store
        .set_setting_str("policy.require_preview", "true")
        .unwrap();
    f.store
        .set_setting_str("policy.write_globs", "src/**")
        .unwrap();

    // Confirm without a token is rejected before any checkpoint/write.
    let no_token = call(
        &f.store,
        &f.pid,
        "workspace",
        json!({
            "action": "apply",
            "confirm": true,
            "ops": [{"action": "create", "path": "src/ok.rs", "content": "ok\n"}]
        }),
    );
    assert_eq!(no_token["isError"], true);
    assert!(
        text_of(&no_token).contains("preview token"),
        "{}",
        text_of(&no_token)
    );
    assert!(!f.ws.join("src/ok.rs").exists());

    // Preview returns a token; policy-disallowed path fails at validation.
    let blocked = call(
        &f.store,
        &f.pid,
        "workspace",
        json!({
            "action": "apply",
            "preview": true,
            "ops": [{"action": "create", "path": "notes2.txt", "content": "nope\n"}]
        }),
    );
    assert_eq!(blocked["isError"], true);
    assert!(
        text_of(&blocked).contains("policy"),
        "{}",
        text_of(&blocked)
    );

    let preview = call(
        &f.store,
        &f.pid,
        "workspace",
        json!({
            "action": "apply",
            "ops": [{"action": "create", "path": "src/ok.rs", "content": "ok\n"}]
        }),
    );
    assert_eq!(preview["isError"], false, "{preview}");
    let token = token_of(&preview);

    // Stale/mismatched token is rejected.
    let mismatch = call(
        &f.store,
        &f.pid,
        "workspace",
        json!({
            "action": "apply",
            "confirm": true,
            "preview_token": "not-the-token",
            "ops": [{"action": "create", "path": "src/ok.rs", "content": "ok\n"}]
        }),
    );
    assert_eq!(mismatch["isError"], true);
    assert!(
        text_of(&mismatch).contains("token mismatch"),
        "{}",
        text_of(&mismatch)
    );
    assert!(!f.ws.join("src/ok.rs").exists());

    let ok = call(
        &f.store,
        &f.pid,
        "workspace",
        json!({
            "action": "apply",
            "confirm": true,
            "preview_token": token,
            "ops": [{"action": "create", "path": "src/ok.rs", "content": "ok\n"}]
        }),
    );
    assert_eq!(ok["isError"], false, "{ok}");
    assert_eq!(fs::read_to_string(f.ws.join("src/ok.rs")).unwrap(), "ok\n");
}
