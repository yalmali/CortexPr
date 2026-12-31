//! What `cortex export` wrote, and notes of other programs, come back in as
//! memories that wait for review.

use std::fs;

use cortex_core::model::RememberInput;
use cortex_core::{CorePaths, Store};

fn saved(kind: &str, title: &str, content: &str) -> RememberInput {
    RememberInput {
        kind: Some(kind.into()),
        title: title.into(),
        content: content.into(),
        ..Default::default()
    }
}

#[test]
fn an_export_comes_back_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let project = |name: &str| {
        let root = dir.path().join(name);
        fs::create_dir_all(&root).unwrap();
        store.ensure_project_at(&root).unwrap().id
    };
    let (old, new) = (project("old"), project("new"));
    let mut first = saved(
        "decision",
        "Keep \"SQLite\": one file",
        "One file.\n\n## Why\nSimple.",
    );
    first.tags = vec!["store".into()];
    let first = store.remember(&old, first).unwrap().node;
    let second = saved("note", "Backups", "Every night.");
    let second = store.remember(&old, second).unwrap().node;
    store
        .link(&old, &first.id, &second.id, "relates_to", None)
        .unwrap();
    let out = dir.path().join("out");
    store.export_markdown(&old, &out).unwrap();

    let seen = store.import_notes(&new, &out, false, false).unwrap();
    assert_eq!((seen.new.len(), seen.known, seen.applied), (2, 0, false));
    assert!(store.all_nodes(&new).unwrap().is_empty());

    let done = store.import_notes(&new, &out, true, true).unwrap();
    assert_eq!((done.new.len(), done.links), (2, 1), "{done:?}");
    let nodes = store.all_nodes(&new).unwrap();
    let node = nodes
        .iter()
        .find(|n| n.kind.as_str() == "decision")
        .unwrap();
    assert_eq!(
        (&node.title, &node.content, &node.tags, &node.status),
        (&first.title, &first.content, &first.tags, &first.status)
    );
    let again = store.import_notes(&new, &out, true, true).unwrap();
    assert_eq!((again.new.len(), again.known), (0, 2), "{again:?}");
}

#[test]
fn notes_of_other_programs_wait_for_review() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let root = dir.path().join("proj");
    fs::create_dir_all(&root).unwrap();
    let project = store.ensure_project_at(&root).unwrap().id;
    let notes = dir.path().join("vault");
    fs::create_dir_all(notes.join("sub")).unwrap();
    fs::create_dir_all(notes.join(".obsidian")).unwrap();
    let write = |name: &str, text: &str| fs::write(notes.join(name), text).unwrap();
    write(
        "sub/port-choice.md",
        "---\r\ntags:\r\n  - net\r\n  - \"#server\"\r\nkind: fact\r\nstatus: verified\r\n---\r\nThe port is 47615.\r\n\r\n## Related\r\n\r\nSee the plan.\r\n",
    );
    write("plain.md", "# A title\n\nSome text.\n");
    write("empty.md", "# Only a title\n");
    write("long.md", &"word ".repeat(10_000));
    write(".obsidian/hidden.md", "hidden");
    write("picture.txt", "no note");

    let done = store.import_notes(&project, &notes, false, true).unwrap();
    assert_eq!(done.new, ["A title", "port choice"]);
    let left_out: Vec<&str> = done.skipped.iter().map(|(f, _)| f.as_str()).collect();
    assert_eq!(left_out, ["empty.md", "long.md"]);
    let waiting = store
        .review_queue(&project, Some("pending"), None, 10)
        .unwrap();
    assert_eq!(waiting.len(), 2);
    let port = waiting.iter().find(|i| i.node.title == "port choice");
    let port = &port.unwrap().node;
    // Nobody showed the evidence here.
    assert_eq!(
        (port.kind.as_str(), port.status.as_str()),
        ("fact", "unverified")
    );
    assert_eq!(port.tags, ["net", "server"]);
    assert!(port.content.ends_with("See the plan."), "{}", port.content);
    assert!(
        store
            .import_notes(&project, &notes.join("picture.txt"), false, true)
            .is_err()
    );
}
