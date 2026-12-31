//! `code action=plan` prints a short file hash, not the full 64 characters.

use std::fs;

use cortex_core::code_index::CodePlanTarget;
use cortex_core::{CorePaths, Store};

#[test]
fn code_plan_prints_a_short_file_hash() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::write(ws.join("src/lib.rs"), "pub fn target_fn() {}\n").unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let pid = store.ensure_project_at(&ws).unwrap().id;
    store.index_code(&pid).unwrap();
    let sha: String = store
        .conn()
        .query_row(
            "SELECT sha FROM code_files WHERE project_id = ?1 AND path = 'src/lib.rs'",
            [&pid],
            |r| r.get(0),
        )
        .unwrap();
    let plan = store
        .code_change_plan(
            &pid,
            CodePlanTarget {
                query: Some("target_fn".into()),
                ..Default::default()
            },
            None,
            8,
        )
        .unwrap();
    assert!(
        plan.contains(&format!("sha {} indexed", &sha[..8])),
        "{plan}"
    );
    assert!(
        !plan.contains(&sha),
        "full file hash leaked into plan: {plan}"
    );
}
