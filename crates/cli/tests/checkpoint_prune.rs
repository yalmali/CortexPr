use std::{fs, process::Command};

use cortex_core::{config::CorePaths, store::Store};
use serde_json::Value;

fn run(data: &std::path::Path, workspace: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_cortex"))
        .arg("--data-dir")
        .arg(data)
        .arg("--project-dir")
        .arg(workspace)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn checkpoint_prune_previews_by_default_and_applies_with_yes() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    fs::create_dir_all(&workspace).unwrap();
    fs::write(workspace.join("task.txt"), "v1").unwrap();
    let paths = CorePaths::new(dir.path().join("data"));
    let store = Store::open(&paths).unwrap();
    let project = store.ensure_project_at(&workspace).unwrap();
    store
        .create_checkpoint(&project.id, Some("one"), "manual")
        .unwrap();
    fs::write(workspace.join("task.txt"), "v2").unwrap();
    store
        .create_checkpoint(&project.id, Some("two"), "manual")
        .unwrap();
    fs::write(workspace.join("task.txt"), "v3").unwrap();
    let newest = store
        .create_checkpoint(&project.id, Some("three"), "manual")
        .unwrap();

    let preview = run(
        &paths.root,
        &workspace,
        &["checkpoint", "prune", "--keep", "1", "--json"],
    );
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let report: Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(report["applied"], false);
    assert_eq!(report["checkpoints"].as_array().unwrap().len(), 2);
    assert_eq!(store.list_checkpoints(&project.id, 10).unwrap().len(), 3);

    let applied = run(
        &paths.root,
        &workspace,
        &["checkpoint", "prune", "--keep", "1", "--yes", "--json"],
    );
    assert!(
        applied.status.success(),
        "{}",
        String::from_utf8_lossy(&applied.stderr)
    );
    let report: Value = serde_json::from_slice(&applied.stdout).unwrap();
    assert_eq!(report["applied"], true);
    assert_eq!(report["checkpoints"].as_array().unwrap().len(), 2);
    let left = store.list_checkpoints(&project.id, 10).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].id, newest.id);

    let invalid = run(&paths.root, &workspace, &["checkpoint", "prune"]);
    assert!(!invalid.status.success());
    assert!(
        String::from_utf8_lossy(&invalid.stderr).contains("--keep"),
        "{}",
        String::from_utf8_lossy(&invalid.stderr)
    );
}
