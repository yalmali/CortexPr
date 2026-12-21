use std::{fs, process::Command};

use cortex_core::{config::CorePaths, store::Store};
use serde_json::Value;

#[test]
fn sqlite_backup_requires_checkpoint_blobs_for_a_successful_rollback() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let file = workspace.join("task.txt");
    fs::write(&file, "original").unwrap();
    let paths = CorePaths::new(dir.path().join("live-fixture"));
    let store = Store::open(&paths).unwrap();
    let project = store.ensure_project_at(&workspace).unwrap();
    let checkpoint = store
        .create_checkpoint(&project.id, None, "manual")
        .unwrap();
    fs::write(&file, "edited").unwrap();
    let restore = CorePaths::new(dir.path().join("restored-fixture"));
    fs::create_dir(&restore.root).unwrap();
    store.backup_to(&restore.db_path).unwrap();

    let rollback = || {
        let output = Command::new(env!("CARGO_BIN_EXE_cortex"))
            .arg("--data-dir")
            .arg(&restore.root)
            .arg("--project-dir")
            .arg(&workspace)
            .args([
                "checkpoint",
                "rollback",
                &checkpoint.id,
                "--yes",
                "--keep-created",
                "--json",
            ])
            .output()
            .unwrap();
        let report: Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
        assert!(report["recoveryCheckpointId"].as_str().is_some());
        (output.status.success(), report)
    };

    let (success, failed) = rollback();
    assert!(!success);
    assert_eq!(failed["status"], "failed");
    assert_eq!(fs::read_to_string(&file).unwrap(), "edited");

    for blob in fs::read_dir(&paths.blobs_dir).unwrap() {
        let blob = blob.unwrap();
        fs::copy(blob.path(), restore.blobs_dir.join(blob.file_name())).unwrap();
    }
    let (success, complete) = rollback();
    assert!(success);
    assert_eq!(complete["status"], "complete");
    assert_eq!(fs::read_to_string(&file).unwrap(), "original");
}
