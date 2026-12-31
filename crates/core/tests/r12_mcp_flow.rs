//! R12 MCP flows: task tool, policy-safe rollback, code edit previews,
//! settings health, and catalog metadata/caps.

use std::fs;
use std::path::PathBuf;

use cortex_core::config::CorePaths;
use cortex_core::ids::full_hash;
use cortex_core::mcp::{
    all_tool_count, call_tool, tool_definitions, tool_definitions_for, tool_list_tokens,
};
use cortex_core::model::RememberInput;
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
    fs::write(ws.join("src/lib.rs"), "pub fn greet() {}\n").unwrap();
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

#[test]
fn task_tool_start_finish_and_capture_review_semantics() {
    let f = fixture();
    let before_packs = f.store.stats(&f.pid).unwrap().context_packs;
    let start = call(
        &f.store,
        &f.pid,
        "task",
        json!({
            "action": "start",
            "task": "fix greet in src/lib.rs",
            "budget_tokens": 500,
            "focus_files": ["src/lib.rs"],
            "preview": true
        }),
    );
    assert_eq!(start["isError"], false, "{start}");
    let start_text = text_of(&start);
    assert!(start_text.contains("Cortex task start"), "{start_text}");
    assert!(start_text.contains("context pack"), "{start_text}");
    assert!(start_text.contains("hint:"), "{start_text}");
    assert_eq!(
        f.store.stats(&f.pid).unwrap().context_packs,
        before_packs,
        "preview start must not record analytics"
    );

    // capture.review=true forces finish memories into pending review.
    f.store.set_setting_str("capture.review", "true").unwrap();
    let finish = call(
        &f.store,
        &f.pid,
        "task",
        json!({
            "action": "finish",
            "result": "pass",
            "name": "cargo test",
            "command": "cargo test",
            "items": [{
                "kind": "note",
                "title": "Task finish note",
                "content": "CAPTURE_REVIEW_HIDDEN pending note"
            }]
        }),
    );
    assert_eq!(finish["isError"], false, "{finish}");
    let finish_text = text_of(&finish);
    assert!(finish_text.contains("remembered: 1 ok"), "{finish_text}");
    assert!(finish_text.contains("pending review"), "{finish_text}");
    assert_eq!(
        f.store
            .review_queue(&f.pid, Some("pending"), None, 10)
            .unwrap()
            .len(),
        1,
        "capture.review must store the memory as pending"
    );
    let hidden = call(
        &f.store,
        &f.pid,
        "search",
        json!({ "query": "CAPTURE_REVIEW_HIDDEN" }),
    );
    let hidden_text = text_of(&hidden);
    assert!(
        hidden_text == "no matches" || !hidden_text.contains("CAPTURE_REVIEW_HIDDEN"),
        "pending capture must stay hidden: {hidden_text}"
    );

    // Explicit capture=true does the same with capture.review off.
    f.store.set_setting_str("capture.review", "false").unwrap();
    let capture_finish = call(
        &f.store,
        &f.pid,
        "task",
        json!({
            "action": "finish",
            "capture": true,
            "items": [{
                "kind": "note",
                "title": "Explicit capture",
                "content": "EXPLICIT_CAPTURE_HIDDEN"
            }]
        }),
    );
    assert_eq!(capture_finish["isError"], false, "{capture_finish}");
    assert!(text_of(&capture_finish).contains("pending review"));
    assert_eq!(
        f.store
            .review_queue(&f.pid, Some("pending"), None, 10)
            .unwrap()
            .len(),
        2
    );

    // Failed verification with a checkpoint auto-reverts by default.
    let target = f.ws.join("src/new_file.txt");
    let cp = f
        .store
        .create_checkpoint(&f.pid, Some("before new file"), "manual")
        .unwrap();
    fs::write(&target, "created after checkpoint").unwrap();
    let fail_finish = call(
        &f.store,
        &f.pid,
        "task",
        json!({
            "action": "finish",
            "result": "fail",
            "name": "unit checks",
            "checkpoint_id": cp.id
        }),
    );
    assert_eq!(fail_finish["isError"], false, "{fail_finish}");
    assert!(
        text_of(&fail_finish).contains("verification: fail"),
        "{}",
        text_of(&fail_finish)
    );
    assert!(!target.exists(), "auto-revert must remove the new file");

    // Invalid action / unknown args / missing task / oversized items.
    let bad_action = call(&f.store, &f.pid, "task", json!({ "action": "bogus" }));
    assert_eq!(bad_action["isError"], true, "{bad_action}");
    assert!(text_of(&bad_action).contains("unknown task action"));
    let unknown_field = call(
        &f.store,
        &f.pid,
        "task",
        json!({ "action": "start", "task": "x", "nope": true }),
    );
    assert_eq!(unknown_field["isError"], true, "{unknown_field}");
    assert!(text_of(&unknown_field).contains("invalid arguments"));
    let missing_task = call(&f.store, &f.pid, "task", json!({ "action": "start" }));
    // A start without a task still tells the state of the project.
    assert_ne!(missing_task["isError"], true, "{missing_task}");
    assert!(text_of(&missing_task).contains("no task text was given"));
    let too_many: Vec<Value> = (0..21)
        .map(|i| json!({ "kind": "note", "title": format!("n{i}"), "content": "x" }))
        .collect();
    let oversized = call(
        &f.store,
        &f.pid,
        "task",
        json!({ "action": "finish", "items": too_many }),
    );
    assert_eq!(oversized["isError"], true, "{oversized}");
    assert!(text_of(&oversized).contains("limited to 20"));
}

#[test]
fn checkpoint_rollback_previews_by_default_and_applies_with_confirm_or_policy_off() {
    let f = fixture();
    let src = f.ws.join("src/lib.rs");
    fs::write(&src, "v1\n").unwrap();
    let cp = f
        .store
        .create_checkpoint(&f.pid, Some("v1"), "manual")
        .unwrap();
    fs::write(&src, "v2\n").unwrap();
    let new_file = f.ws.join("created.txt");
    fs::write(&new_file, "new").unwrap();
    let checkpoints_before = f.store.list_checkpoints(&f.pid, 50).unwrap().len();

    // Default policy (rollback_dry_run=true): no confirm => preview only.
    let default_preview = call(
        &f.store,
        &f.pid,
        "checkpoint",
        json!({ "action": "rollback", "checkpoint_id": cp.id }),
    );
    assert_eq!(default_preview["isError"], false, "{default_preview}");
    let preview_text = text_of(&default_preview);
    assert!(preview_text.contains("rollback preview"), "{preview_text}");
    assert!(preview_text.contains("no changes"), "{preview_text}");
    assert!(preview_text.contains("confirm=true"), "{preview_text}");
    assert!(preview_text.contains("would restore"), "{preview_text}");
    assert!(preview_text.contains("src/lib.rs"), "{preview_text}");
    assert!(preview_text.contains("created.txt"), "{preview_text}");
    assert_eq!(fs::read_to_string(&src).unwrap(), "v2\n");
    assert!(new_file.exists());
    assert_eq!(
        f.store.list_checkpoints(&f.pid, 50).unwrap().len(),
        checkpoints_before,
        "preview must not create a recovery checkpoint or touch the DB"
    );

    // Explicit dry_run=false without confirm still previews under the policy.
    let explicit_false = call(
        &f.store,
        &f.pid,
        "checkpoint",
        json!({ "action": "rollback", "checkpoint_id": cp.id, "dry_run": false }),
    );
    assert_eq!(text_of(&explicit_false), preview_text);
    assert_eq!(fs::read_to_string(&src).unwrap(), "v2\n");

    // Explicit dry_run=true previews even with confirm=true.
    let explicit_dry = call(
        &f.store,
        &f.pid,
        "checkpoint",
        json!({ "action": "rollback", "checkpoint_id": cp.id, "dry_run": true, "confirm": true }),
    );
    assert!(text_of(&explicit_dry).contains("rollback preview"));
    assert_eq!(fs::read_to_string(&src).unwrap(), "v2\n");

    // confirm=true applies.
    let confirmed = call(
        &f.store,
        &f.pid,
        "checkpoint",
        json!({ "action": "rollback", "checkpoint_id": cp.id, "confirm": true }),
    );
    assert_eq!(confirmed["isError"], false, "{confirmed}");
    let confirmed_text = text_of(&confirmed);
    assert!(
        confirmed_text.contains("rollback complete"),
        "{confirmed_text}"
    );
    assert_eq!(fs::read_to_string(&src).unwrap(), "v1\n");
    assert!(!new_file.exists());

    // Policy off: applies directly, explicit confirm=false still previews.
    f.store
        .set_setting_str("policy.rollback_dry_run", "false")
        .unwrap();
    fs::write(&src, "v3\n").unwrap();
    let cp2 = f
        .store
        .create_checkpoint(&f.pid, Some("v3"), "manual")
        .unwrap();
    fs::write(&src, "v4\n").unwrap();
    let confirm_false = call(
        &f.store,
        &f.pid,
        "checkpoint",
        json!({ "action": "rollback", "checkpoint_id": cp2.id, "confirm": false }),
    );
    assert!(text_of(&confirm_false).contains("rollback preview"));
    assert_eq!(fs::read_to_string(&src).unwrap(), "v4\n");
    let direct = call(
        &f.store,
        &f.pid,
        "checkpoint",
        json!({ "action": "rollback", "checkpoint_id": cp2.id }),
    );
    assert_eq!(direct["isError"], false, "{direct}");
    assert!(text_of(&direct).contains("rollback complete"));
    assert_eq!(fs::read_to_string(&src).unwrap(), "v3\n");
}

#[test]
fn code_edit_preview_token_gate_and_write_globs_policy() {
    let f = fixture();
    let src = f.ws.join("src/lib.rs");
    let original = fs::read_to_string(&src).unwrap();
    let sha = full_hash(original.as_bytes());
    f.store
        .set_setting_str("policy.require_preview", "true")
        .unwrap();

    let preview = call(
        &f.store,
        &f.pid,
        "code",
        json!({
            "action": "edit",
            "file": "src/lib.rs",
            "start_line": 1,
            "end_line": 1,
            "sha": sha,
            "new_text": "pub fn greet() { println!(\"hi\"); }\n",
            "preview": true
        }),
    );
    assert_eq!(preview["isError"], false, "{preview}");
    let preview_text = text_of(&preview);
    assert!(
        preview_text.contains("no files changed; apply with preview=false + preview_token"),
        "{preview_text}"
    );
    assert!(preview_text.contains("src/lib.rs:1-1"), "{preview_text}");
    assert!(preview_text.contains("+"), "{preview_text}");
    let token = preview_text
        .lines()
        .find_map(|line| line.strip_prefix("preview_token: "))
        .expect("preview token line")
        .trim()
        .to_string();
    assert_eq!(fs::read_to_string(&src).unwrap(), original);

    let no_token = call(
        &f.store,
        &f.pid,
        "code",
        json!({
            "action": "edit",
            "file": "src/lib.rs",
            "start_line": 1,
            "end_line": 1,
            "sha": sha,
            "new_text": "pub fn greet() { println!(\"hi\"); }\n"
        }),
    );
    assert_eq!(no_token["isError"], true, "{no_token}");
    assert_eq!(
        no_token["structuredContent"]["code"], "validation_error",
        "{no_token}"
    );
    assert!(text_of(&no_token).contains("preview"), "{no_token}");
    assert_eq!(fs::read_to_string(&src).unwrap(), original);

    let wrong_token = call(
        &f.store,
        &f.pid,
        "code",
        json!({
            "action": "edit",
            "file": "src/lib.rs",
            "start_line": 1,
            "end_line": 1,
            "sha": sha,
            "new_text": "pub fn greet() { println!(\"hi\"); }\n",
            "preview_token": "deadbeef"
        }),
    );
    assert_eq!(wrong_token["isError"], true, "{wrong_token}");
    assert!(text_of(&wrong_token).contains("mismatch"), "{wrong_token}");
    assert_eq!(fs::read_to_string(&src).unwrap(), original);

    let applied = call(
        &f.store,
        &f.pid,
        "code",
        json!({
            "action": "edit",
            "file": "src/lib.rs",
            "start_line": 1,
            "end_line": 1,
            "sha": sha,
            "new_text": "pub fn greet() { println!(\"hi\"); }\n",
            "preview_token": token
        }),
    );
    assert_eq!(applied["isError"], false, "{applied}");
    assert!(text_of(&applied).contains("edited 1 file(s)"));
    let after = fs::read_to_string(&src).unwrap();
    assert!(after.contains("println!(\"hi\")"), "{after}");

    // write_globs blocks disallowed paths even without require_preview.
    f.store
        .set_setting_str("policy.require_preview", "false")
        .unwrap();
    f.store
        .set_setting_str("policy.write_globs", "src/allowed/**")
        .unwrap();
    let blocked = call(
        &f.store,
        &f.pid,
        "code",
        json!({
            "action": "edit",
            "file": "src/lib.rs",
            "start_line": 1,
            "end_line": 1,
            "sha": full_hash(after.as_bytes()),
            "new_text": "blocked\n"
        }),
    );
    assert_eq!(blocked["isError"], true, "{blocked}");
    assert_eq!(
        blocked["structuredContent"]["code"], "validation_error",
        "{blocked}"
    );
    assert!(text_of(&blocked).contains("not allowed"), "{blocked}");
    assert_eq!(fs::read_to_string(&src).unwrap(), after);

    // A matching path is allowed.
    fs::create_dir_all(f.ws.join("src/allowed")).unwrap();
    let allowed_path = f.ws.join("src/allowed/lib.rs");
    let allowed_original = "pub fn ok() {}\n";
    fs::write(&allowed_path, allowed_original).unwrap();
    let allowed = call(
        &f.store,
        &f.pid,
        "code",
        json!({
            "action": "edit",
            "file": "src/allowed/lib.rs",
            "start_line": 1,
            "end_line": 1,
            "sha": full_hash(allowed_original.as_bytes()),
            "new_text": "pub fn ok() { /* edited */ }\n"
        }),
    );
    assert_eq!(allowed["isError"], false, "{allowed}");
    assert!(
        fs::read_to_string(&allowed_path)
            .unwrap()
            .contains("edited")
    );
}

#[test]
fn settings_status_and_doctor_report_fields_and_closed_issue_codes() {
    let f = fixture();
    let health = f.store.project_health(&f.pid).unwrap();
    let value = serde_json::to_value(&health).unwrap();
    for key in [
        "projectId",
        "root",
        "schemaVersion",
        "sqliteIntegrity",
        "workspaceExists",
        "dataDir",
        "dataDirWritableEstimate",
        "dbBytes",
        "nodes",
        "edges",
        "pendingReviews",
        "latestCheckpoint",
        "latestVerification",
        "codeEnabled",
        "codeIndexedFiles",
        "codeSymbols",
        "codeIndexedAt",
        "codeStaleFiles",
        "issues",
    ] {
        assert!(
            value.get(key).is_some(),
            "ProjectHealth missing {key}: {value}"
        );
    }
    assert_eq!(value["projectId"], f.pid);
    assert_eq!(value["sqliteIntegrity"], "ok");
    assert_eq!(value["workspaceExists"], true);
    assert_eq!(value["dataDirWritableEstimate"], true);
    assert!(value["latestCheckpoint"].is_null());
    assert!(value["latestVerification"].is_null());
    let codes: Vec<&str> = health.issues.iter().map(|i| i.code.as_str()).collect();
    for expected in ["no_checkpoint", "no_verification", "code_index_empty"] {
        assert!(
            codes.contains(&expected),
            "missing issue {expected}: {codes:?}"
        );
    }
    for absent in [
        "workspace_missing",
        "sqlite_integrity",
        "data_dir_not_writable",
    ] {
        assert!(
            !codes.contains(&absent),
            "unexpected issue {absent}: {codes:?}"
        );
    }

    // Pending review + checkpoint + verification + code index.
    let pending = f
        .store
        .remember(
            &f.pid,
            RememberInput {
                kind: Some("note".into()),
                title: "Pending health note".into(),
                content: "pending health".into(),
                capture: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(pending.review_state, "pending");
    let cp = f
        .store
        .create_checkpoint(&f.pid, Some("health"), "manual")
        .unwrap();
    let verification = f
        .store
        .record_verification(
            &f.pid,
            Some(&cp.id),
            "unit checks",
            Some("cargo test"),
            "pass",
            None,
            None,
        )
        .unwrap()
        .verification;
    fs::write(f.ws.join("src/lib.rs"), "pub fn greet() {}\n").unwrap();
    f.store.index_code(&f.pid).unwrap();
    let health2 = f.store.project_health(&f.pid).unwrap();
    assert_eq!(health2.pending_reviews, 1);
    assert_eq!(health2.latest_checkpoint.as_deref(), Some(cp.id.as_str()));
    let latest_v = health2.latest_verification.as_deref().unwrap();
    assert!(latest_v.contains("pass") && latest_v.contains(&verification.id));
    assert!(health2.code_indexed_files >= 1);
    assert!(health2.code_symbols >= 1);
    assert!(health2.code_indexed_at.is_some());
    assert_eq!(health2.code_stale_files, 0);
    let codes2: Vec<&str> = health2.issues.iter().map(|i| i.code.as_str()).collect();
    assert!(codes2.contains(&"pending_reviews"));
    for absent in [
        "no_checkpoint",
        "no_verification",
        "code_index_empty",
        "code_index_stale",
    ] {
        assert!(!codes2.contains(&absent), "unexpected {absent}: {codes2:?}");
    }

    // Changed indexed file => stale warning.
    fs::write(
        f.ws.join("src/lib.rs"),
        "pub fn greet() { /* changed after index */ }\n",
    )
    .unwrap();
    let health3 = f.store.project_health(&f.pid).unwrap();
    assert_eq!(health3.code_stale_files, 1);
    let stale = health3
        .issues
        .iter()
        .find(|i| i.code == "code_index_stale")
        .expect("stale issue");
    assert_eq!(stale.severity, "warn");

    // MCP settings status/doctor text.
    let status = call(&f.store, &f.pid, "settings", json!({ "action": "status" }));
    assert_eq!(status["isError"], false, "{status}");
    let status_text = text_of(&status);
    assert!(status_text.contains("Cortex status"), "{status_text}");
    assert!(status_text.contains("sqlite: ok"), "{status_text}");
    assert!(status_text.contains("code_index_stale"), "{status_text}");
    let doctor = call(&f.store, &f.pid, "settings", json!({ "action": "doctor" }));
    assert_eq!(doctor["isError"], false, "{doctor}");
    let doctor_text = text_of(&doctor);
    assert!(
        doctor_text.contains("Cortex settings doctor"),
        "{doctor_text}"
    );
    assert!(doctor_text.contains("code_index_stale"), "{doctor_text}");
    assert!(doctor_text.contains("hint:"), "{doctor_text}");

    // Disabled code info issue.
    f.store.set_setting_str("code.enabled", "false").unwrap();
    let health4 = f.store.project_health(&f.pid).unwrap();
    assert!(
        health4
            .issues
            .iter()
            .any(|i| i.code == "code_disabled" && i.severity == "info")
    );

    // Missing workspace error issue.
    fs::remove_dir_all(&f.ws).unwrap();
    let health5 = f.store.project_health(&f.pid).unwrap();
    assert!(!health5.workspace_exists);
    assert!(
        health5
            .issues
            .iter()
            .any(|i| i.code == "workspace_missing" && i.severity == "error")
    );
}

#[test]
fn catalog_metadata_and_payload_caps_match_r12() {
    let f = fixture();
    let tools = tool_definitions();
    assert_eq!(tools.len(), 14);
    assert_eq!(all_tool_count(), 14);
    // `roll` waits behind its module, which is off by default.
    assert_eq!(tool_definitions_for(&f.store).len(), 13);
    f.store.set_setting_str("rolling.enabled", "true").unwrap();
    assert_eq!(tool_definitions_for(&f.store).len(), 14);
    f.store.set_setting_str("code.enabled", "false").unwrap();
    f.store.set_setting_str("skills.enabled", "false").unwrap();
    f.store
        .set_setting_str("extensions.enabled", "false")
        .unwrap();
    f.store.set_setting_str("rolling.enabled", "false").unwrap();
    let disabled = tool_definitions_for(&f.store);
    assert_eq!(disabled.len(), 10);
    assert!(disabled.iter().any(|t| t["name"] == "task"));

    let payload = serde_json::to_string(&json!({ "tools": tools })).unwrap();
    eprintln!(
        "R12 tools/list payload: {} bytes, {} tokens",
        payload.len(),
        tool_list_tokens()
    );
    assert!(
        payload.len() <= 13_500,
        "payload too heavy: {}",
        payload.len()
    );
    assert!(tool_list_tokens() <= 3_400, "tokens too heavy");

    let task = tools.iter().find(|t| t["name"] == "task").unwrap();
    assert_eq!(task["title"], "Task Loop");
    assert_eq!(task["annotations"]["title"], "Task Loop");
    assert_eq!(task["annotations"]["destructiveHint"], true);
    assert_eq!(task["annotations"]["openWorldHint"], false);
    assert!(task["annotations"].get("idempotentHint").is_none());
    assert_eq!(
        task["inputSchema"]["properties"]["action"]["enum"],
        json!(["start", "finish"])
    );
    assert_eq!(
        task["inputSchema"]["properties"]["budget_tokens"]["minimum"],
        300
    );
    assert_eq!(
        task["inputSchema"]["properties"]["budget_tokens"]["maximum"],
        8000
    );
    assert_eq!(task["inputSchema"]["properties"]["items"]["maxItems"], 20);
    // remember and task share the shallow item schema bytes.
    let remember = tools.iter().find(|t| t["name"] == "remember").unwrap();
    assert_eq!(
        remember["inputSchema"]["properties"]["items"]["items"],
        task["inputSchema"]["properties"]["items"]["items"]
    );
    let checkpoint = tools.iter().find(|t| t["name"] == "checkpoint").unwrap();
    assert!(
        checkpoint["inputSchema"]["properties"]["dry_run"]["description"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    assert!(
        checkpoint["inputSchema"]["properties"]["confirm"]["description"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    let code = tools.iter().find(|t| t["name"] == "code").unwrap();
    assert!(
        code["inputSchema"]["properties"]["preview"]["description"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    assert!(
        code["inputSchema"]["properties"]["preview_token"]["description"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    let settings = tools.iter().find(|t| t["name"] == "settings").unwrap();
    let actions = settings["inputSchema"]["properties"]["action"]["enum"]
        .as_array()
        .unwrap();
    for action in ["list", "get", "status", "doctor"] {
        assert!(
            actions.contains(&json!(action)),
            "missing settings action {action}"
        );
    }
}

/// Inputs that made agents repeat a call in recorded sessions.
#[test]
fn inputs_agents_often_send_are_put_right_instead_of_refused() {
    let f = fixture();
    let root = f.store.list_projects().unwrap()[0]
        .root_path
        .clone()
        .unwrap();
    let file = std::path::Path::new(&root).join("fee.py");
    std::fs::write(&file, "def fee(x):\n    return x\n").unwrap();
    let outside = tempfile::NamedTempFile::new().unwrap();

    let saved = call(
        &f.store,
        &f.pid,
        "remember",
        json!({ "items": [
            { "kind": "fact", "title": "Fee", "content": "The fee is the input.",
              "status": "verified", "evidence_ids": ["fee.py:2"] },
            { "kind": "fact", "title": "Report", "content": "The report is elsewhere.",
              "file_path": outside.path().to_string_lossy() },
            { "content": "Colours are chosen late." },
            { "kind": "idea", "title": "Later", "content": "Maybe a cache.", "capture": true },
        ]}),
    );
    assert!(text_of(&saved).contains("saved 4/4"), "{saved}");
    let nodes = f.store.all_nodes(&f.pid).unwrap();
    let node = |title: &str| nodes.iter().find(|n| n.title.contains(title)).unwrap();
    assert_eq!(node("Fee").status, "unverified");
    assert_eq!(node("Fee").meta["cited"], json!(["fee.py:2"]));
    assert_eq!(node("Report").file_path, None);
    assert_eq!(node("Colours").kind.as_str(), "note");

    // An id that does not exist stays an error, and so does a path with `..`.
    for item in [
        json!({ "kind": "fact", "content": "x y", "evidence_ids": ["n_0123456789abcdef"] }),
        json!({ "kind": "fact", "content": "x z", "file_path": format!("{root}/../other") }),
    ] {
        let bad = call(&f.store, &f.pid, "remember", item);
        assert_eq!(bad["isError"], true, "{bad}");
    }

    let started = call(
        &f.store,
        &f.pid,
        "task",
        json!({ "action": "start", "task": "add a fee", "done_when": ["a", "b", "c", "d"] }),
    );
    assert_ne!(started["isError"], true, "{started}");

    let edit = |old: &str| {
        call(
            &f.store,
            &f.pid,
            "code",
            json!({ "action": "edit", "edits": [
                { "file": "fee.py", "oldText": old, "new_text": "    return x + 1" }
            ]}),
        )
    };
    assert_eq!(edit("    return y")["isError"], true);
    assert_ne!(edit("    return x")["isError"], true);
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "def fee(x):\n    return x + 1\n"
    );
}

#[test]
fn open_done_when_lines_are_named_once_together() {
    let f = fixture();
    let start = json!({ "action": "start", "task": "add a fee", "done_when": ["fee is saved", "blank name refused"] });
    call(&f.store, &f.pid, "task", start);
    let finish = call(
        &f.store,
        &f.pid,
        "task",
        json!({ "action": "finish", "items": [
            { "kind": "file", "title": "fee.py", "content": "Holds the fee.", "status": "verified" },
            { "kind": "decision", "title": "Fee", "content": "One fee per order.", "status": "unverified" }
        ]}),
    );
    let text = text_of(&finish);
    assert!(
        text.contains("- no passing check covers: fee is saved; blank name refused\n"),
        "{text}"
    );
    assert!(
        text.contains("file/current") && text.contains("decision/proposed"),
        "{text}"
    );
}
