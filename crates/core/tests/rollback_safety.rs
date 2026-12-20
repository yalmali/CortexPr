//! Rollback only deletes files that really appeared after the checkpoint, and
//! never runs on roots that are far too broad (filesystem root, home folder).

use std::fs;
use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use cortex_core::checkpoint::ensure_safe_workspace_root;
use cortex_core::config::{CorePaths, home_dir};
use cortex_core::store::Store;

fn setup() -> (tempfile::TempDir, Store, String, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let project = store.ensure_project_at(&ws).unwrap();
    (dir, store, project.id, ws)
}

#[test]
fn filesystem_root_and_home_are_refused() {
    let root = if cfg!(windows) {
        Path::new("C:\\")
    } else {
        Path::new("/")
    };
    assert!(ensure_safe_workspace_root(root).is_err());
    let home = home_dir();
    if home.is_dir() {
        assert!(
            ensure_safe_workspace_root(&home).is_err(),
            "home must be refused"
        );
    }
    let dir = tempfile::tempdir().unwrap();
    assert!(ensure_safe_workspace_root(dir.path()).is_ok());
}

#[test]
fn file_that_existed_before_checkpoint_is_never_deleted() {
    let (_dir, store, pid, ws) = setup();
    // notes.txt exists but is git-ignored, so the checkpoint does not capture it.
    fs::write(ws.join(".gitignore"), "notes.txt\n").unwrap();
    fs::write(ws.join("notes.txt"), "my private notes").unwrap();
    fs::write(ws.join("main.rs"), "fn main() {}\n").unwrap();
    // Make the pre-existing files clearly older than the checkpoint.
    sleep(Duration::from_millis(2_300));
    let cp = store
        .create_checkpoint(&pid, Some("before"), "manual")
        .unwrap();

    // The user un-ignores notes.txt; the agent creates a genuinely new file.
    fs::write(ws.join(".gitignore"), "").unwrap();
    fs::write(ws.join("scratch.rs"), "// agent output\n").unwrap();

    let preview = store.preview_rollback(&pid, &cp.id).unwrap();
    assert_eq!(preview.would_remove, vec!["scratch.rs".to_string()]);
    assert!(preview.would_restore.contains(&".gitignore".to_string()));
    assert!(preview.retained.iter().any(|r| r.starts_with("notes.txt")));
    // Preview changes nothing.
    assert!(ws.join("scratch.rs").exists());

    let out = store.rollback_checkpoint(&pid, &cp.id, true).unwrap();
    assert_eq!(out.removed_created_paths, vec!["scratch.rs".to_string()]);
    assert!(!ws.join("scratch.rs").exists());
    assert_eq!(
        fs::read_to_string(ws.join("notes.txt")).unwrap(),
        "my private notes"
    );
}

#[test]
fn unignored_old_file_is_retained_even_when_gitignore_is_untouched() {
    let (_dir, store, pid, ws) = setup();
    fs::create_dir_all(ws.join("local")).unwrap();
    fs::write(ws.join("local/.gitignore"), "*\n").unwrap();
    fs::write(ws.join("local/data.csv"), "a,b\n").unwrap();
    sleep(Duration::from_millis(2_300));
    let cp = store
        .create_checkpoint(&pid, Some("before"), "manual")
        .unwrap();
    // The nested ignore file is deleted after the checkpoint; data.csv now
    // looks "new" but has existed all along.
    fs::remove_file(ws.join("local/.gitignore")).unwrap();
    fs::write(ws.join("agent.txt"), "new").unwrap();
    let out = store.rollback_checkpoint(&pid, &cp.id, true).unwrap();
    assert!(
        ws.join("local/data.csv").exists(),
        "pre-existing file was deleted"
    );
    assert!(!ws.join("agent.txt").exists());
    assert!(
        out.warnings.iter().any(|w| w.starts_with("local/data.csv")),
        "{:?}",
        out.warnings
    );
}
