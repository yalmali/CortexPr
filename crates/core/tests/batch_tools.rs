//! Batched MCP calls: several searches or reads in one tool call, so an
//! agent spends one turn instead of N.

use std::fs;

use cortex_core::CorePaths;
use cortex_core::Store;
use cortex_core::mcp::call_tool;
use serde_json::{Value, json};

fn text(v: &Value) -> String {
    v["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn is_error(v: &Value) -> bool {
    v["isError"].as_bool().unwrap_or(false)
}

fn setup() -> (tempfile::TempDir, Store, String) {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::write(
        ws.join("src/lib.rs"),
        "pub fn parse_config(s: &str) -> usize {\n    s.len()\n}\n\npub fn render_report(n: usize) -> String {\n    format!(\"{n}\")\n}\n",
    )
    .unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let pid = store.ensure_project_at(&ws).unwrap().id;
    for (title, content) in [
        (
            "WAL mode chosen",
            "SQLite WAL mode keeps readers unblocked during writes.",
        ),
        (
            "Retry backoff",
            "Busy database errors retry with exponential backoff.",
        ),
    ] {
        store
            .remember(
                &pid,
                serde_json::from_value(
                    json!({"kind": "decision", "title": title, "content": content}),
                )
                .unwrap(),
            )
            .unwrap();
    }
    (dir, store, pid)
}

#[test]
fn memory_search_answers_several_queries_in_one_call() {
    let (_d, store, pid) = setup();
    let out = call_tool(
        &store,
        &pid,
        "search",
        Some(json!({"query": "WAL readers", "queries": ["busy retry backoff", "WAL mode"]})),
    );
    assert!(!is_error(&out), "{out}");
    let t = text(&out);
    assert_eq!(t.matches("## ").count(), 3, "{t}");
    assert!(
        t.contains("WAL mode chosen") && t.contains("Retry backoff"),
        "{t}"
    );
    // The WAL node is listed once in full; the repeat query only cites its id.
    assert_eq!(t.matches("WAL mode chosen").count(), 1, "{t}");
    assert!(t.contains("(shown above)"), "{t}");

    let too_many = call_tool(
        &store,
        &pid,
        "search",
        Some(json!({"query": "a", "queries": ["b", "c", "d", "e", "f", "g"]})),
    );
    assert!(is_error(&too_many), "{too_many}");
}

#[test]
fn code_search_and_read_batch() {
    let (_d, store, pid) = setup();
    let idx = call_tool(&store, &pid, "code", Some(json!({"action": "index"})));
    assert!(!is_error(&idx), "{idx}");
    let out = call_tool(
        &store,
        &pid,
        "code",
        Some(json!({"action": "search", "query": "parse_config", "queries": ["render_report"]})),
    );
    assert!(!is_error(&out), "{out}");
    let t = text(&out);
    assert!(
        t.contains("parse_config") && t.contains("render_report"),
        "{t}"
    );

    let read = call_tool(
        &store,
        &pid,
        "code",
        Some(json!({"action": "read", "reads": [
            {"file": "src/lib.rs", "start_line": 1, "end_line": 3},
            {"file": "src/lib.rs", "start_line": 5, "end_line": 7},
            {"file": "src/missing.rs"}
        ]})),
    );
    assert!(!is_error(&read), "{read}");
    let t = text(&read);
    assert!(t.contains("s.len()") && t.contains("format!"), "{t}");
    // A bad entry reports its own error without hiding the others.
    assert!(t.contains("error:"), "{t}");
}

#[test]
fn batched_read_respects_max_chars_without_a_per_read_floor() {
    let (_d, store, pid) = setup();
    let idx = call_tool(&store, &pid, "code", Some(json!({"action": "index"})));
    assert!(!is_error(&idx), "{idx}");
    let reads: Vec<Value> = (0..8)
        .map(|_| json!({"file": "src/lib.rs", "start_line": 1, "end_line": 2}))
        .collect();
    let over = call_tool(
        &store,
        &pid,
        "code",
        Some(json!({"action": "read", "max_chars": 200, "reads": reads.clone()})),
    );
    assert!(is_error(&over), "{over}");
    assert!(text(&over).contains("too small"), "{}", text(&over));
    let ok = call_tool(
        &store,
        &pid,
        "code",
        Some(json!({"action": "read", "max_chars": 1600, "reads": reads})),
    );
    assert!(!is_error(&ok), "{ok}");
}
