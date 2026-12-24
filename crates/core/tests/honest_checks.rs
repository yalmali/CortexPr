//! "Tests passed" needs evidence: a run without tests is not a pass, and what
//! the host's hook saw outranks what the agent says.

use std::fs;

use cortex_core::hooks::run_claude_hook;
use cortex_core::{CorePaths, Store};
use serde_json::{Value, json};

fn setup() -> (tempfile::TempDir, Store, String) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let root = dir.path().join("proj");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("keep.txt"), "v1").unwrap();
    let id = store.ensure_project_at(&root).unwrap().id;
    (dir, store, id)
}

fn claim(
    store: &Store,
    project: &str,
    command: &str,
    notes: &str,
) -> cortex_core::checkpoint::Verification {
    store
        .record_verification(
            project,
            None,
            "unit tests",
            Some(command),
            "pass",
            Some(notes),
            None,
        )
        .unwrap()
        .verification
}

fn ran(dir: &tempfile::TempDir, store: &Store, command: &str, out: &str) -> Option<Value> {
    run_claude_hook(
        store,
        "post-tool-use",
        &json!({"session_id": "s1", "cwd": dir.path().join("proj"), "tool_name": "Bash",
            "tool_input": {"command": command},
            "tool_response": {"stdout": out, "stderr": "", "interrupted": false}}),
    )
    .unwrap()
}

#[test]
fn a_pass_without_any_test_is_recorded_as_no_evidence() {
    let (_d, store, p) = setup();
    for notes in [
        "0 passed",
        "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 12 filtered out",
        "collected 0 items\n\n===== no tests ran in 0.01s =====",
        "Tests: 4 skipped, 4 total",
        "testing: warning: no tests to run",
    ] {
        let v = claim(&store, &p, "cargo test", notes);
        assert_eq!(v.result, "no_evidence", "{notes}");
        assert_eq!(store.list_verifications(&p, 1).unwrap()[0].id, v.id);
        assert_eq!(
            store.list_verifications(&p, 1).unwrap()[0].result,
            "no_evidence"
        );
    }
    for notes in [
        "12 passed, 0 failed",
        "looks good",
        "Tests: 1 skipped, 9 passed, 10 total",
    ] {
        assert_eq!(
            claim(&store, &p, "cargo test", notes).result,
            "pass",
            "{notes}"
        );
    }
}

#[test]
fn no_evidence_never_rolls_the_workspace_back() {
    let (d, store, p) = setup();
    let cp = store.create_checkpoint(&p, None, "manual").unwrap();
    let file = d.path().join("proj/keep.txt");
    fs::write(&file, "v2").unwrap();
    let out = store
        .record_verification(&p, Some(&cp.id), "t", None, "pass", Some("0 passed"), None)
        .unwrap();
    assert!(out.rollback.is_none());
    assert_eq!(fs::read_to_string(&file).unwrap(), "v2");
}

#[test]
fn the_hook_records_the_real_output_of_a_check() {
    let (d, store, p) = setup();
    let quiet = ran(
        &d,
        &store,
        "cd proj && cargo test --workspace 2>&1 | tail -5",
        "test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\ntest result: ok. 4 passed; 0 failed; 1 ignored;",
    );
    assert!(quiet.is_none(), "{quiet:?}");
    let v = store.list_verifications(&p, 1).unwrap().remove(0);
    assert_eq!(v.result, "pass");
    assert!(v.name.starts_with("observed: "), "{}", v.name);
    assert!(v.notes.unwrap().contains("7 passed, 0 failed, 1 skipped"));

    // The pipe hides cargo's exit code; the output does not.
    ran(
        &d,
        &store,
        "cargo test 2>&1 | tail -5",
        "test result: FAILED. 3 passed; 2 failed; 0 ignored",
    );
    assert_eq!(store.list_verifications(&p, 1).unwrap()[0].result, "fail");

    // An empty run is told to the agent once per session, not on every run.
    let told = ran(
        &d,
        &store,
        "cargo test nosuch",
        "test result: ok. 0 passed; 0 failed; 9 filtered out",
    );
    assert!(told.unwrap().to_string().contains("no test ran"));
    assert_eq!(
        store.list_verifications(&p, 1).unwrap()[0].result,
        "no_evidence"
    );
    assert!(
        ran(
            &d,
            &store,
            "cargo test nosuch",
            "test result: ok. 0 passed; 0 failed"
        )
        .is_none()
    );

    // Not a check: nothing recorded.
    let before = store.list_verifications(&p, 50).unwrap().len();
    ran(&d, &store, "echo cargo test", "cargo test");
    ran(&d, &store, "git commit -m 'run cargo test: 3 failed'", "ok");
    assert_eq!(store.list_verifications(&p, 50).unwrap().len(), before);
}

#[test]
fn a_failed_tool_call_is_recorded_as_a_failed_check() {
    let (d, store, p) = setup();
    run_claude_hook(
        &store,
        "post-tool-use-failure",
        &json!({"session_id": "s1", "cwd": d.path().join("proj"), "tool_name": "Bash",
            "tool_input": {"command": "npm test"}, "error": "Exit code 1\nTests: 2 failed, 5 passed, 7 total"}),
    )
    .unwrap();
    assert_eq!(store.list_verifications(&p, 1).unwrap()[0].result, "fail");
}

#[test]
fn a_claim_that_contradicts_the_observed_run_is_not_a_pass() {
    let (d, store, p) = setup();
    ran(
        &d,
        &store,
        "cargo test",
        "test result: FAILED. 3 passed; 2 failed; 0 ignored",
    );
    let v = claim(&store, &p, "cargo test", "all green");
    assert_eq!(v.result, "no_evidence");
    assert!(v.notes.unwrap().contains("3 passed, 2 failed"));

    ran(
        &d,
        &store,
        "cargo test",
        "test result: ok. 5 passed; 0 failed; 0 ignored",
    );
    let v = claim(&store, &p, "cargo test", "all green");
    assert_eq!(v.result, "pass");
    assert!(v.notes.unwrap().contains("observed"));

    // Another tool's result says nothing about this one.
    ran(&d, &store, "npm test", "Tests: 2 failed, 5 passed, 7 total");
    assert_eq!(claim(&store, &p, "cargo test", "all green").result, "pass");
}

#[test]
fn checks_with_secrets_in_the_command_are_stored_redacted() {
    let (d, store, p) = setup();
    ran(
        &d,
        &store,
        "API_KEY=sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789 npm test",
        "Tests: 7 passed, 7 total",
    );
    let v = store.list_verifications(&p, 1).unwrap().remove(0);
    assert!(!format!("{v:?}").contains("abcdefghijklmnop"), "{v:?}");
}

#[test]
fn a_command_that_checks_nothing_leaves_no_evidence() {
    let (d, store, p) = setup();
    for command in [
        "cargo test --help",
        "cargo test --no-run",
        "pytest --collect-only",
        "npx vitest --version",
        "cargo test -- --list",
    ] {
        ran(&d, &store, command, "some text\n");
    }
    let seen = store.list_verifications(&p, 5).unwrap();
    assert!(seen.is_empty(), "{seen:?}");
    ran(
        &d,
        &store,
        "pytest -k nope",
        "===== 9 deselected in 0.01s =====",
    );
    assert_eq!(
        store.list_verifications(&p, 1).unwrap()[0].result,
        "no_evidence"
    );
    ran(
        &d,
        &store,
        "python manage.py test",
        "Ran 4 tests in 0.1s\n\nOK",
    );
    assert_eq!(store.list_verifications(&p, 1).unwrap()[0].result, "pass");
}
