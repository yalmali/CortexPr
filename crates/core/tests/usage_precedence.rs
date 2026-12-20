//! CORE-4: usage.v2 precedence, malformed-row, error-path, control-char and
//! path-filter guarantees. Small self-contained OpenCode-shaped SQLite DBs in
//! temp dirs; the host DB is only ever opened read-only.

use std::path::{Path, PathBuf};

use cortex_core::usage::{PriceTable, read_opencode_usage};
use rusqlite::Connection;

const ASSISTANT_V2: &str = r#"{"role":"assistant","providerID":"openai","modelID":"gpt-5","tokens":{"input":100,"output":10,"reasoning":0,"cache":{"read":0,"write":0}},"cost":0.5}"#;
const ASSISTANT_LEGACY: &str = r#"{"role":"assistant","providerID":"openai","modelID":"gpt-5","tokens":{"input":7,"output":3,"reasoning":0,"cache":{"read":0,"write":0}},"cost":0.1}"#;

fn schema(conn: &Connection) {
    conn.execute_batch(
        "CREATE TABLE session_v2(id TEXT PRIMARY KEY, directory TEXT, cost REAL,
            tokens_input INTEGER, tokens_output INTEGER, tokens_reasoning INTEGER,
            tokens_cache_read INTEGER, tokens_cache_write INTEGER);
         CREATE TABLE session(id TEXT PRIMARY KEY, directory TEXT, cost REAL,
            tokens_input INTEGER, tokens_output INTEGER, tokens_reasoning INTEGER,
            tokens_cache_read INTEGER, tokens_cache_write INTEGER);
         CREATE TABLE session_message(id TEXT PRIMARY KEY, session_id TEXT, type TEXT,
            time_created INTEGER, data TEXT);
         CREATE TABLE message(id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, data TEXT);
         INSERT INTO session(id, directory) VALUES ('s1', '/work/proj');",
    )
    .unwrap();
}

fn db_with(v2: &[(&str, &str)], legacy: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("opencode.db");
    let conn = Connection::open(&path).unwrap();
    schema(&conn);
    for (id, data) in v2 {
        conn.execute(
            "INSERT INTO session_message(id, session_id, type, time_created, data) VALUES (?1, 's1', 'assistant', 1, ?2)",
            (id, data),
        )
        .unwrap();
    }
    for (id, data) in legacy {
        conn.execute(
            "INSERT INTO message(id, session_id, time_created, data) VALUES (?1, 's1', 1, ?2)",
            (id, data),
        )
        .unwrap();
    }
    (dir, path)
}

fn read(path: &Path, filter: Option<&Path>) -> cortex_core::usage::UsageReport {
    read_opencode_usage(path, filter, &PriceTable::builtin().unwrap()).unwrap()
}

#[test]
fn invalid_v2_row_does_not_shadow_valid_legacy_row() {
    let invalid_v2 = r#"{"role":"assistant","tokens":{"input":"oops"}}"#;
    let (_d, path) = db_with(&[("m1", invalid_v2)], &[("m1", ASSISTANT_LEGACY)]);
    let report = read(&path, None);
    assert_eq!(report.totals.messages, 1, "legacy row must be counted");
    assert_eq!(report.totals.total_tokens, 10);
    assert_eq!(report.skips.invalid_tokens, 1);
    assert_eq!(report.skips.duplicate_ids, 0);
}

#[test]
fn malformed_v2_json_does_not_shadow_valid_legacy_row() {
    let (_d, path) = db_with(&[("m2", "{not json")], &[("m2", ASSISTANT_LEGACY)]);
    let report = read(&path, None);
    assert_eq!(report.totals.messages, 1);
    assert_eq!(report.totals.total_tokens, 10);
    assert_eq!(report.skips.malformed_rows, 1);
}

#[test]
fn valid_v2_row_still_wins_over_legacy_duplicate() {
    let (_d, path) = db_with(&[("m3", ASSISTANT_V2)], &[("m3", ASSISTANT_LEGACY)]);
    let report = read(&path, None);
    assert_eq!(report.totals.messages, 1);
    assert_eq!(report.totals.total_tokens, 110);
    assert_eq!(report.skips.duplicate_ids, 1);
}

#[test]
fn control_characters_are_stripped_from_db_labels() {
    let data = r#"{"role":"assistant","providerID":"open\u001bai","modelID":"gpt\u00075\n","tokens":{"input":1,"output":0,"reasoning":0,"cache":{"read":0,"write":0}}}"#;
    let (_d, path) = db_with(&[("m4", data)], &[]);
    let report = read(&path, None);
    let model = &report.models[0];
    assert!(
        !model.provider.chars().any(char::is_control),
        "{:?}",
        model.provider
    );
    assert!(
        !model.model.chars().any(char::is_control),
        "{:?}",
        model.model
    );
    assert_eq!(model.model, "gpt5");
}

#[test]
fn project_filter_matches_trailing_slash_variant() {
    let (_d, path) = db_with(&[("m5", ASSISTANT_V2)], &[]);
    let with_slash = PathBuf::from("/work/proj/");
    let report = read(&path, Some(&with_slash));
    assert_eq!(
        report.totals.messages, 1,
        "trailing slash must not change the match"
    );
    let other = PathBuf::from("/work/other");
    assert_eq!(read(&path, Some(&other)).totals.messages, 0);
}

#[test]
fn missing_database_is_a_validation_error() {
    let err = read_opencode_usage(
        Path::new("/nonexistent/opencode.db"),
        None,
        &PriceTable::builtin().unwrap(),
    );
    assert!(err.is_err());
}

#[test]
fn non_opencode_sqlite_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("other.db");
    Connection::open(&path)
        .unwrap()
        .execute_batch("CREATE TABLE t(x INTEGER);")
        .unwrap();
    let err = read_opencode_usage(&path, None, &PriceTable::builtin().unwrap());
    assert!(err.is_err());
}

#[test]
fn logical_id_invalid_on_both_surfaces_is_counted_once() {
    let invalid = r#"{"role":"assistant","tokens":{"input":"oops"}}"#;
    let (_d, path) = db_with(&[("m6", invalid)], &[("m6", invalid)]);
    let report = read(&path, None);
    assert_eq!(report.skips.invalid_tokens, 1);
    assert_eq!(report.totals.messages, 0);
}
