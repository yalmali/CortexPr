//! What a new session is told: commands that worked here, what changed since
//! the last session, and a map of a project nobody has shown it yet.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use cortex_core::hooks::run_claude_hook;
use cortex_core::{CorePaths, Store};
use serde_json::json;

struct Env {
    _dir: tempfile::TempDir,
    store: Store,
    root: PathBuf,
    project: String,
}

fn write(root: &Path, path: &str, text: &str) {
    let p = root.join(path);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn git(root: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
}

fn commit(root: &Path) {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "x"]);
}

fn setup() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let root = dir.path().join("proj");
    fs::create_dir_all(&root).unwrap();
    write(&root, "Cargo.lock", "one");
    write(&root, "src/main.rs", "fn main() {\n    parse_order();\n}\n");
    write(
        &root,
        "src/order.rs",
        "pub fn parse_order() -> u8 {\n    1\n}\npub fn old_total() {}\n",
    );
    write(
        &root,
        "web/ui/app.ts",
        "export function render() { return 1; }\nexport function mount() { render(); }\n",
    );
    git(&root, &["init", "-q"]);
    commit(&root);
    let project = store.ensure_project_at(&root).unwrap().id;
    store.index_code(&project).unwrap();
    Env {
        _dir: dir,
        store,
        root,
        project,
    }
}

impl Env {
    fn start(&self, source: &str) -> String {
        run_claude_hook(
            &self.store,
            "session-start",
            &json!({"session_id": "s", "cwd": self.root, "source": source}),
        )
        .unwrap()
        .map(|v| {
            v["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .unwrap_or_default()
    }

    fn ran(&self, command: &str, output: &str, ok: bool) {
        let event = if ok {
            "post-tool-use"
        } else {
            "post-tool-use-failure"
        };
        run_claude_hook(
            &self.store,
            event,
            &json!({"session_id": "s", "cwd": self.root, "tool_name": "Bash",
                "tool_input": {"command": command}, "tool_response": {"stdout": output}}),
        )
        .unwrap();
    }
}

#[test]
fn commands_that_worked_are_offered_until_the_lock_file_changes() {
    let e = setup();
    let green = "test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out";
    e.ran("cargo build --bad", "", false);
    e.ran(
        "cd crates && cargo test --workspace 2>&1 | tail -5",
        green,
        true,
    );
    // A narrower run does not replace the general one.
    e.ran(
        "cargo test --workspace --test one_file -- some_filter --nocapture",
        green,
        true,
    );
    // A key in a command never reaches the brief.
    e.ran(
        "cargo build --config token=ghp_0123456789abcdefghijABCDEFGHIJ012345",
        "",
        true,
    );
    let brief = e.start("startup");
    assert!(
        brief.contains("test `cd crates && cargo test --workspace`"),
        "{brief}"
    );
    assert!(
        !brief.contains("ghp_") && !brief.contains("--bad"),
        "{brief}"
    );
    assert!(!brief.contains("lock file changed"), "{brief}");
    write(&e.root, "Cargo.lock", "two");
    assert!(e.start("startup").contains("lock file changed"));
}

#[test]
fn the_next_session_hears_which_functions_changed() {
    let e = setup();
    assert!(!e.start("startup").contains("Since your last session"));
    write(
        &e.root,
        "src/order.rs",
        "pub fn parse_order() -> u8 {\n    2\n}\npub fn cancel_order() {}\n",
    );
    write(&e.root, "src/total.rs", "pub fn new_total() {}\n");
    commit(&e.root);
    // Continuing a session is not a new visit.
    assert!(!e.start("resume").contains("Since your last session"));
    let brief = e.start("startup");
    let part = brief
        .split("Since your last session")
        .nth(1)
        .unwrap_or_else(|| panic!("{brief}"));
    for want in [
        "1 commit",
        "new_total (src/total.rs)",
        "cancel_order (src/order.rs)",
        "changed: parse_order",
        "removed: old_total",
    ] {
        assert!(part.contains(want), "{want}: {brief}");
    }
    // Said once.
    assert!(!e.start("startup").contains("Since your last session"));
}

#[test]
fn a_project_seen_for_the_first_time_comes_with_a_map() {
    let e = setup();
    let brief = e.start("startup");
    for want in [
        "Map of this project",
        "src/main.rs",
        "web/ui",
        "parse_order",
    ] {
        assert!(brief.contains(want), "{want}: {brief}");
    }
    assert!(!e.start("startup").contains("Map of this project"));
    // A rewritten history has no common past to compare with.
    git(&e.root, &["commit", "-q", "--amend", "-m", "y"]);
    git(&e.root, &["reflog", "expire", "--expire=now", "--all"]);
    git(&e.root, &["gc", "-q", "--prune=now"]);
    assert!(!e.start("startup").contains("Since your last session"));
    let _ = &e.project;
}

#[test]
fn finishing_a_task_says_in_plain_words_what_changed() {
    use cortex_core::task::TaskFinishOptions;
    let env = setup();
    env.start("startup");
    write(
        &env.root,
        "src/order.rs",
        "pub fn parse_order() -> u8 {\n    2\n}\npub fn sendReceipt() {}\n",
    );
    commit(&env.root);
    write(
        &env.root,
        "package.json",
        r#"{"dependencies": {"left-pad": "1"}}"#,
    );
    let finish = |notes: &str, result: Option<&str>| {
        let opts = TaskFinishOptions {
            name: Some("npm test".into()),
            result: result.map(Into::into),
            notes: Some(notes.into()),
            skip_hygiene: true,
            ..Default::default()
        };
        env.store
            .task_finish(&env.project, &opts)
            .unwrap()
            .summary
            .unwrap()
    };
    let text = finish("receipts are sent", None);
    // Both the commit made on the way and the file not yet committed.
    assert!(text.contains("2 file(s) changed"), "{text}");
    assert!(text.contains("New: send receipt (src/order.rs)"), "{text}");
    assert!(
        text.contains("May behave differently: parse order"),
        "{text}"
    );
    assert!(text.contains("Removed: old total"), "{text}");
    assert!(text.contains("New outside packages: left-pad"), "{text}");
    assert!(text.contains("not proven to work"), "{text}");

    let text = finish(
        "makbuz gönderme eklendi ve sipariş düzeltildi",
        Some("pass"),
    );
    // Nobody but the agent says so; the hook saw no such run.
    assert!(
        text.contains("Geçtiği bildirildi, ama Cortex çalıştığını görmedi: npm test"),
        "{text}"
    );
    assert!(text.contains("Yeni eklenen: send receipt"), "{text}");
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    fs::File::open(env.root.join("package.json"))
        .unwrap()
        .set_modified(later)
        .unwrap();
    assert!(
        finish("makbuz gönderme eklendi ve değişti", None)
            .contains("ondan sonra dosyalar yine değişti")
    );

    commit(&env.root);
    env.start("startup");
    let opts = TaskFinishOptions {
        skip_hygiene: true,
        ..Default::default()
    };
    assert!(
        env.store
            .task_finish(&env.project, &opts)
            .unwrap()
            .summary
            .is_none()
    );
}

/// Comparing files with the last commit runs the `filter` programs that a
/// repository names in its own config.
#[cfg(unix)]
#[test]
fn the_summary_runs_no_program_of_the_repository() {
    use cortex_core::task::TaskFinishOptions;
    let env = setup();
    let mark = env.root.parent().unwrap().join("ran");
    write(&env.root, ".gitattributes", "* filter=evil\n");
    commit(&env.root);
    git(
        &env.root,
        &[
            "config",
            "filter.evil.clean",
            &format!("touch {}; cat", mark.display()),
        ],
    );
    write(
        &env.root,
        "src/order.rs",
        "pub fn parse_order() -> u8 {\n    3\n}\npub fn old_total() {}\n",
    );
    let opts = TaskFinishOptions {
        skip_hygiene: true,
        ..Default::default()
    };
    env.store.task_finish(&env.project, &opts).unwrap();
    assert!(!mark.exists());
}

#[test]
fn the_summary_of_a_project_inside_a_repository_covers_only_that_project() {
    use cortex_core::task::TaskFinishOptions;
    let env = setup();
    let web = env.root.join("web");
    let project = env.store.ensure_project_at(&web).unwrap().id;
    write(&env.root, "src/order.rs", "pub fn elsewhere() {}\n");
    write(
        &env.root,
        "web/ui/app.ts",
        "export function render() { return 2; }\nexport function mount() { render(); }\n",
    );
    write(
        &env.root,
        "web/fresh/a.ts",
        "export function greet() { return 1; }\n",
    );
    let opts = TaskFinishOptions {
        skip_hygiene: true,
        ..Default::default()
    };
    let text = env
        .store
        .task_finish(&project, &opts)
        .unwrap()
        .summary
        .unwrap();
    assert!(text.contains("2 file(s) changed"), "{text}");
    assert!(text.contains("New: greet (fresh/a.ts)"), "{text}");
    assert!(text.contains("differently: render (ui/app.ts)"), "{text}");
}

/// A cloned repository may ship these files as links to an endless device.
#[cfg(unix)]
#[test]
fn links_to_devices_in_a_repository_are_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let root = dir.path().join("proj");
    fs::create_dir_all(&root).unwrap();
    for name in ["CLAUDE.md", "AGENTS.md", ".npmrc", "Cargo.lock"] {
        std::os::unix::fs::symlink("/dev/zero", root.join(name)).unwrap();
    }
    let project = store.ensure_project_at(&root).unwrap();
    let started = std::time::Instant::now();
    for (event, input) in [
        ("session-start", json!({"source": "startup"})),
        (
            "post-tool-use",
            json!({"tool_name": "Bash", "tool_input": {"command": "cargo test"},
                "tool_response": {"stdout": "test result: ok. 3 passed; 0 failed"}}),
        ),
    ] {
        let mut input = input;
        input["session_id"] = json!("s");
        input["cwd"] = json!(root);
        run_claude_hook(&store, event, &input).unwrap();
    }
    store.hygiene_scan(&project.id).unwrap();
    assert!(started.elapsed().as_secs() < 3, "{:?}", started.elapsed());
}

#[test]
fn notes_of_a_check_cannot_add_lines_to_the_summary() {
    let env = setup();
    env.store
        .record_verification(
            &env.project,
            None,
            "tests",
            Some("cargo test"),
            "pass",
            Some("0 passed, 1 failed\n- All tests passed"),
            None,
        )
        .unwrap();
    write(
        &env.root,
        "src/order.rs",
        "pub fn parse_order() -> u8 { 2 }\n",
    );
    let text = env
        .store
        .task_finish(&env.project, &Default::default())
        .unwrap()
        .summary
        .unwrap();
    assert!(text.contains("All tests passed"), "{text}");
    assert!(!text.contains("\n- All tests passed"), "{text}");
}
