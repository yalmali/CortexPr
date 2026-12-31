//! OpenCode records become a list of steps.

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

    let file = dir.path().join("opencode.db");
    let conn = rusqlite::Connection::open(&file).unwrap();
    conn.execute_batch(
        "CREATE TABLE session (id TEXT, parent_id TEXT, title TEXT, directory TEXT, time_updated INTEGER);
         CREATE TABLE message (id TEXT, session_id TEXT, time_created INTEGER, data TEXT);
         CREATE TABLE part (id TEXT, message_id TEXT, session_id TEXT, time_created INTEGER, data TEXT);",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session VALUES ('ses_1', NULL, 'Look at the tests', ?1, 5), ('ses_2', 'ses_1', 'helper', ?1, 6), ('ses_3', NULL, 'Elsewhere', '/somewhere/else', 7)",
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
        open_code: Some(file),
    };
    let found = sessions(&from, &root, 10).unwrap();
    let titles: Vec<&str> = found.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(titles, ["Look at the tests"]);

    let steps = session_steps(&from, &root, "ses_1").unwrap();
    assert_eq!(
        kinds(&steps),
        [
            (StepKind::Asked, "Look", false),
            (StepKind::Read, "a.rs", true)
        ]
    );
    // Neither the session of another folder nor a path is opened.
    assert!(session_steps(&from, &root, "ses_3").is_err());
    assert!(session_steps(&from, &root, "../ses_1").is_err());
}
