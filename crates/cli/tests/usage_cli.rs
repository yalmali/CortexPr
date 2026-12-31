use std::fs;
use std::path::Path;
use std::process::Command;

use rusqlite::{Connection, params};
use serde_json::Value;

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
    conn.close().unwrap();
}

fn snapshot_dir(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut entries: Vec<(String, Vec<u8>)> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let path = entry.path();
            let bytes = if path.is_file() {
                fs::read(&path).unwrap()
            } else {
                Vec::new()
            };
            (entry.file_name().to_string_lossy().into_owned(), bytes)
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries
}

#[test]
fn usage_cli_reads_opencode_db_read_only_with_builtin_prices_and_json() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("opencode.db");
    build_opencode_db(&db);
    let before = fs::read(&db).unwrap();
    let data_dir = dir.path().join("cortex-data");
    let out = Command::new(env!("CARGO_BIN_EXE_cortex"))
        .args([
            "--data-dir",
            data_dir.to_str().unwrap(),
            "usage",
            "--opencode-db",
            db.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["source"], "opencode-sqlite");
    assert_eq!(report["surfaces"], serde_json::json!(["session_message"]));
    assert_eq!(report["totals"]["messages"], 1);
    assert_eq!(report["totals"]["totalTokens"], 2_000_000);
    assert_eq!(report["totals"]["pricedMessages"], 1);
    let computed = report["totals"]["computedCostUsd"].as_f64().unwrap();
    assert!(
        (computed - 0.75).abs() < 1e-9,
        "built-in price calculation: {computed}"
    );
    assert_eq!(report["reconciliation"]["matchedSessions"], 1);
    assert_eq!(fs::read(&db).unwrap(), before, "DB must stay unchanged");
    for sidecar in ["opencode.db-wal", "opencode.db-shm"] {
        assert!(
            !dir.path().join(sidecar).exists(),
            "{sidecar} must not be created by a read-only usage run"
        );
    }

    let human = Command::new(env!("CARGO_BIN_EXE_cortex"))
        .args([
            "--data-dir",
            data_dir.to_str().unwrap(),
            "usage",
            "--opencode-db",
            db.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(human.status.success());
    let text = String::from_utf8_lossy(&human.stdout);
    assert!(text.contains("observed billed"), "{text}");
    assert!(text.contains("normalized rows"), "{text}");

    let host = Connection::open(&db).unwrap();
    host.execute_batch(
        "INSERT INTO session_v2 VALUES ('private-session','/private/host-project',0,2,3,0,0,0);
         INSERT INTO session_message VALUES ('private-message', 'private-session', 'assistant', 1700000000000,
             '{\"model\":{\"providerID\":\"private-provider\",\"id\":\"private-model\"},\"tokens\":{\"input\":2,\"output\":3}}');
         CREATE TABLE message(id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, data TEXT);
         INSERT INTO message VALUES ('private-message', 'private-session', 1700000000000,
             '{\"role\":\"assistant\",\"tokens\":{\"input\":2,\"output\":3}}');"
    ).unwrap();
    host.close().unwrap();
    let before = fs::read(&db).unwrap();
    let bundle = |opts: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_cortex"))
            .arg("--data-dir")
            .arg(&data_dir)
            .args(["diagnostics", "show"])
            .args(opts)
            .env("OPENCODE_DB", &db)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let bundle: Value = serde_json::from_slice(&out.stdout).unwrap();
        bundle["hostUsage"].clone()
    };
    assert_eq!(bundle(&[])["reason"], "excluded");
    let included = bundle(&["--include-host-usage"]);
    assert_eq!(included["scope"], "all_host_projects");
    assert_eq!(included["totals"]["totalTokens"], 2_000_005);
    assert_eq!(included["totals"]["messages"], 2);
    assert!(included.get("models").is_none());
    assert!(!included.to_string().contains("deepseek-v4"));
    assert!(!included.to_string().contains("private-"));
    assert_eq!(fs::read(&db).unwrap(), before);
}

#[test]
fn usage_cli_reads_claude_code_transcripts() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("claude/projects/-work/s1.jsonl");
    fs::create_dir_all(session.parent().unwrap()).unwrap();
    let line = serde_json::json!({
        "type": "assistant", "sessionId": "s1", "cwd": "/tmp/work",
        "message": {"id": "m1", "model": "claude-opus-5-6",
                    "usage": {"input_tokens": 1_000_000, "output_tokens": 0}}
    });
    fs::write(&session, format!("{line}\n")).unwrap();
    let run = |extra: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_cortex"))
            .env("CLAUDE_CONFIG_DIR", dir.path().join("claude"))
            .arg("--data-dir")
            .arg(dir.path().join("cortex-data"))
            .args(["usage", "--claude"])
            .args(extra)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let report: Value = serde_json::from_str(&run(&["--json"])).unwrap();
    assert_eq!(report["totals"]["computedCostUsd"], 4.0);
    let text = run(&[]);
    assert!(text.contains("list-price estimate"), "{text}");
    assert!(!text.contains("observed billed"), "{text}");
    assert!(!text.contains("reconcile"), "{text}");

    // Where OpenCode is not used, no option is needed.
    let out = Command::new(env!("CARGO_BIN_EXE_cortex"))
        .env("CLAUDE_CONFIG_DIR", dir.path().join("claude"))
        .env("OPENCODE_DB", dir.path().join("missing.db"))
        .env("HOME", dir.path())
        .arg("--data-dir")
        .arg(dir.path().join("cortex-data"))
        .args(["usage", "--json"])
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["totals"]["computedCostUsd"], 4.0);
}

#[test]
fn usage_cli_missing_db_fails_without_touching_directory() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    fs::create_dir_all(&source).unwrap();
    let db = source.join("missing.db");
    let before = snapshot_dir(&source);
    let out = Command::new(env!("CARGO_BIN_EXE_cortex"))
        .arg("--data-dir")
        .arg(dir.path().join("cortex-data"))
        .args(["usage", "--opencode-db"])
        .arg(&db)
        .arg("--json")
        .output()
        .unwrap();
    assert!(!out.status.success(), "missing database must fail");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.starts_with("error: "), "{stderr}");
    assert!(stderr.contains("OpenCode database not found"), "{stderr}");
    assert!(out.stdout.is_empty(), "no JSON report on failure");
    assert_eq!(snapshot_dir(&source), before);
}

#[test]
fn usage_cli_corrupt_db_fails_without_sidecars() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    fs::create_dir_all(&source).unwrap();
    let db = source.join("opencode.db");
    fs::write(&db, b"not a sqlite database").unwrap();
    let before = snapshot_dir(&source);
    let out = Command::new(env!("CARGO_BIN_EXE_cortex"))
        .arg("--data-dir")
        .arg(dir.path().join("cortex-data"))
        .args(["usage", "--opencode-db"])
        .arg(&db)
        .arg("--json")
        .output()
        .unwrap();
    assert!(!out.status.success(), "corrupt database must fail");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.starts_with("error: "), "{stderr}");
    assert!(stderr.contains("not a database"), "{stderr}");
    assert!(out.stdout.is_empty(), "no JSON report on failure");
    assert_eq!(snapshot_dir(&source), before);
}

#[test]
fn usage_cli_locked_db_fails_without_sidecars() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    fs::create_dir_all(&source).unwrap();
    let db = source.join("opencode.db");
    build_opencode_db(&db);
    // Reading the file in this process would drop its POSIX locks.
    let before = snapshot_dir(&source);
    let host = Connection::open(&db).unwrap();
    host.execute_batch("BEGIN EXCLUSIVE;").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_cortex"))
        .arg("--data-dir")
        .arg(dir.path().join("cortex-data"))
        .args(["usage", "--opencode-db"])
        .arg(&db)
        .arg("--json")
        .output()
        .unwrap();
    let after = snapshot_dir(&source);
    host.execute_batch("ROLLBACK;").unwrap();
    host.close().unwrap();
    assert!(!out.status.success(), "locked database must fail");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.starts_with("error: "), "{stderr}");
    assert!(stderr.contains("locked"), "{stderr}");
    assert!(out.stdout.is_empty(), "no JSON report on failure");
    assert_eq!(after, before);
}
