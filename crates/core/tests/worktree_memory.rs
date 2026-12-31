//! Linked git worktrees read and write the memory of the main checkout, while
//! checkpoints stay bound to the directory they were taken in.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use cortex_core::hooks::run_claude_hook;
use cortex_core::mcp::call_tool;
use cortex_core::rolling::RollChunkInput;
use cortex_core::{CorePaths, Store};
use serde_json::{Value, json};

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    main: PathBuf,
    linked: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("app");
    let linked = dir.path().join("app-feature");
    fs::create_dir_all(&main).unwrap();
    git(&main, &["init", "-q"]);
    fs::write(main.join("auth.rs"), "fn login() {}\n").unwrap();
    git(&main, &["add", "."]);
    git(&main, &["commit", "-q", "-m", "start"]);
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            linked.to_str().unwrap(),
            "-b",
            "feature",
        ],
    );
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    store.set_setting_str("rolling.enabled", "true").unwrap();
    Fixture {
        dir,
        store,
        main,
        linked,
    }
}

fn tool(store: &Store, pid: &str, name: &str, args: Value) -> String {
    let out = call_tool(store, pid, name, Some(args));
    assert_eq!(out["isError"], false, "{out}");
    out["content"][0]["text"].as_str().unwrap().to_string()
}

fn remember(store: &Store, pid: &str, title: &str, file: &str) {
    tool(
        store,
        pid,
        "remember",
        json!({"kind": "decision", "title": title, "content": title, "file_path": file}),
    );
}

#[test]
fn a_linked_worktree_shares_the_memory_of_the_main_checkout() {
    let f = fixture();
    let linked = f.store.ensure_project_at(&f.linked).unwrap().id;
    // Written from the worktree, with an absolute path inside the worktree.
    remember(
        &f.store,
        &linked,
        "Login uses signed cookies",
        f.linked.join("auth.rs").to_str().unwrap(),
    );
    let main = f.store.ensure_project_at(&f.main).unwrap().id;
    assert_ne!(main, linked);
    for pid in [&main, &linked] {
        let hits = tool(&f.store, pid, "search", json!({"query": "signed cookies"}));
        assert!(hits.contains("Login uses signed cookies"), "{hits}");
        let pack = tool(
            &f.store,
            pid,
            "context_pack",
            json!({"task": "signed cookies"}),
        );
        assert!(pack.contains("Login uses signed cookies"), "{pack}");
        assert!(!pack.contains("STALE"), "{pack}");
    }
    let brief = run_claude_hook(
        &f.store,
        "session-start",
        &json!({"session_id": "s", "cwd": f.linked, "source": "startup"}),
    )
    .unwrap()
    .unwrap();
    assert!(brief.to_string().contains("Login uses signed cookies"));

    // Staleness follows the files of the checkout that asks.
    fs::write(f.linked.join("auth.rs"), "fn login() { new(); }\n").unwrap();
    let here = tool(
        &f.store,
        &linked,
        "context_pack",
        json!({"task": "signed cookies"}),
    );
    let there = tool(
        &f.store,
        &main,
        "context_pack",
        json!({"task": "signed cookies"}),
    );
    assert!(here.contains("STALE"), "{here}");
    assert!(!there.contains("STALE"), "{there}");
}

#[test]
fn checkpoints_stay_with_their_own_worktree() {
    let f = fixture();
    let linked = f.store.ensure_project_at(&f.linked).unwrap().id;
    let main = f.store.ensure_project_at(&f.main).unwrap().id;
    tool(&f.store, &linked, "checkpoint", json!({"action": "create"}));
    assert_eq!(f.store.list_checkpoints(&linked, 5).unwrap().len(), 1);
    assert_eq!(f.store.list_checkpoints(&main, 5).unwrap().len(), 0);
}

#[test]
fn a_worktree_that_already_has_its_own_memory_keeps_it() {
    let f = fixture();
    let linked = f.store.ensure_project_at(&f.linked).unwrap().id;
    f.store
        .remember(
            &linked,
            serde_json::from_value(
                json!({"kind": "fact", "title": "Older worktree note", "content": "kept"}),
            )
            .unwrap(),
        )
        .unwrap();
    let hits = tool(
        &f.store,
        &linked,
        "search",
        json!({"query": "older worktree note"}),
    );
    assert!(hits.contains("Older worktree note"), "{hits}");
}

#[test]
fn a_forged_git_file_does_not_open_another_projects_memory() {
    let f = fixture();
    let main = f.store.ensure_project_at(&f.main).unwrap().id;
    remember(&f.store, &main, "Private launch plan", "auth.rs");
    // An unpacked archive can carry a `.git` file; git never linked it back.
    let forged = f.dir.path().join("downloaded");
    fs::create_dir_all(&forged).unwrap();
    fs::copy(f.linked.join(".git"), forged.join(".git")).unwrap();
    let pid = f.store.ensure_project_at(&forged).unwrap().id;
    let hits = tool(
        &f.store,
        &pid,
        "search",
        json!({"query": "private launch plan"}),
    );
    assert!(!hits.contains("Private launch plan"), "{hits}");
}

#[test]
fn a_worktree_with_its_own_session_log_keeps_it() {
    let f = fixture();
    let linked = f.store.ensure_project_at(&f.linked).unwrap().id;
    f.store
        .roll_append(
            &linked,
            "main",
            &[RollChunkInput {
                kind: None,
                text: "OLDER-WORKTREE-LOG".into(),
            }],
        )
        .unwrap();
    let text = tool(&f.store, &linked, "roll", json!({"action": "list"}));
    assert!(text.contains("main"), "{text}");
}

#[test]
fn a_change_plan_in_a_worktree_shows_the_shared_memory() {
    let f = fixture();
    let main = f.store.ensure_project_at(&f.main).unwrap().id;
    remember(&f.store, &main, "Login uses signed cookies", "auth.rs");
    let linked = f.store.ensure_project_at(&f.linked).unwrap().id;
    let plan = tool(
        &f.store,
        &linked,
        "code",
        json!({"action": "plan", "file": "auth.rs"}),
    );
    assert!(plan.contains("Login uses signed cookies"), "{plan}");
}

#[test]
fn a_worktree_inside_the_main_checkout_resolves_its_own_files() {
    let f = fixture();
    let main = f.store.ensure_project_at(&f.main).unwrap().id;
    let nested = f.main.join(".claude/worktrees/x");
    git(
        &f.main,
        &["worktree", "add", "-q", nested.to_str().unwrap(), "-b", "x"],
    );
    let project = cortex_core::hooks::project_for_dir(&f.store, &nested)
        .unwrap()
        .unwrap();
    assert_eq!(project.id, main);
    assert_eq!(
        Path::new(project.root_path.as_deref().unwrap()),
        nested.canonicalize().unwrap()
    );
}

#[test]
fn a_kind_argument_does_not_split_the_shared_streams() {
    let f = fixture();
    let main = f.store.ensure_project_at(&f.main).unwrap().id;
    let linked = f.store.ensure_project_at(&f.linked).unwrap().id;
    remember(&f.store, &main, "Login uses signed cookies", "auth.rs");
    tool(
        &f.store,
        &linked,
        "roll",
        json!({"action": "append", "stream": "s", "text": "hello", "kind": "message"}),
    );
    let hits = tool(
        &f.store,
        &linked,
        "search",
        json!({"query": "signed cookies"}),
    );
    assert!(hits.contains("Login uses signed cookies"), "{hits}");
}
