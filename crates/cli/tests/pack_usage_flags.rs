use std::fs;
use std::path::Path;
use std::process::Command;

use rusqlite::{Connection, params};
use serde_json::Value;

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_cortex"))
}

fn savings_events(data: &Path, project: &Path) -> i64 {
    let out = cli()
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "--project-dir",
            project.to_str().unwrap(),
            "savings",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    value["events"].as_i64().unwrap()
}

fn build_opencode_db(path: &Path) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(
        "CREATE TABLE session_v2(
            id TEXT PRIMARY KEY, directory TEXT, cost REAL,
            tokens_input INTEGER, tokens_output INTEGER, tokens_reasoning INTEGER,
            tokens_cache_read INTEGER, tokens_cache_write INTEGER);
         CREATE TABLE session_message(
            id TEXT PRIMARY KEY, session_id TEXT, type TEXT, time_created INTEGER, data TEXT);",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_v2 VALUES ('ses_1','/tmp/work',0.0,1000000,1000000,0,0,0)",
        [],
    )
    .unwrap();
    let data = serde_json::json!({
        "model": {"providerID": "opencode-go", "id": "deepseek-v4.1-flash", "variant": "low"},
        "tokens": {"input": 1000000, "output": 1000000, "reasoning": 0, "cache": {"read": 0, "write": 0}},
        "cost": 0.0,
        "finish": "stop"
    });
    conn.execute(
        "INSERT INTO session_message(id, session_id, type, time_created, data)
         VALUES ('msg_1', 'ses_1', 'assistant', 1700000000000, ?1)",
        params![data.to_string()],
    )
    .unwrap();
}

#[test]
fn pack_preview_skips_savings_but_normal_pack_records() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let project = dir.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let init = cli()
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "--project-dir",
            project.to_str().unwrap(),
            "init",
        ])
        .output()
        .unwrap();
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    // Seed one memory so a normal pack has a non-zero savings baseline.
    let remember = cli()
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "--project-dir",
            project.to_str().unwrap(),
            "remember",
            "--kind",
            "fact",
            "--title",
            "SQLite WAL",
            "--content",
            "WAL allows concurrent readers while a writer is active.",
            "--status",
            "verified",
            "--source-url",
            "https://sqlite.org/wal.html",
        ])
        .output()
        .unwrap();
    assert!(
        remember.status.success(),
        "{}",
        String::from_utf8_lossy(&remember.stderr)
    );

    let preview = cli()
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "--project-dir",
            project.to_str().unwrap(),
            "pack",
            "--preview",
            "SQLite WAL concurrency",
        ])
        .output()
        .unwrap();
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    assert_eq!(
        savings_events(&data, &project),
        0,
        "preview must not log savings"
    );

    let normal = cli()
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "--project-dir",
            project.to_str().unwrap(),
            "pack",
            "SQLite WAL concurrency",
        ])
        .output()
        .unwrap();
    assert!(
        normal.status.success(),
        "{}",
        String::from_utf8_lossy(&normal.stderr)
    );
    assert!(
        savings_events(&data, &project) > 0,
        "normal pack must still log savings"
    );
}

#[test]
fn usage_quiet_output_is_short_and_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("opencode.db");
    build_opencode_db(&db);
    let before = fs::read(&db).unwrap();
    let data = dir.path().join("cortex-data");
    let out = cli()
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "usage",
            "--opencode-db",
            db.to_str().unwrap(),
            "--quiet",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stdout.len() <= 900,
        "quiet usage too long: {} B",
        out.stdout.len()
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("tokens"), "{text}");
    assert!(
        !text.contains("Observed billed usage only"),
        "note must be omitted: {text}"
    );
    assert_eq!(
        fs::read(&db).unwrap(),
        before,
        "usage must not write the host DB"
    );
}
