use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use cortex_core::CortexError;
use cortex_core::config::CorePaths;
use cortex_core::model::RememberInput;
use cortex_core::store::Store;
use cortex_core::task::{TaskFinishOptions, TaskStartOptions};
use serde_json::json;

struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    project_id: String,
    ws: PathBuf,
}

fn null_device() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

fn run_git_raw(ws: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .current_dir(ws)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", null_device())
        .env("GIT_CONFIG_SYSTEM", null_device())
        .env("GIT_ATTR_NOSYSTEM", "1")
        .output()
        .expect("git should be available")
}

fn git_ok(ws: &Path, args: &[&str]) -> String {
    let out = run_git_raw(ws, args);
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn init_workspace(ws: &Path) {
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::write(
        ws.join("src/lib.rs"),
        "pub fn add(a: i32, b: i32) -> i32 { a + b }\n",
    )
    .unwrap();
    fs::write(ws.join("README.md"), "# task flow fixture\n").unwrap();
    git_ok(ws, &["init", "-q"]);
    git_ok(ws, &["config", "user.name", "Cortex Test"]);
    git_ok(ws, &["config", "user.email", "cortex@example.invalid"]);
    git_ok(ws, &["config", "commit.gpgsign", "false"]);
    git_ok(ws, &["add", "-A"]);
    git_ok(ws, &["commit", "-q", "-m", "initial commit"]);
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    fs::create_dir_all(&ws).unwrap();
    init_workspace(&ws);
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let project = store.ensure_project_at(&ws).unwrap();
    Fixture {
        _dir: dir,
        store,
        project_id: project.id,
        ws,
    }
}

fn fact(title: &str, content: &str) -> RememberInput {
    RememberInput {
        kind: Some("fact".into()),
        title: title.into(),
        content: content.into(),
        ..Default::default()
    }
}

#[test]
fn task_start_reports_briefing_pack_and_preview() {
    let f = fixture();
    // One modified tracked file (dirty count = 1).
    fs::write(
        f.ws.join("src/lib.rs"),
        "pub fn add(a: i32, b: i32) -> i32 { a + b + 1 }\n",
    )
    .unwrap();
    let node = f
        .store
        .remember(
            &f.project_id,
            RememberInput {
                file_path: Some("src/lib.rs".into()),
                ..fact(
                    "Tokenizer fix in src/lib.rs",
                    "The tokenizer reads focus file src/lib.rs and counts task tokens.",
                )
            },
        )
        .unwrap()
        .node;
    let cp = f
        .store
        .create_checkpoint(&f.project_id, Some("before work"), "manual")
        .unwrap();
    let ver = f
        .store
        .record_verification(
            &f.project_id,
            Some(&cp.id),
            "cargo test",
            Some("cargo test"),
            "pass",
            None,
            None,
        )
        .unwrap()
        .verification;
    let capture = f
        .store
        .remember(
            &f.project_id,
            RememberInput {
                capture: true,
                ..fact("Pending capture", "WAITING_MARKER pending capture")
            },
        )
        .unwrap();
    assert_eq!(capture.review_state, "pending");

    let before = f.store.stats(&f.project_id).unwrap().context_packs;
    let expected_branch = git_ok(&f.ws, &["rev-parse", "--abbrev-ref", "HEAD"]);

    let preview = f
        .store
        .task_start(
            &f.project_id,
            &TaskStartOptions {
                task: "fix tokenizer in src/lib.rs".into(),
                budget_tokens: 600,
                focus_files: vec!["src/lib.rs".into()],
                done_when: vec![],
                preview: true,
            },
        )
        .unwrap();
    assert_eq!(
        preview.git_branch.as_deref(),
        Some(expected_branch.as_str())
    );
    assert_eq!(preview.git_dirty, Some(1));
    assert!(
        preview.pack_tokens_est <= 600,
        "tokens {} > budget 600",
        preview.pack_tokens_est
    );
    assert!(preview.pack_items >= 1);
    assert_eq!(
        preview.latest_checkpoint_id.as_deref(),
        Some(cp.id.as_str())
    );
    let latest = preview.latest_verification.as_deref().unwrap();
    assert!(latest.contains(&ver.id));
    assert!(latest.contains("pass"));
    assert!(latest.contains(&cp.id));
    assert_eq!(preview.pending_review, 1);
    assert!(
        preview.sections_failed.is_empty(),
        "failed: {:?}",
        preview.sections_failed
    );
    assert!(preview.text.contains(&node.id));
    assert!(preview.text.contains("Tokenizer fix"));
    assert!(preview.text.contains("src/lib.rs"));
    assert!(preview.text.contains(&cp.id));
    assert!(preview.text.contains(&ver.id));
    assert!(preview.text.contains("git: branch"));
    assert!(preview.text.contains("initial commit"));
    assert!(preview.text.contains("hint:"));
    assert_eq!(
        f.store.stats(&f.project_id).unwrap().context_packs,
        before,
        "preview must not record pack analytics"
    );

    let actual = f
        .store
        .task_start(
            &f.project_id,
            &TaskStartOptions {
                task: "fix tokenizer in src/lib.rs".into(),
                budget_tokens: 600,
                focus_files: vec!["src/lib.rs".into()],
                done_when: vec![],
                preview: false,
            },
        )
        .unwrap();
    assert_eq!(
        f.store.stats(&f.project_id).unwrap().context_packs,
        before + 1,
        "non-preview start records pack analytics"
    );
    assert_eq!(actual.pack_items, preview.pack_items);
    assert_eq!(actual.pending_review, 1);

    // Budget is clamped like context packs (0 -> default, tiny -> MIN).
    let clamped = f
        .store
        .task_start(
            &f.project_id,
            &TaskStartOptions {
                task: "fix tokenizer".into(),
                budget_tokens: 1,
                focus_files: vec![],
                done_when: vec![],
                preview: true,
            },
        )
        .unwrap();
    assert!(clamped.pack_tokens_est <= 300);
    assert!(clamped.text.contains("budget 300"));
}

#[test]
fn task_start_captures_pack_failure_but_keeps_other_sections() {
    let f = fixture();
    let cp = f
        .store
        .create_checkpoint(&f.project_id, Some("cp"), "manual")
        .unwrap();
    let focus: Vec<String> = (0..51).map(|i| format!("src/f{i}.rs")).collect();
    let report = f
        .store
        .task_start(
            &f.project_id,
            &TaskStartOptions {
                task: "working task".into(),
                budget_tokens: 600,
                focus_files: focus,
                done_when: vec![],
                preview: true,
            },
        )
        .unwrap();
    assert_eq!(report.sections_failed, vec!["context_pack".to_string()]);
    assert_eq!(report.pack_tokens_est, 0);
    assert_eq!(report.pack_items, 0);
    assert_eq!(report.latest_checkpoint_id.as_deref(), Some(cp.id.as_str()));
    assert!(report.git_branch.is_some());
    assert!(report.text.contains("context_pack:"));
    assert!(report.text.contains("latest checkpoint:"));
}

#[test]
fn task_finish_records_verification_memories_and_hygiene() {
    let f = fixture();
    let input = RememberInput {
        file_path: Some("src/lib.rs".into()),
        ..fact(
            "Finish fact",
            "TASK_FINISH_MARKER stored knowledge for the task finish flow",
        )
    };
    let report = f
        .store
        .task_finish(
            &f.project_id,
            &TaskFinishOptions {
                name: Some("cargo test".into()),
                result: Some("pass".into()),
                command: Some("cargo test".into()),
                memories: vec![input],
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(report.verification_result.as_deref(), Some("pass"));
    let vid = report.verification_id.clone().expect("verification id");
    assert_eq!(report.remembered, 1);
    assert_eq!(report.remember_pending, 0);
    assert_eq!(report.remember_failed, 0);
    assert_eq!(report.memory_ids.len(), 1);
    assert!(report.sections_failed.is_empty());
    let hygiene = report.hygiene_summary.clone().unwrap();
    assert!(hygiene.contains("Hygiene scan:"));
    assert!(report.text.contains(&vid));
    assert!(report.text.contains("cargo test"));
    assert!(report.text.contains("Finish fact"));
    assert!(report.text.contains("Hygiene scan:"));
    let hits = f
        .store
        .hybrid_search(&f.project_id, "TASK_FINISH_MARKER", None, 10)
        .unwrap();
    assert!(hits.iter().any(|h| h.node.id == report.memory_ids[0]));
    let vers = f.store.list_verifications(&f.project_id, 5).unwrap();
    assert_eq!(vers[0].id, vid);
    assert_eq!(vers[0].result, "pass");

    // capture.review=true forces pending, hides from search, and is not changed.
    f.store
        .set_setting_value("capture.review", json!(true))
        .unwrap();
    let pending_input = fact(
        "Pending finish fact",
        "PENDING_FINISH_MARKER captured without human review",
    );
    let report2 = f
        .store
        .task_finish(
            &f.project_id,
            &TaskFinishOptions {
                memories: vec![pending_input],
                skip_hygiene: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(report2.remembered, 1);
    assert_eq!(report2.remember_pending, 1);
    assert_eq!(report2.remember_failed, 0);
    assert_eq!(report2.hygiene_summary, None);
    assert_eq!(report2.verification_id, None);
    assert!(report2.verification_result.is_none());
    assert!(report2.text.contains("pending review"));
    assert!(report2.sections_failed.is_empty());
    assert!(f.store.setting_bool("capture.review"));
    let pending_id = report2.memory_ids[0].clone();
    assert_eq!(
        f.store.review_state(&f.project_id, &pending_id).unwrap(),
        "pending"
    );
    let hits = f
        .store
        .hybrid_search(&f.project_id, "PENDING_FINISH_MARKER", None, 10)
        .unwrap();
    assert!(hits.iter().all(|h| h.node.id != pending_id));
    let queue = f
        .store
        .review_queue(&f.project_id, Some("pending"), None, 20)
        .unwrap();
    assert!(queue.iter().any(|i| i.node.id == pending_id));

    // Dedupe must not promote a pending capture once the setting is off.
    f.store
        .set_setting_value("capture.review", json!(false))
        .unwrap();
    let duplicate = f
        .store
        .task_finish(
            &f.project_id,
            &TaskFinishOptions {
                memories: vec![fact(
                    "Pending finish fact",
                    "PENDING_FINISH_MARKER captured without human review",
                )],
                skip_hygiene: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(duplicate.remembered, 1);
    assert_eq!(duplicate.remember_pending, 1);
    assert_eq!(duplicate.remember_failed, 0);
    assert_eq!(duplicate.memory_ids, vec![pending_id.clone()]);
    assert_eq!(
        f.store.review_state(&f.project_id, &pending_id).unwrap(),
        "pending"
    );

    // Explicit input.capture=true also becomes pending without the setting.
    let explicit = RememberInput {
        capture: true,
        ..fact("Explicit capture", "EXPLICIT_CAPTURE_MARKER pending")
    };
    let report3 = f
        .store
        .task_finish(
            &f.project_id,
            &TaskFinishOptions {
                memories: vec![explicit],
                skip_hygiene: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(report3.remember_pending, 1);
    assert_eq!(
        f.store
            .review_state(&f.project_id, &report3.memory_ids[0])
            .unwrap(),
        "pending"
    );
}

#[test]
fn task_finish_fail_auto_rolls_back_checkpoint() {
    let f = fixture();
    let original = fs::read_to_string(f.ws.join("src/lib.rs")).unwrap();
    let cp = f
        .store
        .create_checkpoint(&f.project_id, Some("before changes"), "manual")
        .unwrap();
    fs::write(
        f.ws.join("src/lib.rs"),
        "pub fn add(a: i32, b: i32) -> i32 { a + b } // changed\n",
    )
    .unwrap();
    fs::write(f.ws.join("new_file.txt"), "created after checkpoint\n").unwrap();

    let report = f
        .store
        .task_finish(
            &f.project_id,
            &TaskFinishOptions {
                name: Some("cargo test".into()),
                result: Some("fail".into()),
                checkpoint_id: Some(cp.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(report.verification_result.as_deref(), Some("fail"));
    let vid = report.verification_id.clone().unwrap();
    assert!(
        report.sections_failed.is_empty(),
        "{:?}",
        report.sections_failed
    );
    assert!(report.text.contains("auto-rolled back"), "{}", report.text);
    assert!(report.text.contains(&cp.id));
    assert_eq!(
        fs::read_to_string(f.ws.join("src/lib.rs")).unwrap(),
        original
    );
    assert!(!f.ws.join("new_file.txt").exists());
    let vers = f.store.list_verifications(&f.project_id, 5).unwrap();
    let verification = vers.iter().find(|v| v.id == vid).unwrap();
    assert!(verification.auto_reverted);
    assert!(
        verification
            .rollback_summary
            .as_deref()
            .unwrap_or("")
            .contains("auto-rolled back")
    );

    // Fail without a checkpoint: record it, warn, leave the workspace alone.
    let changed = "pub fn add(a: i32, b: i32) -> i32 { a + b } // second\n";
    fs::write(f.ws.join("src/lib.rs"), changed).unwrap();
    let warning = f
        .store
        .task_finish(
            &f.project_id,
            &TaskFinishOptions {
                name: Some("lint".into()),
                result: Some("fail".into()),
                skip_hygiene: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(warning.verification_id.is_some());
    assert!(warning.sections_failed.is_empty());
    assert!(
        warning.text.contains("no checkpoint linked"),
        "{}",
        warning.text
    );
    assert!(warning.text.contains("not auto-rolled back"));
    assert_eq!(
        fs::read_to_string(f.ws.join("src/lib.rs")).unwrap(),
        changed
    );
}

#[test]
fn task_finish_partial_failures_continue_and_redact() {
    let f = fixture();
    let token = "ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ123456";
    let bogus = RememberInput {
        kind: Some("bogus".into()),
        title: "bad kind".into(),
        content: "ignored".into(),
        ..Default::default()
    };
    let secret_bogus = RememberInput {
        kind: Some(format!("bogus-{token}")),
        title: "bad secret kind".into(),
        content: "ignored".into(),
        ..Default::default()
    };
    let valid_secret = fact(
        "Valid secret-bearing fact",
        &format!("KEEP_ME marker {token} inside"),
    );
    let valid = fact("Valid clean fact", "PARTIAL_OK_MARKER stored cleanly");
    let report = f
        .store
        .task_finish(
            &f.project_id,
            &TaskFinishOptions {
                name: Some("bad verify".into()),
                result: Some("bogus".into()),
                memories: vec![bogus, secret_bogus, valid_secret, valid],
                skip_hygiene: false,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(report.verification_id.is_none());
    assert!(report.verification_result.is_none());
    assert_eq!(report.remembered, 2);
    assert_eq!(report.remember_failed, 2);
    assert_eq!(report.memory_ids.len(), 2);
    assert!(report.sections_failed.contains(&"verification".to_string()));
    assert!(report.sections_failed.contains(&"remember".to_string()));
    assert!(!report.sections_failed.contains(&"hygiene".to_string()));
    assert!(
        report
            .hygiene_summary
            .as_deref()
            .unwrap()
            .contains("Hygiene scan:")
    );
    assert!(report.text.contains("Hygiene scan:"));
    assert!(report.text.contains("section errors:"));
    assert!(
        !report.text.contains(token),
        "secret echoed in report: {}",
        report.text
    );
    let hits = f
        .store
        .hybrid_search(&f.project_id, "PARTIAL_OK_MARKER", None, 10)
        .unwrap();
    assert!(hits.iter().any(|h| h.node.id == report.memory_ids[1]));
    let stored = f.store.get_node(&report.memory_ids[0]).unwrap().unwrap();
    assert!(!stored.content.contains(token));
    assert!(stored.content.contains("KEEP_ME"));
    assert!(stored.content.contains("[REDACTED"));

    // A result without a name is recorded under a plain one, not refused.
    let report2 = f
        .store
        .task_finish(
            &f.project_id,
            &TaskFinishOptions {
                result: Some("pass".into()),
                memories: vec![fact("Second valid", "SECOND_VALID_MARKER")],
                ..Default::default()
            },
        )
        .unwrap();
    assert!(report2.verification_id.is_some());
    assert!(report2.sections_failed.is_empty(), "{}", report2.text);
    assert_eq!(report2.remembered, 1);
    assert!(report2.hygiene_summary.is_some());
    assert!(report2.text.contains("task check"), "{}", report2.text);
}

#[test]
fn task_operations_are_project_scoped_and_reject_unknown_projects() {
    let dir = tempfile::tempdir().unwrap();
    let ws_a = dir.path().join("a");
    let ws_b = dir.path().join("b");
    fs::create_dir_all(&ws_a).unwrap();
    fs::create_dir_all(&ws_b).unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let pa = store.ensure_project_at(&ws_a).unwrap();
    let pb = store.ensure_project_at(&ws_b).unwrap();

    store
        .remember(&pa.id, fact("Alpha only", "ALPHA_ONLY_MARKER in project a"))
        .unwrap();
    let pending = store
        .remember(
            &pa.id,
            RememberInput {
                capture: true,
                ..fact("Alpha pending", "ALPHA_PENDING_MARKER")
            },
        )
        .unwrap();
    assert_eq!(pending.review_state, "pending");
    let cp = store
        .create_checkpoint(&pa.id, Some("a cp"), "manual")
        .unwrap();
    let ver = store
        .record_verification(&pa.id, Some(&cp.id), "a-test", None, "pass", None, None)
        .unwrap()
        .verification;

    let start_b = store
        .task_start(
            &pb.id,
            &TaskStartOptions {
                task: "isolated task".into(),
                budget_tokens: 600,
                focus_files: vec![],
                done_when: vec![],
                preview: true,
            },
        )
        .unwrap();
    assert_eq!(start_b.pack_items, 0);
    assert_eq!(start_b.pending_review, 0);
    assert!(start_b.latest_checkpoint_id.is_none());
    assert!(start_b.latest_verification.is_none());
    assert!(!start_b.text.contains("ALPHA_ONLY_MARKER"));
    assert!(!start_b.text.contains(&cp.id));
    assert!(
        start_b.sections_failed.is_empty(),
        "{:?}",
        start_b.sections_failed
    );

    let finish_b = store
        .task_finish(
            &pb.id,
            &TaskFinishOptions {
                memories: vec![fact("Beta only", "BETA_ONLY_MARKER stored in b")],
                skip_hygiene: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(finish_b.remembered, 1);
    let b_id = &finish_b.memory_ids[0];
    assert!(
        store
            .hybrid_search(&pb.id, "BETA_ONLY_MARKER", None, 10)
            .unwrap()
            .iter()
            .any(|h| h.node.id == *b_id)
    );
    assert!(
        store
            .hybrid_search(&pa.id, "BETA_ONLY_MARKER", None, 10)
            .unwrap()
            .iter()
            .all(|h| h.node.id != *b_id)
    );

    let start_a = store
        .task_start(
            &pa.id,
            &TaskStartOptions {
                task: "ALPHA_ONLY_MARKER".into(),
                budget_tokens: 600,
                focus_files: vec![],
                done_when: vec![],
                preview: true,
            },
        )
        .unwrap();
    assert_eq!(start_a.pending_review, 1);
    assert!(start_a.pack_items >= 1);
    assert!(!start_a.text.contains("BETA_ONLY_MARKER"));
    assert!(!start_a.text.contains(b_id));
    assert_eq!(
        start_a.latest_checkpoint_id.as_deref(),
        Some(cp.id.as_str())
    );
    assert!(
        start_a
            .latest_verification
            .as_deref()
            .unwrap()
            .contains(&ver.id)
    );

    let start_b2 = store
        .task_start(
            &pb.id,
            &TaskStartOptions {
                task: "BETA_ONLY_MARKER".into(),
                budget_tokens: 600,
                focus_files: vec![],
                done_when: vec![],
                preview: true,
            },
        )
        .unwrap();
    assert_eq!(start_b2.pending_review, 0);
    assert!(!start_b2.text.contains("ALPHA_ONLY_MARKER"));
    assert!(start_b2.text.contains("BETA_ONLY_MARKER"));

    let unknown = "p_0000000000000000";
    let err = store
        .task_start(
            unknown,
            &TaskStartOptions {
                task: "x".into(),
                ..Default::default()
            },
        )
        .unwrap_err();
    assert!(matches!(err, CortexError::NotFound(_)));
    let err = store
        .task_finish(unknown, &TaskFinishOptions::default())
        .unwrap_err();
    assert!(matches!(err, CortexError::NotFound(_)));

    let state = store
        .task_start(
            &pa.id,
            &TaskStartOptions {
                task: "   ".into(),
                ..Default::default()
            },
        )
        .unwrap();
    // No task text: the state of the project, and no context pack.
    assert!(state.text.contains("no task text was given") && state.pack_items == 0);

    let nothing = store
        .task_finish(
            &pb.id,
            &TaskFinishOptions {
                skip_hygiene: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(nothing.text.contains("nothing to do"));
    assert!(nothing.sections_failed.is_empty());
    assert_eq!(nothing.remembered, 0);
    assert!(nothing.hygiene_summary.is_none());
}

#[test]
fn task_done_when_lines_are_stored_and_matching_check_passing_checks() {
    let f = fixture();
    let start = f
        .store
        .task_start(
            &f.project_id,
            &TaskStartOptions {
                task: "add markdown export".into(),
                budget_tokens: 600,
                focus_files: vec![],
                done_when: vec!["cargo test passes".into(), "docs updated".into()],
                preview: false,
            },
        )
        .unwrap();
    assert!(
        start.sections_failed.is_empty(),
        "{:?}",
        start.sections_failed
    );
    assert!(start.text.contains("done when: 2 line(s)"));
    let tasks: Vec<_> = f
        .store
        .all_nodes(&f.project_id)
        .unwrap()
        .into_iter()
        .filter(|n| n.kind == cortex_core::model::NodeKind::Task)
        .collect();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].meta["doneWhen"]["items"][0], "cargo test passes");
    assert!(tasks[0].meta["doneWhen"]["startedAt"].as_i64().is_some());

    let report = f
        .store
        .task_finish(
            &f.project_id,
            &TaskFinishOptions {
                name: Some("cargo test".into()),
                result: Some("pass".into()),
                skip_hygiene: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(report.acceptance.len(), 2);
    assert!(report.acceptance[0].matching_check.is_some());
    assert!(report.acceptance[1].matching_check.is_none());
    assert!(
        report.text.contains("cargo test passes: passing check"),
        "{}",
        report.text
    );
    assert!(
        report
            .text
            .contains("no passing check covers: docs updated"),
        "{}",
        report.text
    );
    let proof = report.acceptance[0].matching_check.as_deref().unwrap();
    assert!(report.text.contains(proof));

    // A new task starts after that pass: the old check must not prove it.
    f.store
        .task_start(
            &f.project_id,
            &TaskStartOptions {
                task: "manual follow-up".into(),
                budget_tokens: 400,
                focus_files: vec![],
                done_when: vec!["manual review finished".into()],
                preview: false,
            },
        )
        .unwrap();
    let unproven = f
        .store
        .task_finish(
            &f.project_id,
            &TaskFinishOptions {
                skip_hygiene: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(unproven.verification_id, None);
    assert!(unproven.acceptance[0].matching_check.is_none());
    assert!(
        unproven
            .text
            .contains("no passing check covers: manual review finished"),
        "{}",
        unproven.text
    );

    // A passing verification recorded between start and finish proves it too.
    f.store
        .task_start(
            &f.project_id,
            &TaskStartOptions {
                task: "observed pass".into(),
                budget_tokens: 400,
                focus_files: vec![],
                done_when: vec!["cargo tests pass".into()],
                preview: false,
            },
        )
        .unwrap();
    f.store
        .record_verification(
            &f.project_id,
            None,
            "cargo test",
            Some("cargo test"),
            "pass",
            Some("3 passed; 0 failed"),
            None,
        )
        .unwrap();
    let proven = f
        .store
        .task_finish(
            &f.project_id,
            &TaskFinishOptions {
                skip_hygiene: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(proven.acceptance[0].matching_check.is_some());
    assert!(
        proven.text.contains("cargo tests pass: passing check"),
        "{}",
        proven.text
    );
    // Only a finish with a passing result closes the task.
    let open = |f: &Fixture| {
        f.store
            .all_nodes(&f.project_id)
            .unwrap()
            .into_iter()
            .filter(|n| n.title == "observed pass" && n.status == "in_progress")
            .count()
    };
    assert_eq!(open(&f), 1, "no result given, so the task stays open");
    f.store
        .task_finish(
            &f.project_id,
            &TaskFinishOptions {
                name: Some("cargo test".into()),
                result: Some("pass".into()),
                skip_hygiene: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(open(&f), 0, "a pass with every line matched closes it");
}

#[test]
fn a_preview_start_stores_no_done_when_task() {
    let f = fixture();
    f.store
        .task_start(
            &f.project_id,
            &TaskStartOptions {
                task: "look only".into(),
                budget_tokens: 400,
                focus_files: vec![],
                done_when: vec!["cargo test passes".into()],
                preview: true,
            },
        )
        .unwrap();
    assert!(f.store.all_nodes(&f.project_id).unwrap().is_empty());
}

#[test]
fn task_done_when_validation_limits_count_length_and_emptiness() {
    let f = fixture();
    let start = |done_when: Vec<String>| {
        f.store.task_start(
            &f.project_id,
            &TaskStartOptions {
                task: "validate acceptance".into(),
                budget_tokens: 400,
                focus_files: vec![],
                done_when,
                preview: true,
            },
        )
    };
    let err = start(vec!["a".into(); 9]).unwrap_err();
    assert!(matches!(err, CortexError::Validation(_)), "{err}");
    let err = start(vec!["  ".into()]).unwrap_err();
    assert!(matches!(err, CortexError::Validation(_)), "{err}");
    let err = start(vec!["x".repeat(301)]).unwrap_err();
    assert!(matches!(err, CortexError::Validation(_)), "{err}");
    assert!(start(vec!["tests pass".into(), "build clean".into()]).is_ok());
}
