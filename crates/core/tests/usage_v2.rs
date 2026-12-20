//! P2 usage.v2 fixtures: 38 raw OpenCode rows across both storage surfaces,
//! dedupe/conflict handling, missing/invalid rows, local price calculation,
//! cost reconciliation, session aggregate drift, project filter, and
//! read-only host DB guarantee.

use std::fs;
use std::path::{Path, PathBuf};

use cortex_core::usage::{PriceTable, read_opencode_usage};
use rusqlite::{Connection, params};
use serde_json::Value;

fn fixture_json() -> Value {
    let raw = fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/fixtures/usage-v1.json"
    ))
    .unwrap();
    serde_json::from_str(&raw).unwrap()
}

fn opt_i64(v: Option<&Value>) -> Option<i64> {
    v.and_then(|x| x.as_i64())
}

fn build_db(suite: &Value) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("opencode.db");
    let conn = Connection::open(&db_path).unwrap();
    conn.execute_batch(
        "CREATE TABLE session_v2(
            id TEXT PRIMARY KEY, directory TEXT, cost REAL,
            tokens_input INTEGER, tokens_output INTEGER, tokens_reasoning INTEGER,
            tokens_cache_read INTEGER, tokens_cache_write INTEGER);
         CREATE TABLE session(
            id TEXT PRIMARY KEY, directory TEXT, cost REAL,
            tokens_input INTEGER, tokens_output INTEGER, tokens_reasoning INTEGER,
            tokens_cache_read INTEGER, tokens_cache_write INTEGER);
         CREATE TABLE session_message(
            id TEXT PRIMARY KEY, session_id TEXT, type TEXT, time_created INTEGER, data TEXT);
         CREATE TABLE message(
            id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, data TEXT);",
    )
    .unwrap();
    for (table, key) in [
        ("session_v2", "sessions_v2"),
        ("session", "sessions_legacy"),
    ] {
        for row in suite[key].as_array().unwrap() {
            let id = row["id"].as_str().unwrap();
            let directory = row["directory"].as_str();
            let agg = row.get("aggregate").filter(|v| !v.is_null());
            let cost = agg.and_then(|a| a.get("cost")).and_then(|v| v.as_f64());
            let ti = opt_i64(agg.and_then(|a| a.get("tokens_input")));
            let to = opt_i64(agg.and_then(|a| a.get("tokens_output")));
            let tr = opt_i64(agg.and_then(|a| a.get("tokens_reasoning")));
            let tcr = opt_i64(agg.and_then(|a| a.get("tokens_cache_read")));
            let tcw = opt_i64(agg.and_then(|a| a.get("tokens_cache_write")));
            conn.execute(
                &format!(
                    "INSERT INTO {table}(id, directory, cost, tokens_input, tokens_output,
                        tokens_reasoning, tokens_cache_read, tokens_cache_write)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"
                ),
                params![id, directory, cost, ti, to, tr, tcr, tcw],
            )
            .unwrap();
        }
    }
    for row in suite["rows"].as_array().unwrap() {
        let surface = row["surface"].as_str().unwrap();
        let id = row["id"].as_str().unwrap();
        let sid = row["session_id"].as_str().unwrap();
        let tc = row["time_created"].as_i64().unwrap_or(0);
        let data = row["data"].to_string();
        if surface == "session_message" {
            let kind = row["type"].as_str().unwrap_or("assistant");
            conn.execute(
                "INSERT INTO session_message(id, session_id, type, time_created, data)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, sid, kind, tc, data],
            )
            .unwrap();
        } else {
            conn.execute(
                "INSERT INTO message(id, session_id, time_created, data)
                 VALUES (?1, ?2, ?3, ?4)",
                params![id, sid, tc, data],
            )
            .unwrap();
        }
    }
    conn.close().unwrap();
    (dir, db_path)
}

fn close(a: f64, b: f64, label: &str) {
    assert!(
        (a - b).abs() <= 1e-6,
        "{label}: expected {b}, got {a} (diff {})",
        (a - b).abs()
    );
}

fn assert_skips(report: &cortex_core::usage::UsageReport, expected: &Value) {
    let s = &report.skips;
    let e = &expected["skips"];
    assert_eq!(s.duplicate_ids, e["duplicate_ids"].as_u64().unwrap());
    assert_eq!(
        s.duplicate_conflicts,
        e["duplicate_conflicts"].as_u64().unwrap()
    );
    assert_eq!(s.missing_tokens, e["missing_tokens"].as_u64().unwrap());
    assert_eq!(s.invalid_tokens, e["invalid_tokens"].as_u64().unwrap());
    assert_eq!(s.missing_model, e["missing_model"].as_u64().unwrap());
    assert_eq!(s.missing_cost, e["missing_cost"].as_u64().unwrap());
    assert_eq!(s.malformed_rows, 0);
}

fn assert_totals(t: &cortex_core::usage::UsageTotals, e: &Value) {
    assert_eq!(t.messages, e["messages"].as_u64().unwrap());
    assert_eq!(t.input_tokens, e["input_tokens"].as_u64().unwrap());
    assert_eq!(t.output_tokens, e["output_tokens"].as_u64().unwrap());
    assert_eq!(t.reasoning_tokens, e["reasoning_tokens"].as_u64().unwrap());
    assert_eq!(
        t.cache_read_tokens,
        e["cache_read_tokens"].as_u64().unwrap()
    );
    assert_eq!(
        t.cache_write_tokens,
        e["cache_write_tokens"].as_u64().unwrap()
    );
    assert_eq!(t.total_tokens, e["total_tokens"].as_u64().unwrap());
    close(
        t.reported_cost_usd,
        e["reported_cost_usd"].as_f64().unwrap(),
        "reported_cost_usd",
    );
    assert_eq!(
        t.reported_cost_messages,
        e["reported_cost_messages"].as_u64().unwrap()
    );
    assert_eq!(
        t.missing_cost_messages,
        e["missing_cost_messages"].as_u64().unwrap()
    );
    close(
        t.computed_cost_usd,
        e["computed_cost_usd"].as_f64().unwrap(),
        "computed_cost_usd",
    );
    assert_eq!(t.priced_messages, e["priced_messages"].as_u64().unwrap());
    assert_eq!(
        t.unpriced_messages,
        e["unpriced_messages"].as_u64().unwrap()
    );
    close(
        t.cache_hit_ratio,
        e["cache_hit_ratio"].as_f64().unwrap(),
        "cache_hit_ratio",
    );
}

fn assert_recon_delta(delta: &cortex_core::usage::UsageDelta, expected: &Value) {
    assert_eq!(
        delta.input_tokens,
        expected["input_tokens"].as_i64().unwrap()
    );
    assert_eq!(
        delta.output_tokens,
        expected["output_tokens"].as_i64().unwrap()
    );
    assert_eq!(
        delta.reasoning_tokens,
        expected["reasoning_tokens"].as_i64().unwrap()
    );
    assert_eq!(
        delta.cache_read_tokens,
        expected["cache_read_tokens"].as_i64().unwrap()
    );
    assert_eq!(
        delta.cache_write_tokens,
        expected["cache_write_tokens"].as_i64().unwrap()
    );
    assert_eq!(
        delta.total_tokens,
        expected["total_tokens"].as_i64().unwrap()
    );
    close(
        delta.cost_usd,
        expected["cost_usd"].as_f64().unwrap(),
        "reconciliation delta cost",
    );
}

#[test]
fn opencode_usage_fixture_normalizes_dedupes_prices_and_reconciles() {
    let suite = fixture_json();
    assert!(
        suite["rows"].as_array().unwrap().len() >= 30,
        "fixture must contain 30+ rows"
    );
    let (dir, db_path) = build_db(&suite);
    let prices = PriceTable::from_json_str(&suite["prices"].to_string()).unwrap();
    let before = fs::read(&db_path).unwrap();
    let report = read_opencode_usage(&db_path, None, &prices).unwrap();
    let after = fs::read(&db_path).unwrap();
    assert_eq!(before, after, "host database bytes must not change");
    let entries: Vec<String> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(
        entries,
        vec!["opencode.db".to_string()],
        "read-only open must not create -wal/-shm/sidecar files"
    );

    let expected = &suite["expected"];
    assert_eq!(report.source, "opencode-sqlite");
    let surfaces: Vec<&str> = report.surfaces.iter().map(String::as_str).collect();
    let exp_surfaces: Vec<&str> = expected["surfaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(surfaces, exp_surfaces);
    assert_eq!(
        report.totals.messages,
        expected["normalized_messages"].as_u64().unwrap()
    );
    assert_skips(&report, expected);
    assert_totals(&report.totals, &expected["totals"]);

    let expected_projects = expected["projects"].as_array().unwrap();
    assert_eq!(report.projects.len(), expected_projects.len());
    for (got, exp) in report.projects.iter().zip(expected_projects) {
        assert_eq!(got.project_dir, exp["project_dir"].as_str().unwrap());
        assert_eq!(got.sessions, exp["sessions"].as_u64().unwrap() as usize);
    }
    let expected_models = expected["models"].as_array().unwrap();
    assert_eq!(report.models.len(), expected_models.len());
    for (got, exp) in report.models.iter().zip(expected_models) {
        assert_eq!(got.provider, exp["provider"].as_str().unwrap());
        assert_eq!(got.model, exp["model"].as_str().unwrap());
        assert_eq!(got.totals.messages, exp["messages"].as_u64().unwrap());
        let exp_variants: Vec<&str> = exp["variants"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let got_variants: Vec<&str> = got.variants.iter().map(String::as_str).collect();
        assert_eq!(got_variants, exp_variants);
    }

    let er = &expected["reconciliation"];
    let r = &report.reconciliation;
    assert_eq!(
        r.sessions_with_messages,
        er["sessions_with_messages"].as_u64().unwrap()
    );
    assert_eq!(
        r.compared_sessions,
        er["compared_sessions"].as_u64().unwrap()
    );
    assert_eq!(r.matched_sessions, er["matched_sessions"].as_u64().unwrap());
    assert_eq!(
        r.mismatched_sessions,
        er["mismatched_sessions"].as_u64().unwrap()
    );
    assert_eq!(
        r.sessions_without_aggregate,
        er["sessions_without_aggregate"].as_u64().unwrap()
    );
    assert_recon_delta(&r.delta, &er["delta"]);
    assert_eq!(r.examples.len(), 1);
    assert_eq!(
        r.examples[0].session_id,
        er["example_session"].as_str().unwrap()
    );
    assert_eq!(r.examples[0].project_dir.as_deref(), Some("/work/beta"));
    assert_recon_delta(&r.examples[0].delta, &er["delta"]);
    assert!(!r.examples_truncated);

    let ec = &expected["cost_reconciliation"];
    let c = &report.cost_reconciliation;
    assert_eq!(
        c.compared_messages,
        ec["compared_messages"].as_u64().unwrap()
    );
    close(
        c.reported_cost_usd,
        ec["reported_cost_usd"].as_f64().unwrap(),
        "cost rec reported",
    );
    close(
        c.computed_cost_usd,
        ec["computed_cost_usd"].as_f64().unwrap(),
        "cost rec computed",
    );
    close(
        c.delta_usd,
        ec["delta_usd"].as_f64().unwrap(),
        "cost rec delta",
    );
    assert_eq!(
        c.priced_messages_missing_cost,
        ec["priced_messages_missing_cost"].as_u64().unwrap()
    );
    assert_eq!(
        c.unpriced_messages_with_reported_cost,
        ec["unpriced_messages_with_reported_cost"].as_u64().unwrap()
    );
    assert_eq!(report.price_table.version, 1);
    assert_eq!(report.price_table.entries, 2);
    assert!(report.note.contains("never summed"));
}

#[test]
fn opencode_usage_fixture_supports_project_filter_read_only() {
    let suite = fixture_json();
    let (_dir, db_path) = build_db(&suite);
    let prices = PriceTable::from_json_str(&suite["prices"].to_string()).unwrap();
    let expected = &suite["expected"]["filter_alpha"];
    let report = read_opencode_usage(&db_path, Some(Path::new("/work/alpha")), &prices).unwrap();
    assert_eq!(
        report.totals.messages,
        expected["normalized_messages"].as_u64().unwrap()
    );
    assert_skips(&report, expected);
    assert_totals(&report.totals, &expected["totals"]);
    assert_eq!(report.projects.len(), 1);
    assert_eq!(report.projects[0].project_dir, "/work/alpha");
    assert_eq!(report.projects[0].sessions, 2);
    assert_eq!(report.reconciliation.sessions_with_messages, 2);
    assert_eq!(report.reconciliation.compared_sessions, 1);
    assert_eq!(report.reconciliation.matched_sessions, 1);
    assert_eq!(report.reconciliation.mismatched_sessions, 0);
    assert_eq!(report.reconciliation.sessions_without_aggregate, 1);
}

#[test]
fn price_table_rejects_duplicates_and_negative_rates() {
    let duplicate = r#"{
        "version": 1,
        "entries": [
            {"provider":"p","model":"m","input_per_million":1.0,"output_per_million":2.0},
            {"provider":"p","model":"m","input_per_million":1.0,"output_per_million":2.0}
        ]
    }"#;
    assert!(PriceTable::from_json_str(duplicate).is_err());
    let negative = r#"{
        "version": 1,
        "entries": [
            {"provider":"p","model":"m","input_per_million":-1.0,"output_per_million":2.0}
        ]
    }"#;
    assert!(PriceTable::from_json_str(negative).is_err());
    let table = PriceTable::from_json_str(
        r#"{"version":1,"entries":[{"provider":"p","model":"m","input_per_million":0.0,"output_per_million":0.0}]}"#,
    )
    .unwrap();
    assert!(table.find("p", "unknown").is_none());
    assert!(table.find("p", "m").is_some());
}
