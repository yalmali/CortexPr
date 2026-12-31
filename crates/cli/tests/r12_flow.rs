//! R12 CLI flows: generic integrate apply/revoke, task loop, settings
//! status/doctor, doctor extensions, and the local agent-loop eval.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::{Value, json};

struct Isolated {
    _dir: tempfile::TempDir,
    home: PathBuf,
    data: PathBuf,
    repo: PathBuf,
    cli: PathBuf,
}

fn isolated() -> Isolated {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let home = root.join("home");
    let data = root.join("data");
    let repo = root.join("repo");
    for p in [&home, &data, &repo] {
        fs::create_dir_all(p).unwrap();
    }
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("src/lib.rs"), "pub fn greet() {}\n").unwrap();
    Isolated {
        _dir: dir,
        home,
        data,
        repo,
        cli: PathBuf::from(env!("CARGO_BIN_EXE_cortex")),
    }
}

fn run(iso: &Isolated, args: &[&str]) -> Output {
    Command::new(&iso.cli)
        .args(args)
        .current_dir(&iso.repo)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", &iso.home)
        .env("XDG_CONFIG_HOME", iso.home.join(".config"))
        .env("XDG_DATA_HOME", iso.home.join(".local/share"))
        .env("CORTEX_HOME", &iso.data)
        .output()
        .expect("run cortex cli")
}

fn parse_json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "invalid JSON ({e}): stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

fn ok(out: &Output, what: &str) -> Value {
    assert!(
        out.status.success(),
        "{what} failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    parse_json(out)
}

#[test]
fn cli_integrate_apply_preview_revoke_supports_all_hosts() {
    let iso = isolated();
    // Pre-seed unrelated config to verify merge preserves user content.
    fs::write(
        iso.home.join(".claude.json"),
        "{\n  \"numStartups\": 7,\n  \"mcpServers\": {\n    \"other\": { \"command\": \"other\" }\n  }\n}\n",
    )
    .unwrap();
    // Cursor reads one file per project.
    fs::create_dir_all(iso.repo.join(".cursor")).unwrap();
    fs::write(
        iso.repo.join(".cursor/mcp.json"),
        "{\n  // keep this comment\n  \"mcpServers\": { \"other\": { \"command\": \"other\" } }\n}\n",
    )
    .unwrap();
    fs::create_dir_all(iso.home.join(".codex")).unwrap();
    fs::write(
        iso.home.join(".codex/config.toml"),
        "# keep this comment\nmodel = \"test-model\"\n",
    )
    .unwrap();

    for target in ["claude-code", "cursor", "codex"] {
        // Preview shows a generic apply hint for every supported target.
        let preview_out = run(&iso, &["integrate", target]);
        assert!(
            preview_out.status.success(),
            "preview {target} failed: {}",
            String::from_utf8_lossy(&preview_out.stderr)
        );
        let preview_text = String::from_utf8_lossy(&preview_out.stdout);
        assert!(
            preview_text.contains(&format!("Apply with: cortex integrate {target} --apply")),
            "{preview_text}"
        );

        let applied = ok(
            &run(&iso, &["integrate", target, "--apply", "--json"]),
            "integrate apply",
        );
        assert_eq!(applied["applied"], true, "{applied}");
        assert_eq!(applied["target"], target, "{applied}");
        assert_eq!(applied["changed"], true, "{applied}");
        let agents_md = iso.repo.join("AGENTS.md");
        let claude_md = iso.repo.join("CLAUDE.md");
        for f in [&agents_md, &claude_md] {
            let text = fs::read_to_string(f).unwrap_or_else(|e| panic!("{f:?}: {e}"));
            assert!(text.contains("cortex:instructions:start"), "{text}");
            assert!(text.contains("do not wait to be asked"), "{text}");
        }
        let config_path = PathBuf::from(applied["configPath"].as_str().unwrap());
        assert!(config_path.is_file(), "{config_path:?} missing");
        let merged = fs::read_to_string(&config_path).unwrap();
        match target {
            "claude-code" => {
                assert!(merged.contains("\"cortex\""), "{merged}");
                assert!(merged.contains("\"other\""), "{merged}");
                assert!(merged.contains("numStartups"), "{merged}");
            }
            "cursor" => {
                assert!(merged.contains("\"cortex\""), "{merged}");
                assert!(merged.contains("\"other\""), "{merged}");
                assert!(merged.contains("keep this comment"), "{merged}");
            }
            "codex" => {
                assert!(merged.contains("mcp_servers.cortex"), "{merged}");
                assert!(merged.contains("test-model"), "{merged}");
                assert!(merged.contains("keep this comment"), "{merged}");
            }
            _ => unreachable!(),
        }
        if target == "claude-code" {
            let skill_path = PathBuf::from(applied["skillPath"].as_str().unwrap());
            assert!(skill_path.is_file(), "claude skill installed");
        }

        let revoked = ok(
            &run(&iso, &["integrate", target, "--revoke", "--json"]),
            "integrate revoke",
        );
        assert_eq!(revoked["target"], target, "{revoked}");
        assert_eq!(revoked["changed"], true, "{revoked}");
        assert!(!agents_md.exists(), "block-only AGENTS.md removed");
        assert!(!claude_md.exists(), "block-only CLAUDE.md removed");
        let after = fs::read_to_string(&config_path).unwrap();
        match target {
            "claude-code" => {
                assert!(!after.contains("\"cortex\""), "{after}");
                assert!(after.contains("\"other\""), "{after}");
                assert!(after.contains("numStartups"), "{after}");
            }
            "cursor" => {
                assert!(!after.contains("\"cortex\""), "{after}");
                assert!(after.contains("\"other\""), "{after}");
                assert!(after.contains("keep this comment"), "{after}");
            }
            "codex" => {
                assert!(!after.contains("mcp_servers.cortex"), "{after}");
                assert!(after.contains("test-model"), "{after}");
                assert!(after.contains("keep this comment"), "{after}");
            }
            _ => unreachable!(),
        }
    }

    // List output shows a per-target apply hint.
    let list_out = run(&iso, &["integrate", "list"]);
    assert!(list_out.status.success());
    let list_text = String::from_utf8_lossy(&list_out.stdout);
    for target in ["opencode", "claude-code", "cursor", "codex"] {
        assert!(
            list_text.contains(&format!("cortex integrate {target} --apply")),
            "missing list apply hint for {target}: {list_text}"
        );
    }

    // --plugin remains OpenCode-only.
    let bad = run(
        &iso,
        &["integrate", "cursor", "--apply", "--plugin", "--json"],
    );
    assert!(!bad.status.success());
    assert!(
        String::from_utf8_lossy(&bad.stderr).contains("--plugin currently supports only opencode")
    );
}

#[test]
fn cli_doctor_reports_integrations_hooks_and_health_issues() {
    let iso = isolated();
    assert!(run(&iso, &["init", "--json"]).status.success());

    let doc = ok(&run(&iso, &["doctor", "--json"]), "doctor json");
    let integrations = doc["integrations"].as_array().expect("integrations array");
    assert_eq!(integrations.len(), 4, "{doc}");
    for target in ["opencode", "claude-code", "cursor", "codex"] {
        let entry = integrations
            .iter()
            .find(|i| i["target"] == target)
            .unwrap_or_else(|| panic!("missing integration {target}: {integrations:?}"));
        assert!(entry.get("configured").is_some(), "{entry}");
        assert!(entry.get("configPath").is_some(), "{entry}");
        assert!(entry.get("skillInstalled").is_some(), "{entry}");
    }
    assert_eq!(doc["hooks"]["user"], false, "{doc}");
    assert_eq!(doc["hooks"]["project"], false, "{doc}");
    let issues = doc["healthIssues"].as_array().expect("healthIssues array");
    let codes: Vec<&str> = issues.iter().filter_map(|i| i["code"].as_str()).collect();
    assert!(codes.contains(&"no_checkpoint"), "{codes:?}");
    assert!(codes.contains(&"no_verification"), "{codes:?}");

    // Project-scoped Claude hooks are detected read-only.
    let hook_install = run(&iso, &["hook", "install", "--scope", "project", "--yes"]);
    assert!(
        hook_install.status.success(),
        "hook install failed: {}",
        String::from_utf8_lossy(&hook_install.stderr)
    );
    let doc2 = ok(&run(&iso, &["doctor", "--json"]), "doctor json after hooks");
    assert_eq!(doc2["hooks"]["project"], true, "{doc2}");
    assert_eq!(doc2["hooks"]["user"], false, "{doc2}");

    // User-scope Claude hooks are detected read-only from ~/.claude/settings.json.
    fs::create_dir_all(iso.home.join(".claude")).unwrap();
    fs::write(
        iso.home.join(".claude/settings.json"),
        json!({
            "hooks": {
                "UserPromptSubmit": [{
                    "hooks": [{ "type": "command", "command": "cortex hook user-prompt-submit" }]
                }]
            }
        })
        .to_string(),
    )
    .unwrap();
    let doc3 = ok(
        &run(&iso, &["doctor", "--json"]),
        "doctor json after user hooks",
    );
    assert_eq!(doc3["hooks"]["user"], true, "{doc3}");
    assert_eq!(doc3["hooks"]["project"], true, "{doc3}");

    // Human-readable output includes all sections.
    let text_out = run(&iso, &["doctor"]);
    assert!(text_out.status.success());
    let text = String::from_utf8_lossy(&text_out.stdout);
    assert!(text.contains("integrations"), "{text}");
    assert!(text.contains("hooks (Claude)"), "{text}");
    assert!(text.contains("health issues"), "{text}");
    assert!(text.contains("no_checkpoint"), "{text}");
}

#[test]
fn cli_task_start_finish_memory_json_and_settings_status_doctor() {
    let iso = isolated();
    assert!(run(&iso, &["init", "--json"]).status.success());

    let start = ok(
        &run(
            &iso,
            &[
                "task",
                "start",
                "fix greet in src/lib.rs",
                "--budget",
                "500",
                "--file",
                "src/lib.rs",
                "--preview",
                "--json",
            ],
        ),
        "task start json",
    );
    assert!(
        start["text"]
            .as_str()
            .unwrap()
            .contains("Cortex task start")
    );
    assert!(start["packTokensEst"].as_u64().unwrap() <= 500);
    let start_text = run(
        &iso,
        &[
            "task",
            "start",
            "fix greet in src/lib.rs",
            "--budget",
            "400",
            "--preview",
        ],
    );
    assert!(start_text.status.success());
    let shown = String::from_utf8_lossy(&start_text.stdout);
    assert!(shown.contains("Cortex task start"));
    // About four characters a token; the frame around the pack is small.
    assert!(shown.len() <= 400 * 4 + 1_200, "{} bytes", shown.len());

    let memory = json!({
        "kind": "note",
        "title": "CLI task memory",
        "content": "CLI_TASK_MEMORY pending capture"
    })
    .to_string();
    let finish = ok(
        &run(
            &iso,
            &[
                "task",
                "finish",
                "--result",
                "pass",
                "--name",
                "cli check",
                "--command",
                "true",
                "--memory",
                &memory,
                "--capture",
                "--json",
            ],
        ),
        "task finish json",
    );
    assert_eq!(finish["verificationResult"], "pass", "{finish}");
    assert_eq!(finish["remembered"], 1, "{finish}");
    assert_eq!(finish["rememberPending"], 1, "{finish}");
    assert!(
        finish["text"].as_str().unwrap().contains("pending review"),
        "{finish}"
    );
    let reviews = ok(
        &run(&iso, &["review", "list", "--state", "pending", "--json"]),
        "review list",
    );
    assert_eq!(reviews.as_array().unwrap().len(), 1, "{reviews}");

    let finish_text = run(
        &iso,
        &[
            "task",
            "finish",
            "--result",
            "pass",
            "--name",
            "cli check",
            "--skip-hygiene",
        ],
    );
    assert!(finish_text.status.success());
    assert!(String::from_utf8_lossy(&finish_text.stdout).contains("Cortex task finish"));

    // Clear --memory parse error.
    let bad_memory = run(&iso, &["task", "finish", "--memory", "{not-json", "--json"]);
    assert!(!bad_memory.status.success());
    let stderr = String::from_utf8_lossy(&bad_memory.stderr);
    assert!(stderr.contains("--memory #1"), "{stderr}");
    assert!(stderr.contains("RememberInput"), "{stderr}");

    // settings status/doctor (text + JSON) share project_health.
    let status_json = ok(
        &run(&iso, &["settings", "status", "--json"]),
        "settings status json",
    );
    for key in [
        "projectId",
        "sqliteIntegrity",
        "workspaceExists",
        "dataDirWritableEstimate",
        "nodes",
        "edges",
        "pendingReviews",
        "codeIndexedFiles",
        "codeStaleFiles",
        "issues",
    ] {
        assert!(
            status_json.get(key).is_some(),
            "missing {key}: {status_json}"
        );
    }
    assert_eq!(status_json["pendingReviews"], 1, "{status_json}");
    let status_text = run(&iso, &["settings", "status"]);
    assert!(status_text.status.success());
    let status_text = String::from_utf8_lossy(&status_text.stdout);
    assert!(status_text.contains("Cortex status"), "{status_text}");
    assert!(status_text.contains("issues:"), "{status_text}");
    let doctor_json = ok(
        &run(&iso, &["settings", "doctor", "--json"]),
        "settings doctor json",
    );
    assert!(doctor_json["latestCheckpoint"].is_null(), "{doctor_json}");
    assert!(
        doctor_json["latestVerification"]
            .as_str()
            .unwrap_or("")
            .contains("pass"),
        "{doctor_json}"
    );
    let doctor_text = run(&iso, &["settings", "doctor"]);
    assert!(doctor_text.status.success());
    let doctor_text = String::from_utf8_lossy(&doctor_text.stdout);
    assert!(
        doctor_text.contains("Cortex settings doctor"),
        "{doctor_text}"
    );
    assert!(doctor_text.contains("hint:"), "{doctor_text}");
    assert!(doctor_text.contains("pending_reviews"), "{doctor_text}");
}

#[test]
fn cli_eval_agent_loop_trials_one_is_fast_and_passes() {
    let iso = isolated();
    let report = ok(
        &run(&iso, &["eval", "--agent-loop", "--trials", "1", "--json"]),
        "eval agent-loop json",
    );
    assert_eq!(report["tasks"], 24, "{report}");
    assert_eq!(report["trials"], 1, "{report}");
    assert_eq!(report["allPassed"], true, "{report}");
    assert_eq!(report["successRate"], 1.0, "{report}");
    assert!(report["totalToolCalls"].as_u64().unwrap() > 0);
    assert!(report["legacyToolCalls"].as_u64().unwrap() > 0);
    assert!(report["toolCallReduction"].as_f64().unwrap() > 0.0);
    assert!(report["pairedDiff"]["ciLow"].is_number(), "{report}");
    assert!(report["pairedDiff"]["ciHigh"].is_number(), "{report}");
    assert!(report["note"].as_str().unwrap().contains("no host model"));

    let text_out = run(
        &iso,
        &[
            "eval",
            "--agent-loop",
            "--trials",
            "1",
            "--bootstrap-resamples",
            "200",
        ],
    );
    assert!(
        text_out.status.success(),
        "{}",
        String::from_utf8_lossy(&text_out.stderr)
    );
    let text = String::from_utf8_lossy(&text_out.stdout);
    assert!(text.contains("Cortex agent-loop eval"), "{text}");
    assert!(text.contains("allPassed=true"), "{text}");
    assert!(text.contains("toolCalls"), "{text}");
    assert!(text.contains("paired diff"), "{text}");
    assert!(text.contains("note"), "{text}");

    let bad = run(&iso, &["eval", "--agent-loop", "--trials", "0"]);
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("--trials"));
}

#[test]
fn cli_help_lists_r12_commands() {
    let iso = isolated();
    let help = run(&iso, &["--help"]);
    assert!(help.status.success());
    let text = String::from_utf8_lossy(&help.stdout);
    assert!(text.contains("task"), "{text}");
    assert!(text.contains("settings"), "{text}");
    let settings_help = run(&iso, &["settings", "--help"]);
    let settings_text = String::from_utf8_lossy(&settings_help.stdout);
    assert!(settings_text.contains("status"), "{settings_text}");
    assert!(settings_text.contains("doctor"), "{settings_text}");
}
