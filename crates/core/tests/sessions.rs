//! The records of both programs become the same list of steps.

use std::fs;

use cortex_core::sessions::{Records, StepKind, session_steps, sessions};
use serde_json::json;

fn kinds(steps: &[cortex_core::sessions::Step]) -> Vec<(StepKind, &str, bool)> {
    steps
        .iter()
        .map(|s| (s.kind, s.text.as_str(), s.failed))
        .collect()
}

#[test]
fn a_session_is_told_step_by_step() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("shop");
    fs::create_dir(&root).unwrap();
    let cwd = root.to_str().unwrap();
    let claude = dir.path().join("claude");
    fs::create_dir_all(claude.join("shop")).unwrap();
    let key = format!("ghp_{}", "a1B2".repeat(9));
    let lines = [
        json!({"type": "user", "cwd": cwd, "timestamp": "2026-12-30T10:00:00.000Z",
            "message": {"content": "<system-reminder>not said</system-reminder>Fix the cart"}}),
        json!({"type": "assistant", "timestamp": "2026-12-30T10:00:05.000Z", "message": {"content": [
            {"type": "text", "text": "I look at it."},
            {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": format!("TOKEN={key} make")}},
            {"type": "tool_use", "id": "t2", "name": "Edit", "input": {"file_path": "/x/cart.rs"}}]}}),
        json!({"type": "user", "timestamp": "2026-12-30T10:00:09.000Z", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "t1", "is_error": true, "content": "no"}]}}),
    ];
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    fs::write(claude.join("shop/one-1.jsonl"), &text).unwrap();
    let elsewhere = text.replace(cwd, "/somewhere/else");
    fs::write(claude.join("shop/two-2.jsonl"), elsewhere).unwrap();

    let file = dir.path().join("opencode.db");
    let conn = rusqlite::Connection::open(&file).unwrap();
    conn.execute_batch(
        "CREATE TABLE session (id TEXT, parent_id TEXT, title TEXT, directory TEXT, time_updated INTEGER);
         CREATE TABLE message (id TEXT, session_id TEXT, time_created INTEGER, data TEXT);
         CREATE TABLE part (id TEXT, message_id TEXT, session_id TEXT, time_created INTEGER, data TEXT);",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session VALUES ('ses_1', NULL, 'Look at the tests', ?1, 5), ('ses_2', 'ses_1', 'helper', ?1, 6)",
        [cwd],
    )
    .unwrap();
    for (id, role, part) in [
        ("m1", "user", json!({"type": "text", "text": "Look"})),
        (
            "m2",
            "assistant",
            json!({"type": "tool", "tool": "read", "state": {"status": "error", "input": {"filePath": "a.rs"}}}),
        ),
        ("m3", "assistant", json!({"type": "step-finish"})),
    ] {
        let message = json!({ "role": role }).to_string();
        conn.execute(
            "INSERT INTO message VALUES (?1, 'ses_1', 1, ?2)",
            [id, &message],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO part VALUES (?1, ?1, 'ses_1', 1, ?2)",
            [id, &part.to_string()],
        )
        .unwrap();
    }
    drop(conn);

    let from = Records {
        claude,
        open_code: Some(file),
    };
    let found = sessions(&from, &root, 10).unwrap();
    let titles: Vec<&str> = found.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(titles, ["Fix the cart", "Look at the tests"]);

    let steps = session_steps(&from, &root, "one-1").unwrap();
    assert!(
        !steps.iter().any(|s| s.text.contains(&key)),
        "a key is shown"
    );
    let told = kinds(&steps);
    assert_eq!(told[0], (StepKind::Asked, "Fix the cart", false));
    assert_eq!(told[1], (StepKind::Said, "I look at it.", false));
    assert_eq!((told[2].0, told[2].2), (StepKind::Ran, true));
    assert_eq!(told[3], (StepKind::Changed, "/x/cart.rs", false));
    assert_eq!(told.len(), 4);

    let steps = session_steps(&from, &root, "ses_1").unwrap();
    assert_eq!(
        kinds(&steps),
        [
            (StepKind::Asked, "Look", false),
            (StepKind::Read, "a.rs", true)
        ]
    );
    // Neither the session of another folder nor a path is opened.
    assert!(session_steps(&from, &root, "two-2").is_err());
    assert!(session_steps(&from, &root, "../one-1").is_err());
}
