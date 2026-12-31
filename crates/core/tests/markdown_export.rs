use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use cortex_core::CortexError;
use cortex_core::config::CorePaths;
use cortex_core::model::RememberInput;
use cortex_core::store::Store;
use cortex_core::util::windows_component_invalid;
use serde_json::json;

struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    project_id: String,
    ws: PathBuf,
    out: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::write(ws.join("src/db.rs"), "pub fn open() {}\n").unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let project = store.ensure_project_at(&ws).unwrap();
    let out = dir.path().join("vault");
    Fixture {
        _dir: dir,
        store,
        project_id: project.id,
        ws,
        out,
    }
}

fn read_tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().to_string();
        assert!(entry.file_type().unwrap().is_file(), "{name}");
        out.insert(name, fs::read(entry.path()).unwrap());
    }
    out
}

fn text_of(tree: &BTreeMap<String, Vec<u8>>) -> String {
    tree.values()
        .map(|bytes| String::from_utf8_lossy(bytes).to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

fn find_by_id<'a>(tree: &'a BTreeMap<String, Vec<u8>>, id: &str) -> (&'a str, String) {
    for (name, bytes) in tree {
        let text = String::from_utf8_lossy(bytes);
        if text.contains(&format!("id: \"{id}\"")) {
            return (name.trim_end_matches(".md"), text.to_string());
        }
    }
    panic!("no exported file for {id}");
}

#[test]
fn markdown_export_is_deterministic_filtered_and_obsidian_readable() {
    let f = fixture();
    let fact = f
        .store
        .remember(
            &f.project_id,
            RememberInput {
                kind: Some("fact".into()),
                title: "SQLite WAL mode is on".into(),
                content: "Line one\nLine two".into(),
                file_path: Some("src/db.rs".into()),
                tags: vec!["db".into(), "sql".into()],
                ..Default::default()
            },
        )
        .unwrap()
        .node;
    let decision = f
        .store
        .remember(
            &f.project_id,
            RememberInput {
                kind: Some("decision".into()),
                title: "Use WAL".into(),
                content: "We picked WAL for concurrency.".into(),
                tags: vec!["arch".into()],
                ..Default::default()
            },
        )
        .unwrap()
        .node;
    f.store
        .link(&f.project_id, &fact.id, &decision.id, "relates_to", None)
        .unwrap();
    f.store
        .remember(
            &f.project_id,
            RememberInput {
                kind: Some("note".into()),
                title: "Secret note".into(),
                content: "SECRET_BODY_MUST_NOT_EXPORT".into(),
                tags: vec!["Secret".into()],
                ..Default::default()
            },
        )
        .unwrap();
    f.store
        .remember(
            &f.project_id,
            RememberInput {
                kind: Some("note".into()),
                title: "Pending note".into(),
                content: "PENDING_BODY_MUST_NOT_EXPORT".into(),
                capture: true,
                ..Default::default()
            },
        )
        .unwrap();
    let rejected = f
        .store
        .remember(
            &f.project_id,
            RememberInput {
                kind: Some("note".into()),
                title: "Rejected capture".into(),
                content: "REJECTED_CAPTURE_MUST_NOT_EXPORT".into(),
                capture: true,
                ..Default::default()
            },
        )
        .unwrap();
    f.store
        .review_reject(&f.project_id, &rejected.node.id, "not useful")
        .unwrap();
    f.store
        .remember(
            &f.project_id,
            RememberInput {
                kind: Some("idea".into()),
                title: "Rejected idea".into(),
                content: "REJECTED_IDEA_MUST_NOT_EXPORT".into(),
                status: Some("rejected".into()),
                ..Default::default()
            },
        )
        .unwrap();

    let report = f.store.export_markdown(&f.project_id, &f.out).unwrap();
    assert_eq!(report.written, 2);
    assert_eq!(report.skipped, 4);
    assert_eq!(report.skipped_secret, 1);
    assert_eq!(report.skipped_pending_review, 1);
    assert_eq!(report.skipped_rejected, 2);
    assert!(
        report
            .text
            .contains("skipped: 4 total (1 secret, 1 pending review, 2 rejected)")
    );

    let tree = read_tree(&f.out);
    assert_eq!(
        tree.len(),
        4,
        "2 memories + index + marker: {:?}",
        tree.keys()
    );
    assert!(tree.contains_key("index.md"));
    assert!(tree.contains_key(".cortex-export.json"));
    for name in tree.keys() {
        assert!(
            windows_component_invalid(name).is_none(),
            "unsafe Windows file name {name:?}"
        );
    }
    let all_text = text_of(&tree);
    for forbidden in [
        "SECRET_BODY_MUST_NOT_EXPORT",
        "PENDING_BODY_MUST_NOT_EXPORT",
        "REJECTED_CAPTURE_MUST_NOT_EXPORT",
        "REJECTED_IDEA_MUST_NOT_EXPORT",
    ] {
        assert!(!all_text.contains(forbidden), "leaked {forbidden}");
    }

    let (fact_stem, fact_md) = find_by_id(&tree, &fact.id);
    let (decision_stem, _) = find_by_id(&tree, &decision.id);
    for expected in [
        "kind: \"fact\"",
        "status: \"unverified\"",
        "tags: [\"db\",\"sql\"]",
        "file: \"src/db.rs\"",
        "created: ",
        "updated: ",
        "# SQLite WAL mode is on",
        "Line one\nLine two",
        &format!("relates_to: [[{decision_stem}]]"),
    ] {
        assert!(
            fact_md.contains(expected),
            "missing {expected:?} in:\n{fact_md}"
        );
    }
    let index = String::from_utf8(tree["index.md"].clone()).unwrap();
    assert!(index.contains(&format!("[[{fact_stem}]]")));
    assert!(index.contains(&format!("[[{decision_stem}]]")));
    assert!(index.contains("SQLite WAL mode is on"));

    // Same data, another new directory: every file byte-identical.
    let out2 = f.out.parent().unwrap().join("vault2");
    f.store.export_markdown(&f.project_id, &out2).unwrap();
    assert_eq!(read_tree(&f.out), read_tree(&out2));

    // A new memory, a removed memory and an unlisted user file: only files
    // named by the earlier marker are replaced or removed.
    fs::write(f.out.join("my-own-note.md"), "keep me\n").unwrap();
    f.store.delete_node(&f.project_id, &decision.id).unwrap();
    let report2 = f.store.export_markdown(&f.project_id, &f.out).unwrap();
    assert_eq!(report2.written, 1);
    let tree2 = read_tree(&f.out);
    assert!(tree2.contains_key("my-own-note.md"));
    assert!(!tree2.contains_key(&format!("{decision_stem}.md")));
    let index2 = String::from_utf8(tree2["index.md"].clone()).unwrap();
    assert!(index2.contains(&format!("[[{fact_stem}]]")));
    assert!(!index2.contains(&format!("[[{decision_stem}]]")));
}

#[test]
fn markdown_export_refuses_unsafe_or_foreign_directories() {
    let f = fixture();
    // Inside the project work tree.
    let inside = f.ws.join("export");
    let err = f.store.export_markdown(&f.project_id, &inside).unwrap_err();
    assert!(matches!(err, CortexError::Security(_)), "{err}");
    assert!(!inside.exists());

    // Non-empty directory without our marker.
    fs::create_dir_all(&f.out).unwrap();
    fs::write(f.out.join("stray.md"), "keep\n").unwrap();
    let err = f.store.export_markdown(&f.project_id, &f.out).unwrap_err();
    assert!(matches!(err, CortexError::Validation(_)), "{err}");
    assert_eq!(
        fs::read_to_string(f.out.join("stray.md")).unwrap(),
        "keep\n"
    );
    assert!(!f.out.join(".cortex-export.json").exists());

    // Existing regular file.
    let file = f.out.parent().unwrap().join("not-a-dir");
    fs::write(&file, "x").unwrap();
    let err = f.store.export_markdown(&f.project_id, &file).unwrap_err();
    assert!(matches!(err, CortexError::Validation(_)), "{err}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "x");

    // Tampered marker listing a path outside the export directory is refused
    // before anything is removed.
    let good = f.out.parent().unwrap().join("good");
    f.store.export_markdown(&f.project_id, &good).unwrap();
    let victim = f.out.parent().unwrap().join("victim.md");
    fs::write(&victim, "untouched").unwrap();
    let marker = good.join(".cortex-export.json");
    let mut parsed: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&marker).unwrap()).unwrap();
    parsed["files"] = json!(["../victim.md"]);
    fs::write(&marker, serde_json::to_vec(&parsed).unwrap()).unwrap();
    let err = f.store.export_markdown(&f.project_id, &good).unwrap_err();
    assert!(matches!(err, CortexError::Security(_)), "{err}");
    assert_eq!(fs::read_to_string(&victim).unwrap(), "untouched");
}

#[test]
fn an_export_that_stops_halfway_can_be_repeated() {
    let f = fixture();
    let remember = |title: &str| {
        f.store
            .remember(
                &f.project_id,
                RememberInput {
                    kind: Some("decision".into()),
                    title: title.into(),
                    content: format!("{title}, decided."),
                    ..Default::default()
                },
            )
            .unwrap()
            .node
            .id
    };
    let old = remember("Keep the first store");
    f.store.export_markdown(&f.project_id, &f.out).unwrap();
    let old_file = f
        .out
        .join(format!("{}.md", find_by_id(&read_tree(&f.out), &old).0));

    // The clean-up of the old file fails after the new files are written.
    f.store.delete_node(&f.project_id, &old).unwrap();
    let new = remember("Use the second store");
    fs::remove_file(&old_file).unwrap();
    fs::create_dir(&old_file).unwrap();
    assert!(f.store.export_markdown(&f.project_id, &f.out).is_err());

    fs::remove_dir(&old_file).unwrap();
    f.store.export_markdown(&f.project_id, &f.out).unwrap();
    find_by_id(&read_tree(&f.out), &new);
}

#[test]
fn a_repository_cannot_name_another_folder_as_its_work_tree() {
    let f = fixture();
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .args(args)
            .current_dir(&f.ws)
            .output()
            .unwrap();
        assert!(ok.status.success(), "{args:?}");
    };
    git(&["init", "-q"]);
    git(&["config", "core.worktree", "/"]);
    f.store.export_markdown(&f.project_id, &f.out).unwrap();
}

#[cfg(unix)]
#[test]
fn markdown_export_refuses_symlink_destination() {
    let f = fixture();
    let target = f.out.parent().unwrap().join("real-vault");
    fs::create_dir_all(&target).unwrap();
    let link = f.out.parent().unwrap().join("link-vault");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let err = f.store.export_markdown(&f.project_id, &link).unwrap_err();
    assert!(matches!(err, CortexError::Security(_)), "{err}");
    assert!(fs::read_dir(&target).unwrap().next().is_none());
}
