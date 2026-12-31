//! Pruning old checkpoints keeps the newest one, referenced checkpoints and
//! all blobs still used by remaining checkpoints or undo records.

use std::fs;
use std::path::PathBuf;

use cortex_core::hooks::run_claude_hook;
use cortex_core::{CorePaths, Store};
use serde_json::json;

struct Env {
    dir: tempfile::TempDir,
    store: Store,
    project: String,
    root: PathBuf,
}

fn setup(files: &[(&str, &str)]) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("proj");
    fs::create_dir_all(&root).unwrap();
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let project = store.ensure_project_at(&root).unwrap().id;
    Env {
        dir,
        store,
        project,
        root,
    }
}

fn hash_of(store: &Store, checkpoint_id: &str, rel: &str) -> String {
    store
        .conn()
        .query_row(
            "SELECT blob_hash FROM checkpoint_files WHERE checkpoint_id = ?1 AND rel_path = ?2",
            rusqlite::params![checkpoint_id, rel],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn prune_previews_then_deletes_old_checkpoints_and_only_unused_blobs() {
    let e = setup(&[("a.txt", "v1")]);
    let cp1 = e
        .store
        .create_checkpoint(&e.project, Some("one"), "manual")
        .unwrap();
    fs::write(e.root.join("a.txt"), "v2").unwrap();
    let cp2 = e
        .store
        .create_checkpoint(&e.project, Some("two"), "manual")
        .unwrap();
    fs::write(e.root.join("a.txt"), "v1").unwrap();
    let cp3 = e
        .store
        .create_checkpoint(&e.project, Some("three"), "manual")
        .unwrap();
    fs::write(e.root.join("a.txt"), "v3").unwrap();
    let cp4 = e
        .store
        .create_checkpoint(&e.project, Some("four"), "manual")
        .unwrap();
    let blob_v1 = hash_of(&e.store, &cp1.id, "a.txt");
    let blob_v2 = hash_of(&e.store, &cp2.id, "a.txt");
    let blob_v1_path = e.store.paths().blobs_dir.join(format!("{blob_v1}.zst"));
    let blob_v2_path = e.store.paths().blobs_dir.join(format!("{blob_v2}.zst"));
    assert!(blob_v1_path.exists() && blob_v2_path.exists());

    let preview = e
        .store
        .prune_checkpoints(&e.project, Some(2), None, false)
        .unwrap();
    assert!(!preview.applied);
    let ids: Vec<&str> = preview.checkpoints.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, vec![cp2.id.as_str(), cp1.id.as_str()]);
    assert_eq!(preview.blob_count, 1);
    assert!(blob_v2_path.exists());
    assert_eq!(e.store.list_checkpoints(&e.project, 10).unwrap().len(), 4);

    let applied = e
        .store
        .prune_checkpoints(&e.project, Some(2), None, true)
        .unwrap();
    assert!(applied.applied);
    assert_eq!(applied.checkpoints.len(), 2);
    assert_eq!(applied.blob_count, 1);
    let left: Vec<String> = e
        .store
        .list_checkpoints(&e.project, 10)
        .unwrap()
        .into_iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(left, vec![cp4.id.clone(), cp3.id.clone()]);
    assert!(!blob_v2_path.exists());
    assert!(
        blob_v1_path.exists(),
        "blob shared with kept checkpoint stays"
    );
    fs::write(e.root.join("a.txt"), "changed").unwrap();
    e.store
        .rollback_checkpoint(&e.project, &cp3.id, true)
        .unwrap();
    assert_eq!(fs::read_to_string(e.root.join("a.txt")).unwrap(), "v1");
}

#[test]
fn prune_never_deletes_the_newest_checkpoint() {
    let e = setup(&[("a.txt", "v1")]);
    let cp1 = e
        .store
        .create_checkpoint(&e.project, Some("one"), "manual")
        .unwrap();
    fs::write(e.root.join("a.txt"), "v2").unwrap();
    let cp2 = e
        .store
        .create_checkpoint(&e.project, Some("two"), "manual")
        .unwrap();
    fs::write(e.root.join("a.txt"), "v3").unwrap();
    let cp3 = e
        .store
        .create_checkpoint(&e.project, Some("three"), "manual")
        .unwrap();
    let preview = e
        .store
        .prune_checkpoints(&e.project, None, Some(0), false)
        .unwrap();
    assert_eq!(preview.checkpoints.len(), 2);
    assert!(preview.checkpoints.iter().all(|c| c.id != cp3.id));
    assert!(
        e.store
            .prune_checkpoints(&e.project, None, None, false)
            .is_err()
    );
    assert!(
        e.store
            .prune_checkpoints(&e.project, Some(0), None, false)
            .is_err()
    );
    let applied = e
        .store
        .prune_checkpoints(&e.project, None, Some(0), true)
        .unwrap();
    assert_eq!(applied.checkpoints.len(), 2);
    let left = e.store.list_checkpoints(&e.project, 10).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].id, cp3.id);
    assert!(e.store.get_checkpoint(&e.project, &cp1.id).is_err());
    assert!(e.store.get_checkpoint(&e.project, &cp2.id).is_err());
    let _ = e.dir;
}

#[test]
fn prune_keeps_checkpoints_referenced_by_a_verification() {
    let e = setup(&[("a.txt", "v1")]);
    let cp1 = e
        .store
        .create_checkpoint(&e.project, Some("one"), "manual")
        .unwrap();
    fs::write(e.root.join("a.txt"), "v2").unwrap();
    let cp2 = e
        .store
        .create_checkpoint(&e.project, Some("two"), "manual")
        .unwrap();
    e.store
        .record_verification(
            &e.project,
            Some(&cp1.id),
            "check",
            None,
            "pass",
            None,
            Some(false),
        )
        .unwrap();
    let report = e
        .store
        .prune_checkpoints(&e.project, Some(1), None, true)
        .unwrap();
    assert!(report.checkpoints.is_empty(), "{report:?}");
    assert!(e.store.get_checkpoint(&e.project, &cp1.id).is_ok());
    assert!(e.store.get_checkpoint(&e.project, &cp2.id).is_ok());
}

#[test]
fn prune_keeps_a_conflicted_undo_checkpoint_and_its_blobs() {
    let e = setup(&[("a.rs", "a"), ("b.rs", "b")]);
    let cp1 = e
        .store
        .create_checkpoint(&e.project, Some("old"), "manual")
        .unwrap();
    let old_b_blob = hash_of(&e.store, &cp1.id, "b.rs");
    let old_b_path = e.store.paths().blobs_dir.join(format!("{old_b_blob}.zst"));
    let input = json!({
        "session_id": "s", "cwd": e.root, "tool_name": "Bash",
        "tool_use_id": "t", "tool_input": {"command": "rm a.rs b.rs"}
    });
    run_claude_hook(&e.store, "pre-tool-use", &input).unwrap();
    fs::remove_file(e.root.join("a.rs")).unwrap();
    fs::remove_file(e.root.join("b.rs")).unwrap();
    let mut with_response = input.clone();
    with_response["tool_response"] = json!({"stdout": "", "stderr": ""});
    run_claude_hook(&e.store, "post-tool-use", &with_response).unwrap();
    fs::write(e.root.join("b.rs"), "conflict").unwrap();
    let first = e.store.undo_command(&e.project, None, true).unwrap();
    assert_eq!(first.conflicts.len(), 1, "{first:?}");
    let recovery_id = first.recovery_checkpoint_id.clone().unwrap();
    fs::write(e.root.join("a.rs"), "later").unwrap();
    let last = e
        .store
        .create_checkpoint(&e.project, Some("last"), "manual")
        .unwrap();
    let report = e
        .store
        .prune_checkpoints(&e.project, Some(1), None, true)
        .unwrap();
    assert!(
        report.checkpoints.iter().all(|c| c.id != recovery_id),
        "{report:?}"
    );
    assert!(e.store.get_checkpoint(&e.project, &recovery_id).is_ok());
    assert!(e.store.get_checkpoint(&e.project, &last.id).is_ok());
    assert!(old_b_path.exists(), "undo record still needs this blob");
    fs::remove_file(e.root.join("b.rs")).unwrap();
    let second = e.store.undo_command(&e.project, None, true).unwrap();
    assert_eq!(second.restored, ["b.rs"], "{second:?}");
    assert_eq!(fs::read_to_string(e.root.join("b.rs")).unwrap(), "b");
    let _ = e.dir;
}

/// A stored blob is reused, so a cleanup in another program must not delete
/// one that a checkpoint being written right now relies on.
#[test]
fn a_cleanup_never_takes_a_blob_from_a_checkpoint_being_written() {
    let e = setup(&[("a.txt", "0")]);
    let paths = CorePaths::new(e.dir.path().join("data"));
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| {
            let other = Store::open(&paths).unwrap();
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                other
                    .prune_checkpoints(&e.project, Some(1), None, true)
                    .unwrap();
            }
        });
        // The same few contents come back, so blobs are reused all the time.
        for i in 0..150 {
            fs::write(e.root.join("a.txt"), (i % 3).to_string()).unwrap();
            let made = e.store.create_checkpoint(&e.project, None, "manual");
            let blob = made.map(|cp| {
                let hash = hash_of(&e.store, &cp.id, "a.txt");
                e.store.paths().blobs_dir.join(format!("{hash}.zst"))
            });
            if !blob.as_ref().is_ok_and(|b| b.exists()) {
                done.store(true, std::sync::atomic::Ordering::Relaxed);
                panic!("round {i}: {blob:?}");
            }
        }
        done.store(true, std::sync::atomic::Ordering::Relaxed);
    });
}

#[test]
fn an_unreadable_undo_record_stops_the_cleanup() {
    let e = setup(&[("a.txt", "v1")]);
    for text in ["v2", "v3"] {
        e.store
            .create_checkpoint(&e.project, None, "manual")
            .unwrap();
        fs::write(e.root.join("a.txt"), text).unwrap();
    }
    let dir = e.store.paths().root.join("undo").join(&e.project);
    fs::create_dir_all(&dir).unwrap();
    // A file left by an interrupted write is no record.
    fs::write(dir.join(".cortex-tmp-w1"), "{").unwrap();
    let preview = |apply| e.store.prune_checkpoints(&e.project, Some(1), None, apply);
    assert_eq!(preview(false).unwrap().checkpoints.len(), 1);
    fs::write(dir.join("broken.json"), "{").unwrap();
    let error = preview(true).unwrap_err().to_string();
    assert!(error.contains("broken.json"), "{error}");
    assert_eq!(e.store.list_checkpoints(&e.project, 10).unwrap().len(), 2);
}
