//! Destructive shell commands are backed up first and can be undone alone.

use std::fs;
use std::path::{Path, PathBuf};

use cortex_core::hooks::run_claude_hook;
use cortex_core::{CorePaths, Store};
use serde_json::json;

struct Env {
    _dir: tempfile::TempDir,
    store: Store,
    root: PathBuf,
    project: String,
}

fn setup() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let root = dir.path().join("proj");
    for (path, text) in [
        (".gitignore", "dist/\n.env\nnode_modules/\n"),
        ("README.md", "readme"),
        ("src/a.rs", "a"),
        ("src/b.rs", "b"),
        ("dist/app.js", "built"),
        (".env", "KEY=1"),
        ("notes/todo.txt", "untracked"),
    ] {
        write(&root, path, text);
    }
    let project = store.ensure_project_at(&root).unwrap().id;
    Env {
        _dir: dir,
        store,
        root,
        project,
    }
}

fn write(root: &Path, path: &str, text: &str) {
    let p = root.join(path);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

impl Env {
    /// The host runs `command`; `effect` stands in for the shell.
    fn run(&self, command: &str, effect: impl FnOnce(&Path)) -> String {
        self.run_as(command, "toolu_1", effect)
    }

    fn run_as(&self, command: &str, id: &str, effect: impl FnOnce(&Path)) -> String {
        let mut input = json!({"session_id": "s", "cwd": self.root, "tool_name": "Bash",
            "tool_use_id": id, "tool_input": {"command": command}});
        assert!(
            run_claude_hook(&self.store, "pre-tool-use", &input)
                .unwrap()
                .is_none(),
            "the hook must not decide about the command"
        );
        effect(&self.root);
        input["tool_response"] = json!({"stdout": "", "stderr": ""});
        run_claude_hook(&self.store, "post-tool-use", &input)
            .unwrap()
            .map(|v| v.to_string())
            .unwrap_or_default()
    }

    fn read(&self, path: &str) -> Option<String> {
        fs::read_to_string(self.root.join(path)).ok()
    }
}

#[test]
fn undo_restores_what_one_command_deleted_even_ignored_files() {
    let e = setup();
    let note = e.run("rm -rf dist notes src/a.rs .env && ls", |r| {
        fs::remove_dir_all(r.join("dist")).unwrap();
        fs::remove_dir_all(r.join("notes")).unwrap();
        fs::remove_file(r.join("src/a.rs")).unwrap();
        fs::remove_file(r.join(".env")).unwrap();
    });
    assert!(note.contains("cortex undo"), "{note}");
    // Work that came later stays.
    write(&e.root, "src/later.rs", "new");
    write(&e.root, "src/b.rs", "edited later");

    let preview = e.store.undo_command(&e.project, None, false).unwrap();
    assert!(!preview.applied);
    assert_eq!(
        preview.restored,
        [".env", "dist/app.js", "notes/todo.txt", "src/a.rs"]
    );
    assert_eq!(e.read("dist/app.js"), None);

    let done = e.store.undo_command(&e.project, None, true).unwrap();
    assert!(done.applied && done.conflicts.is_empty(), "{done:?}");
    assert_eq!(e.read("dist/app.js").as_deref(), Some("built"));
    assert_eq!(e.read(".env").as_deref(), Some("KEY=1"));
    assert_eq!(e.read("notes/todo.txt").as_deref(), Some("untracked"));
    assert_eq!(e.read("src/a.rs").as_deref(), Some("a"));
    assert_eq!(e.read("src/later.rs").as_deref(), Some("new"));
    assert_eq!(e.read("src/b.rs").as_deref(), Some("edited later"));
    // Undone once, then gone from the list.
    assert!(e.store.undo_command(&e.project, None, true).is_err());
}

#[test]
fn a_file_changed_after_the_command_is_a_conflict_and_is_kept() {
    let e = setup();
    e.run("git checkout -- .", |r| {
        write(r, "README.md", "reverted");
        write(r, "src/a.rs", "reverted a");
    });
    write(&e.root, "README.md", "rewritten by a person");
    let done = e.store.undo_command(&e.project, None, true).unwrap();
    assert_eq!(done.restored, ["src/a.rs"]);
    assert_eq!(done.conflicts.len(), 1);
    assert!(done.conflicts[0].starts_with("README.md"));
    assert_eq!(
        e.read("README.md").as_deref(),
        Some("rewritten by a person")
    );
    assert_eq!(e.read("src/a.rs").as_deref(), Some("a"));
    // What undo itself replaced can be brought back too.
    assert!(done.recovery_checkpoint_id.is_some());
}

#[test]
fn a_file_that_someone_else_edits_meanwhile_is_never_removed() {
    let e = setup();
    e.run("rm src/a.rs", |r| {
        fs::remove_file(r.join("src/a.rs")).unwrap();
        write(r, "src/b.rs", "edited by another agent");
    });
    let done = e.store.undo_command(&e.project, None, true).unwrap();
    assert!(done.removed.is_empty(), "{:?}", done.removed);
    assert_eq!(
        e.read("src/b.rs").as_deref(),
        Some("edited by another agent")
    );
}

#[test]
fn moves_and_overwrites_are_undone_and_created_files_removed() {
    let e = setup();
    e.run("mv src/a.rs src/b.rs", |r| {
        fs::rename(r.join("src/a.rs"), r.join("src/b.rs")).unwrap()
    });
    e.store.undo_command(&e.project, None, true).unwrap();
    assert_eq!(e.read("src/a.rs").as_deref(), Some("a"));
    assert_eq!(e.read("src/b.rs").as_deref(), Some("b"));

    e.run("mv src/a.rs src/c.rs", |r| {
        fs::rename(r.join("src/a.rs"), r.join("src/c.rs")).unwrap()
    });
    let done = e.store.undo_command(&e.project, None, true).unwrap();
    assert_eq!(done.removed, ["src/c.rs"]);
    assert_eq!(e.read("src/c.rs"), None);
    assert_eq!(e.read("src/a.rs").as_deref(), Some("a"));

    e.run("cat > README.md <<'EOF'\nrm -rf /\nEOF", |r| {
        write(r, "README.md", "rm -rf /\n")
    });
    e.store.undo_command(&e.project, None, true).unwrap();
    assert_eq!(e.read("README.md").as_deref(), Some("readme"));
}

#[test]
fn harmless_commands_and_commands_without_effect_leave_no_record() {
    let e = setup();
    for command in [
        "ls -la",
        "git status",
        "echo 'rm -rf src'",
        "grep -rn 'rm -rf' .",
        "git checkout -b topic",
        "cargo test > /dev/null",
        "echo hi > new.txt",
        "rm -f nothing-here",
    ] {
        assert_eq!(e.run(command, |_| ()), "", "{command}");
        assert!(
            e.store.list_undos(&e.project).unwrap().is_empty(),
            "{command}"
        );
    }
}

#[test]
fn subdirectories_globs_and_nested_shells_are_understood() {
    let e = setup();
    for (i, (command, victim)) in [
        ("cd src && rm a.rs", "src/a.rs"),
        ("rm dist/*.js", "dist/app.js"),
        ("bash -c 'rm -rf dist'", "dist/app.js"),
        ("find . -name '*.txt' -delete", "notes/todo.txt"),
        ("git clean -fdx", "dist/app.js"),
        ("ls notes | xargs rm", "notes/todo.txt"),
        ("rm -rf \"$OUT\"", "src/b.rs"),
    ]
    .into_iter()
    .enumerate()
    {
        let old = e.read(victim).unwrap();
        e.run_as(command, &format!("t{i}"), |r| {
            fs::remove_file(r.join(victim)).unwrap()
        });
        let done = e.store.undo_command(&e.project, None, true).unwrap();
        assert_eq!(done.restored, [victim], "{command}");
        assert_eq!(e.read(victim), Some(old), "{command}");
    }
}

#[test]
fn what_cannot_be_saved_is_named() {
    let e = setup();
    for i in 0..2_100 {
        write(&e.root, &format!("node_modules/p/{i}.js"), "x");
    }
    e.run("rm -rf node_modules ../elsewhere .git src/a.rs", |r| {
        fs::remove_dir_all(r.join("node_modules")).unwrap();
        fs::remove_file(r.join("src/a.rs")).unwrap();
    });
    let undo = &e.store.list_undos(&e.project).unwrap()[0];
    let missing = undo.not_saved.join("\n");
    assert!(missing.contains("node_modules"), "{missing}");
    assert!(missing.contains("../elsewhere"), "{missing}");

    // The limit is for ignored files; sources are always saved.
    for i in 0..2_100 {
        write(&e.root, &format!("gen/{i}.rs"), "x");
    }
    e.run_as("rm -rf gen", "big", |r| {
        fs::remove_dir_all(r.join("gen")).unwrap()
    });
    let undo = e.store.undo_command(&e.project, None, false).unwrap();
    assert_eq!(undo.restored.len(), 2_100);
}

#[test]
fn a_background_command_stays_open_until_it_is_undone() {
    let e = setup();
    let input = json!({"session_id": "s", "cwd": e.root, "tool_name": "Bash", "tool_use_id": "bg",
        "tool_input": {"command": "rm -rf src", "run_in_background": true}, "tool_response": {"stdout": ""}});
    run_claude_hook(&e.store, "pre-tool-use", &input).unwrap();
    run_claude_hook(&e.store, "post-tool-use", &input).unwrap();
    fs::remove_dir_all(e.root.join("src")).unwrap();
    let done = e.store.undo_command(&e.project, None, true).unwrap();
    assert_eq!(done.restored.len(), 2);
}

#[test]
fn an_interrupted_command_can_still_be_undone() {
    let e = setup();
    let input = json!({"session_id": "s", "cwd": e.root, "tool_name": "Bash",
        "tool_use_id": "x", "tool_input": {"command": "rm -rf src"}});
    run_claude_hook(&e.store, "pre-tool-use", &input).unwrap();
    fs::remove_dir_all(e.root.join("src")).unwrap();
    // No PostToolUse: the host was stopped.
    let done = e.store.undo_command(&e.project, None, true).unwrap();
    assert_eq!(done.restored, ["src/a.rs", "src/b.rs"]);
}

#[cfg(unix)]
#[test]
fn undo_never_writes_through_a_link() {
    let e = setup();
    e.run("rm -rf notes", |r| {
        fs::remove_dir_all(r.join("notes")).unwrap()
    });
    let outside = e.root.parent().unwrap().join("outside");
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, e.root.join("notes")).unwrap();
    let done = e.store.undo_command(&e.project, None, true).unwrap();
    assert!(done.restored.is_empty());
    assert!(!outside.join("todo.txt").exists());
}

#[test]
fn old_records_are_dropped_and_commands_are_stored_redacted() {
    let e = setup();
    for i in 0..25 {
        write(&e.root, "src/a.rs", "a");
        e.run_as(
            "TOKEN=sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789 rm src/a.rs",
            &format!("t{i}"),
            |r| fs::remove_file(r.join("src/a.rs")).unwrap(),
        );
    }
    let undos = e.store.list_undos(&e.project).unwrap();
    assert_eq!(undos.len(), 20);
    assert!(!undos[0].command.contains("abcdefghijkl"));
}
