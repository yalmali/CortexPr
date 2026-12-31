//! Memories a person edited stay theirs; the memory check only suggests; the
//! reasons written in the code are found; and a session can look up its own
//! messages after compaction.

use std::fs;
use std::path::PathBuf;

use cortex_core::hooks::run_claude_hook;
use cortex_core::mcp::call_tool;
use cortex_core::{CorePaths, Store};
use serde_json::{Value, json};

struct Env {
    dir: tempfile::TempDir,
    store: Store,
    root: PathBuf,
    project: String,
}

fn setup() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let root = dir.path().join("proj");
    fs::create_dir_all(root.join("src")).unwrap();
    let project = store.ensure_project_at(&root).unwrap().id;
    Env {
        dir,
        store,
        root,
        project,
    }
}

fn text(v: &Value) -> String {
    v["content"][0]["text"].as_str().unwrap().to_string()
}

impl Env {
    fn call(&self, tool: &str, args: Value) -> Value {
        call_tool(&self.store, &self.project, tool, Some(args))
    }

    fn save(&self, value: Value) -> cortex_core::model::Node {
        self.store
            .remember(&self.project, serde_json::from_value(value).unwrap())
            .unwrap()
            .node
    }
}

#[test]
fn an_agent_can_only_propose_changes_to_a_memory_a_person_edited() {
    let e = setup();
    let item =
        json!({"kind": "decision", "title": "Use sqlite", "content": "One file, no server."});
    let id = e.save(item.clone()).id;
    let mut change = item.clone();
    change["status"] = json!("superseded");
    // Untouched by a person: the agent may update its own record.
    e.call("remember", change.clone());
    assert_eq!(e.store.get_node(&id).unwrap().unwrap().status, "superseded");

    e.store
        .update_node(&e.project, &id, None, None, Some("accepted"), None, None)
        .unwrap();
    let out = e.call("remember", change.clone());
    assert_eq!(out["isError"], false, "{out}");
    assert!(text(&out).contains("edited by a person"), "{out}");
    assert_eq!(e.store.get_node(&id).unwrap().unwrap().status, "accepted");
    // The proposal waits for the person, once.
    e.call("remember", change.clone());
    let queue = e
        .store
        .review_queue(&e.project, Some("pending"), None, 10)
        .unwrap();
    assert_eq!(queue.len(), 1);
    assert!(
        queue[0].node.content.contains("accepted -> superseded"),
        "{:?}",
        queue[0].node.content
    );
    // The same through task finish; saving it unchanged is no proposal.
    e.call("task", json!({"action": "finish", "items": [change]}));
    assert_eq!(e.store.get_node(&id).unwrap().unwrap().status, "accepted");
    e.call("remember", item.clone());
    assert_eq!(
        e.store
            .review_queue(&e.project, Some("pending"), None, 10)
            .unwrap()
            .len(),
        1
    );
    // An agent cannot claim that a person made its record.
    let mut fake =
        json!({"kind": "note", "title": "x", "content": "mine", "meta": {"human_edited": true}});
    e.call("remember", fake.clone());
    fake["tags"] = json!(["later"]);
    assert!(!text(&e.call("remember", fake)).contains("edited by a person"));
}

#[test]
fn missing_and_foreign_memories_give_the_same_answer() {
    let e = setup();
    let other = e.dir.path().join("other");
    fs::create_dir_all(&other).unwrap();
    let other = e.store.ensure_project_at(&other).unwrap().id;
    let foreign = e
        .store
        .remember(
            &other,
            serde_json::from_value(json!({"kind": "note", "title": "a", "content": "secret plan"}))
                .unwrap(),
        )
        .unwrap()
        .node
        .id;
    let own = e
        .save(json!({"kind": "note", "title": "b", "content": "b"}))
        .id;
    let answer = |id: &str| {
        let out = e.call(
            "link",
            json!({"from_id": own, "to_id": id, "relation": "relates_to"}),
        );
        out.to_string().replace(id, "ID")
    };
    assert_eq!(answer(&foreign), answer("n_0000000000000000"));
}

#[test]
fn the_memory_check_lists_problems_and_changes_nothing() {
    let e = setup();
    fs::write(e.root.join("src/a.rs"), "fn a() {}\n").unwrap();
    e.save(json!({"kind": "fact", "title": "a is empty", "content": "The function `a` is empty", "filePath": "src/a.rs"}));
    fs::remove_file(e.root.join("src/a.rs")).unwrap();
    e.save(json!({"kind": "decision", "title": "Cache sessions in redis", "content": "Cache the user sessions in redis because processes share them."}));
    e.save(json!({"kind": "decision", "title": "Cache sessions in redis now", "content": "Cache the user sessions in redis because the processes share them."}));
    e.save(json!({"kind": "note", "title": "Lunch", "content": "The build machine sits in the cellar"}));
    let before = e.store.recent_nodes(&e.project, 50).unwrap();
    let found = e.store.lint_memory(&e.project).unwrap();
    let problems: Vec<&str> = found.iter().map(|f| f.problem.as_str()).collect();
    assert!(
        problems.contains(&"file_gone") && problems.contains(&"near_duplicate"),
        "{found:?}"
    );
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(
        found.iter().all(|f| f.suggestion.contains("cortex ")),
        "{found:?}"
    );
    let after = e.store.recent_nodes(&e.project, 50).unwrap();
    assert_eq!(
        serde_json::to_string(&before).unwrap(),
        serde_json::to_string(&after).unwrap()
    );
}

#[test]
fn reasons_in_comments_show_up_in_the_plan_and_can_be_proposed() {
    let e = setup();
    fs::write(
        e.root.join("src/pay.rs"),
        "// WHY: the gateway drops the first call after\n// a cold start, so we retry once.\nfn pay() {}\n\n// See ADR-0012 for the limit.\nfn limit() {}\nfn x() { let s = \"WHY: not a comment\"; }\n// a normal remark\n",
    )
    .unwrap();
    fs::write(
        e.root.join("src/b.py"),
        "# HACK: pinned until upstream fixes tz\nx = 1\n",
    )
    .unwrap();
    e.store.index_code(&e.project).unwrap();
    let all = e.store.code_reasons(&e.project, None).unwrap();
    let texts: Vec<&str> = all.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(all.len(), 3, "{all:?}");
    assert!(
        texts
            .iter()
            .any(|t| t.contains("cold start, so we retry once")),
        "{texts:?}"
    );
    let plan = e
        .store
        .code_change_plan(&e.project, "src/pay.rs", None, 8)
        .unwrap();
    assert!(
        plan.contains("src/pay.rs:1") && plan.contains("retry once"),
        "{plan}"
    );
    assert!(!plan.contains("pinned until"), "{plan}");
    // Saving them only proposes them.
    assert_eq!(
        e.store
            .propose_code_reasons(&e.project, &e.store.code_reasons(&e.project, None).unwrap())
            .unwrap(),
        3
    );
    assert_eq!(
        e.store
            .propose_code_reasons(&e.project, &e.store.code_reasons(&e.project, None).unwrap())
            .unwrap(),
        0
    );
    assert_eq!(
        e.store
            .review_queue(&e.project, Some("pending"), None, 10)
            .unwrap()
            .len(),
        3
    );
}

fn transcript(e: &Env) -> PathBuf {
    let path = e.dir.path().join("t.jsonl");
    let file = |p: &str| e.root.join(p).display().to_string();
    let lines = [
        json!({"type": "user", "timestamp": "2026-12-24T10:00:00Z", "message": {"role": "user", "content": "Keep the retry limit at seven, the bank asked for it"}}),
        json!({"type": "assistant", "message": {"role": "assistant", "content": [
            {"type": "text", "text": "The timeout comes from the proxy, not from the bank."},
            {"type": "tool_use", "name": "Read", "input": {"file_path": file("src/bank.rs")}}]}}),
        json!({"type": "assistant", "message": {"role": "assistant", "content": [
            {"type": "tool_use", "name": "Edit", "input": {"file_path": file("src/retry.rs"), "old_string": "a", "new_string": "b"}}]}}),
        json!({"type": "user", "message": {"role": "user", "content": "deploy key is ghp_0123456789abcdefghijABCDEFGHIJ012345 for the bank"}}),
        json!({"type": "user", "isMeta": true, "message": {"role": "user", "content": "bank meta noise"}}),
    ];
    let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
    fs::write(&path, body + "{broken\n").unwrap();
    path
}

#[test]
fn compaction_keeps_the_list_of_files_and_old_messages_stay_searchable() {
    let e = setup();
    let path = transcript(&e);
    let hook = |event: &str, extra: Value| {
        let mut input = json!({"session_id": "s1", "cwd": e.root, "transcript_path": path});
        for (k, v) in extra.as_object().unwrap() {
            input[k] = v.clone();
        }
        run_claude_hook(&e.store, event, &input).unwrap()
    };
    let summary = hook("pre-compact", json!({"trigger": "auto"})).unwrap();
    let summary = summary.as_str().unwrap();
    for want in [
        "## Files",
        "changed: src/retry.rs",
        "read: src/bank.rs",
        "## Next step",
    ] {
        assert!(summary.contains(want), "{want}: {summary}");
    }
    let brief = hook("session-start", json!({"source": "compact"}))
        .unwrap()
        .to_string();
    assert!(brief.contains("kind=message"), "{brief}");

    let out = text(&e.call(
        "search",
        json!({"query": "bank retry limit", "kind": "message"}),
    ));
    assert!(
        out.contains("limit at seven") && out.contains("user"),
        "{out}"
    );
    assert!(!out.contains("meta noise"), "{out}");
    let out = text(&e.call(
        "search",
        json!({"query": "deploy key bank", "kind": "message"}),
    ));
    assert!(!out.contains("ghp_0123"), "{out}");
    let none = text(&e.call("search", json!({"query": "zebra", "kind": "message"})));
    assert!(none.contains("no matches"), "{none}");
}

#[test]
fn a_transcript_path_that_is_no_transcript_is_not_read() {
    let e = setup();
    let secret = e.dir.path().join("secret.txt");
    fs::write(
        &secret,
        "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"bank secret\"}}\n",
    )
    .unwrap();
    for path in [secret.clone(), e.dir.path().join("link.jsonl")] {
        #[cfg(unix)]
        if path.extension().is_some_and(|x| x == "jsonl") {
            std::os::unix::fs::symlink(&secret, &path).unwrap();
        }
        run_claude_hook(&e.store, "session-start", &json!({"session_id": "s", "cwd": e.root, "source": "compact", "transcript_path": path})).unwrap();
        let out = text(&e.call("search", json!({"query": "bank", "kind": "message"})));
        assert!(!out.contains("secret"), "{out}");
    }
}
