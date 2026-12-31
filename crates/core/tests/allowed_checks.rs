//! What an agent may run through `verify result=run`.

use cortex_core::mcp::{McpSession, call_tool, handle_rpc_with_session};
use cortex_core::{CorePaths, Store};
use serde_json::json;

#[cfg(unix)]
#[test]
fn an_agent_runs_only_what_a_person_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let root = dir.path().join("shop");
    std::fs::create_dir(&root).unwrap();
    let project = store.ensure_project_at(&root).unwrap().id;
    let run = |name: &str| {
        let input = json!({ "name": name, "result": "run" });
        call_tool(&store, &project, "verify", Some(input))
    };
    // The name is never taken as a command.
    let refused = run("touch made-by-agent");
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(!root.join("made-by-agent").exists());

    store
        .allow_check(&project, "test", "echo seen > ran.txt; echo all fine")
        .unwrap();
    let done = run("test").to_string();
    assert!(done.contains("result=pass"), "{done}");
    assert!(root.join("ran.txt").exists());

    // A command sent along is not run either; the allowed one is.
    let input = json!({ "name": "test", "result": "run", "command": "touch made-by-agent" });
    let done = call_tool(&store, &project, "verify", Some(input));
    assert_eq!(done["isError"], false, "{done}");
    assert!(!root.join("made-by-agent").exists());
}

#[test]
fn running_a_check_is_offered_only_where_one_is_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let [with, without] = ["shop", "blog"].map(|name| {
        let root = dir.path().join(name);
        std::fs::create_dir(&root).unwrap();
        store.ensure_project_at(&root).unwrap().id
    });
    store.allow_check(&with, "unit tests", "true").unwrap();
    let offered = |project: &str| {
        let ask = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
        let mut session = McpSession::new();
        let answer = handle_rpc_with_session(&store, project, &ask, "0", &mut session).unwrap();
        let tools = answer["result"]["tools"].as_array().unwrap().clone();
        let verify = tools.into_iter().find(|t| t["name"] == "verify").unwrap();
        verify["inputSchema"]["properties"]["result"].to_string()
    };
    assert!(offered(&with).contains("unit tests") && offered(&with).contains("\"run\""));
    assert!(!offered(&without).contains("\"run\""));
}

#[test]
fn a_check_that_was_not_run_leaves_no_record() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let root = dir.path().join("shop");
    std::fs::create_dir(&root).unwrap();
    let project = store.ensure_project_at(&root).unwrap().id;
    for (tool, input) in [
        ("verify", json!({ "name": "tests", "result": "not_run" })),
        (
            "task",
            json!({ "action": "finish", "name": "tests", "result": "not_run" }),
        ),
    ] {
        let answer = call_tool(&store, &project, tool, Some(input));
        assert_eq!(answer["isError"], false, "{answer}");
        assert!(answer.to_string().contains("not run"), "{answer}");
    }
    assert!(store.list_verifications(&project, 10).unwrap().is_empty());
}

#[test]
fn a_claimed_pass_can_be_taken_back() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let root = dir.path().join("shop");
    std::fs::create_dir(&root).unwrap();
    let project = store.ensure_project_at(&root).unwrap().id;
    let verify = |name: &str, result: &str| {
        let input = json!({ "name": name, "command": format!("make {name}"), "result": result });
        call_tool(&store, &project, "verify", Some(input)).to_string()
    };
    assert!(verify("tests", "pass").contains("If you did not run it"));
    verify("build", "pass");
    assert!(verify("tests", "not_run").contains("withdrawn"));
    let left = store.list_verifications(&project, 10).unwrap();
    let result = |name: &str| left.iter().find(|v| v.name == name).unwrap().result.clone();
    assert_eq!(result("tests"), "no_evidence");
    assert_eq!(result("build"), "pass");
}
