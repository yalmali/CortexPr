use std::fs;

use cortex_core::config::CorePaths;
use cortex_core::diag::{self, ExportOptions};
use cortex_core::hooks::run_claude_hook;
use cortex_core::mcp::handle_rpc;
use cortex_core::model::RememberInput;
use cortex_core::savings::{LABEL_MEASURED, LABEL_OBSERVED, LABEL_POTENTIAL};
use cortex_core::store::Store;
use serde_json::{Value, json};

struct Fixture {
    _dir: tempfile::TempDir,
    paths: CorePaths,
    store: Store,
    project_id: String,
    ws: std::path::PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("my-secret-project-9f3");
    fs::create_dir_all(&ws).unwrap();
    let paths = CorePaths::new(dir.path().join("data"));
    let store = Store::open(&paths).unwrap();
    let project = store.ensure_project_at(&ws).unwrap();
    Fixture {
        _dir: dir,
        paths,
        store,
        project_id: project.id,
        ws,
    }
}

fn rpc(store: &Store, project_id: &str, msg: Value) -> Value {
    handle_rpc(store, project_id, &msg, "0.1.0").expect("json-rpc response")
}

fn call_tool(store: &Store, project_id: &str, name: &str, arguments: Value) -> Value {
    rpc(
        store,
        project_id,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
        }),
    )
}

#[test]
fn counters_aggregate_buckets_and_prune_old_rows() {
    let f = fixture();
    diag::record(&f.store, "mcp", "search", "", "ok", "", 5);
    diag::record(&f.store, "mcp", "search", "", "ok", "", 120);
    diag::record(&f.store, "mcp", "search", "", "error", "validation", 3000);

    // Re-open to verify persistence.
    let store = Store::open(&f.paths).unwrap();
    let ok_row: (i64, i64, i64, i64, i64, i64, i64) = store
        .conn()
        .query_row(
            "SELECT count, total_ms, max_ms, lt10, lt50, lt250, lt1000
             FROM diag_counters
             WHERE surface='mcp' AND name='search' AND outcome='ok'",
            [],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(ok_row, (2, 125, 120, 1, 0, 1, 0));
    let err_kind: String = store
        .conn()
        .query_row(
            "SELECT error_kind FROM diag_counters WHERE outcome='error'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(err_kind, "validation");

    // Old rows are pruned once on the next day's first write.
    store
        .conn()
        .execute(
            "INSERT INTO diag_counters(day, surface, name, action, outcome, error_kind, count, total_ms, max_ms)
             VALUES ('2000-01-01', 'mcp', 'old', '', 'ok', '', 1, 1, 1)",
            [],
        )
        .unwrap();
    store
        .conn()
        .execute(
            "UPDATE diag_meta SET value='2000-01-01' WHERE key='diag.last_prune_day'",
            [],
        )
        .unwrap();
    diag::record(&store, "mcp", "search", "", "ok", "", 1);
    let old: i64 = store
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM diag_counters WHERE name='old'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(old, 0, "expired counters should be pruned");
}

#[test]
fn bundle_aggregates_and_never_leaks_user_content() {
    let f = fixture();
    fs::create_dir_all(f.ws.join("src")).unwrap();
    fs::write(f.ws.join("src/secret_file_7z.rs"), "pub fn secret() {}\n").unwrap();
    f.store
        .remember(
            &f.project_id,
            RememberInput {
                kind: Some("fact".into()),
                title: "TOP_SECRET_TITLE_8a1".into(),
                content: "TOP_SECRET_CONTENT_4c2 in `src/secret_file_7z.rs`".into(),
                file_path: Some("src/secret_file_7z.rs".into()),
                status: Some("verified".into()),
                source_url: Some("https://example.test/secret-url-3k9".into()),
                ..Default::default()
            },
        )
        .unwrap();

    // A real MCP search (with a secret query) and a validation error.
    let _ = call_tool(
        &f.store,
        &f.project_id,
        "search",
        json!({ "query": "TOP_SECRET_QUERY_6q4" }),
    );
    let _ = call_tool(
        &f.store,
        &f.project_id,
        "search",
        json!({ "query": "qzxvbnmplokm" }),
    );
    let _ = call_tool(
        &f.store,
        &f.project_id,
        "search",
        json!({ "query": "x", "kind": "not-a-kind" }),
    );
    let _ = call_tool(
        &f.store,
        &f.project_id,
        "context_pack",
        json!({ "task": "TOP_SECRET_TASK_2m7", "preview": true }),
    );

    // Savings in all three buckets, with secret detail text that must not leak.
    f.store
        .record_savings_ex(
            Some(&f.project_id),
            "context_pack",
            1000,
            400,
            0,
            LABEL_MEASURED,
            "SECRET_DETAIL_5b3",
        )
        .unwrap();
    f.store
        .record_savings_ex(
            Some(&f.project_id),
            "skill_route",
            500,
            0,
            0,
            LABEL_POTENTIAL,
            "SECRET_DETAIL_5b3",
        )
        .unwrap();
    f.store
        .record_savings_ex(
            Some(&f.project_id),
            "host_usage",
            300,
            250,
            10,
            LABEL_OBSERVED,
            "SECRET_DETAIL_5b3",
        )
        .unwrap();

    let opts = ExportOptions {
        include_host_usage: false,
        activity_days: 30,
    };
    let bundle = diag::build_bundle(&f.store, "0.1.0", opts).unwrap();
    let text = serde_json::to_string(&bundle).unwrap();
    for secret in [
        "TOP_SECRET_TITLE_8a1",
        "TOP_SECRET_CONTENT_4c2",
        "TOP_SECRET_QUERY_6q4",
        "TOP_SECRET_TASK_2m7",
        "SECRET_DETAIL_5b3",
        "secret_file_7z",
        "my-secret-project-9f3",
        "example.test/secret-url-3k9",
        &f.ws.display().to_string(),
    ] {
        assert!(!text.contains(secret), "bundle leaked {secret}: {text}");
    }
    assert_eq!(bundle["kind"], "cortex-diagnostics");
    assert_eq!(bundle["schemaVersion"], diag::DIAG_BUNDLE_SCHEMA);
    assert_eq!(bundle["app"]["version"], "0.1.0");
    assert_eq!(bundle["app"]["schemaVersion"], 16);
    let install_id = bundle["app"]["installId"].as_str().unwrap();
    assert!(
        install_id.starts_with("i_"),
        "installId shape: {install_id}"
    );
    assert_eq!(bundle["privacy"]["localOnly"], true);
    assert_eq!(bundle["privacy"]["automatedUpload"], false);
    assert_eq!(bundle["privacy"]["containsUserContent"], false);
    assert_eq!(bundle["privacy"]["containsFilePaths"], false);
    assert_eq!(bundle["privacy"]["containsQueries"], false);
    assert_eq!(bundle["privacy"]["containsErrorMessages"], false);

    assert_eq!(bundle["dataProfile"]["projects"], 1);
    assert_eq!(bundle["dataProfile"]["nodes"]["total"], 1);
    assert_eq!(bundle["dataProfile"]["nodes"]["byKind"]["fact"], 1);
    assert_eq!(bundle["dataProfile"]["embeddings"]["total"], 1);
    assert_eq!(bundle["settings"]["skills.suggest"], true);

    assert_eq!(bundle["savings"]["measured"]["events"], 1);
    assert_eq!(bundle["savings"]["measured"]["savedTokens"], 600);
    assert_eq!(bundle["savings"]["potential"]["events"], 1);
    assert_eq!(bundle["savings"]["potential"]["savedTokens"], 500);
    assert_eq!(bundle["savings"]["observedBilled"]["events"], 1);
    assert_eq!(bundle["savings"]["observedBilled"]["netSavedTokens"], 40);
    assert_eq!(bundle["savings"]["byCategory"].as_array().unwrap().len(), 3);

    // MCP activity: search empty + search error + context_pack preview/abstain.
    let counters = bundle["activity"]["counters"].as_array().unwrap();
    assert!(counters.iter().any(|c| {
        c["surface"] == "mcp" && c["name"] == "search" && c["outcome"] == "empty" && c["count"] == 1
    }));
    assert!(counters.iter().any(|c| {
        c["surface"] == "mcp"
            && c["name"] == "search"
            && c["outcome"] == "error"
            && c["errorKind"] == "invalid_input"
    }));
    assert!(
        counters.iter().any(|c| {
            c["surface"] == "mcp" && c["name"] == "context_pack" && c["action"] == "preview"
        }),
        "expected context_pack preview counter: {counters:?}"
    );
    assert_eq!(bundle["errors"]["total"], 1);
    assert_eq!(bundle["errors"]["byKind"][0]["errorKind"], "invalid_input");

    // Stable pseudonymous id across exports; never derived from the workspace path.
    let again = diag::build_bundle(&f.store, "0.1.0", opts).unwrap();
    assert_eq!(again["app"]["installId"], bundle["app"]["installId"]);
    assert!(!install_id.contains(&f.project_id));

    // Default host usage flag is represented honestly when excluded.
    assert_eq!(bundle["hostUsage"]["available"], false);
    assert_eq!(bundle["hostUsage"]["reason"], "excluded");
}

#[test]
fn write_export_creates_private_json_file() {
    let f = fixture();
    diag::record(&f.store, "cli", "status", "", "ok", "", 3);
    let out_dir = f._dir.path().join("exports");
    let outcome = diag::write_export(
        &f.store,
        "0.1.0",
        Some(&out_dir),
        ExportOptions {
            include_host_usage: false,
            activity_days: 30,
        },
    )
    .unwrap();
    assert!(outcome.file_name.starts_with("cortex-diagnostics-"));
    assert!(outcome.file_name.ends_with(".json"));
    let path = std::path::Path::new(&outcome.path);
    assert!(path.starts_with(&out_dir));
    let bytes = fs::read(path).unwrap();
    assert_eq!(bytes.len() as u64, outcome.bytes);
    let parsed: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(parsed["kind"], "cortex-diagnostics");
    assert_eq!(outcome.counters, 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "diagnostics export must be private");
    }
    // A second export in the same second must not overwrite the first.
    let second = diag::write_export(
        &f.store,
        "0.1.0",
        Some(&out_dir),
        ExportOptions {
            include_host_usage: false,
            activity_days: 30,
        },
    )
    .unwrap();
    assert_ne!(second.path, outcome.path);
    assert!(std::path::Path::new(&second.path).exists());
}

#[test]
fn mcp_initialize_tools_and_hooks_record_categorical_activity() {
    let f = fixture();
    f.store.set_setting_str("rolling.enabled", "true").unwrap();
    let init = rpc(
        &f.store,
        &f.project_id,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "clientInfo": { "name": "Claude Code", "version": "9.9" }
            }
        }),
    );
    assert!(init.get("result").is_some());
    let day = diag::utc_day(cortex_core::util::now_ms());
    f.store.conn().execute(
        "INSERT INTO diag_counters(day, surface, name, action, outcome, error_kind, count, total_ms, max_ms)
         VALUES (?1, 'mcp', 'initialize', 'claude-code/private-client-version', 'ok', '', 2, 0, 0),
                (?1, 'private-surface', 'private-name', 'private-action', 'error', 'private-error', 2, 6, 3)",
        [&day],
    ).unwrap();
    diag::record(
        &f.store,
        "private-surface",
        "private-name",
        "private-action",
        "error",
        "private-error",
        5,
    );

    // Invalid arguments produce an error counter, not a content log.
    let _ = call_tool(&f.store, &f.project_id, "search", json!({}));
    let _ = call_tool(
        &f.store,
        &f.project_id,
        "code",
        json!({ "action": "search" }),
    );
    let _ = call_tool(
        &f.store,
        &f.project_id,
        "roll",
        json!({ "action": "secret-action-value", "stream": "default" }),
    );
    let _ = call_tool(
        &f.store,
        &f.project_id,
        "skill",
        json!({ "action": "list" }),
    );

    // Hooks: skipped prompt, unknown event error; both categorical only.
    let _ = run_claude_hook(
        &f.store,
        "user-prompt-submit",
        &json!({ "prompt": "/help", "session_id": "s1" }),
    );
    assert!(run_claude_hook(&f.store, "notification", &json!({})).is_err());
    let _ = run_claude_hook(
        &f.store,
        "session-start",
        &json!({ "cwd": f.ws.display().to_string() }),
    );

    let bundle = diag::build_bundle(
        &f.store,
        "0.1.0",
        ExportOptions {
            include_host_usage: false,
            activity_days: 30,
        },
    )
    .unwrap();
    let counters = bundle["activity"]["counters"].as_array().unwrap();
    let has = |surface: &str, name: &str, action: &str, outcome: &str| {
        counters.iter().any(|c| {
            c["surface"] == surface
                && c["name"] == name
                && c["action"] == action
                && c["outcome"] == outcome
        })
    };
    assert!(has("mcp", "initialize", "claude-code", "ok"));
    let initialize: Vec<_> = counters
        .iter()
        .filter(|row| row["name"] == "initialize")
        .collect();
    assert_eq!(initialize.len(), 1);
    assert_eq!(initialize[0]["count"], 3);
    assert!(
        counters.iter().any(|row| row["surface"] == "other"
            && row["errorKind"] == "other"
            && row["count"] == 3)
    );
    assert!(
        bundle["errors"]["byKind"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["surface"] == "other" && row["count"] == 3)
    );
    assert!(has("mcp", "search", "", "error"));
    assert!(has("mcp", "code", "search", "error"));
    assert!(has("mcp", "skill", "list", "ok"));
    // Unknown attacker-supplied action is replaced by the finite "other" label.
    assert!(has("mcp", "roll", "other", "error"));
    let text = serde_json::to_string(&bundle).unwrap();
    assert!(!text.contains("private-"));
    assert!(!text.contains("secret-action-value"));
    assert!(!text.contains(&f.ws.display().to_string()));
    assert!(has("hook", "user-prompt-submit", "skip", "none"));
    assert!(has("hook", "unknown-event", "", "error"));
    assert!(
        counters
            .iter()
            .any(|c| c["surface"] == "hook" && c["name"] == "session-start")
    );
    assert!(bundle["errors"]["total"].as_i64().unwrap() >= 4);
}
