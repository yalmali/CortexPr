//! A checkpoint says how many copies it had to write.

use std::fs;

use cortex_core::checkpoint::new_copies_note;
use cortex_core::config::CorePaths;
use cortex_core::store::Store;

#[test]
fn only_changed_files_are_copied_again() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    fs::create_dir_all(&ws).unwrap();
    for name in ["a.txt", "b.txt", "c.txt"] {
        fs::write(ws.join(name), name.repeat(50)).unwrap();
    }
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let pid = store.ensure_project_at(&ws).unwrap().id;
    let take = || store.create_checkpoint(&pid, None, "manual").unwrap();

    let before = store.copies_on_disk();
    let first = take();
    assert_eq!(first.meta["newFiles"], 3);
    assert_eq!(
        store.copies_on_disk() - before,
        first.meta["newBytes"].as_u64().unwrap()
    );
    fs::write(ws.join("b.txt"), "changed").unwrap();
    let second = take();
    assert_eq!(
        (second.file_count, &second.meta["newFiles"]),
        (3, &1.into())
    );
    assert!(new_copies_note(&second.meta).contains("1 new"));
    assert!(new_copies_note(&take().meta).contains("there already"));
    // A checkpoint of an older version says nothing.
    assert_eq!(new_copies_note(&serde_json::json!({})), "");
}
