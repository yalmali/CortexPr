//! Mixed readers and writers under WAL contention finish without errors or deadlocks.

use std::fs;
use std::sync::{Arc, Barrier, mpsc};
use std::time::Duration;

use cortex_core::config::CorePaths;
use cortex_core::model::RememberInput;
use cortex_core::rolling::{RollChunkInput, RollDecisionInput};
use cortex_core::store::Store;

fn text_err(e: cortex_core::CortexError) -> String {
    e.to_string()
}

fn worker(idx: usize, open: cortex_core::Result<Store>, pid: &str) -> Result<(), String> {
    let store = open.map_err(text_err)?;
    match idx {
        0 | 1 => {
            for i in 0..8 {
                store
                    .remember(
                        pid,
                        RememberInput {
                            kind: Some("note".into()),
                            title: format!("thread {idx} note {i}"),
                            content: format!(
                                "concurrent WAL writer {idx} iteration {i} searchable token"
                            ),
                            ..Default::default()
                        },
                    )
                    .map_err(text_err)?;
            }
        }
        2 => {
            for _ in 0..12 {
                let hits = store
                    .hybrid_search(pid, "searchable token", None, 5)
                    .map_err(text_err)?;
                if hits.is_empty() {
                    return Err("hybrid_search returned no hits".into());
                }
            }
        }
        3 => {
            for _ in 0..8 {
                store
                    .build_context_pack(pid, "concurrent wal readers", 600, &[])
                    .map_err(text_err)?;
            }
        }
        4 => {
            for _ in 0..10 {
                let report = store.hygiene_scan(pid).map_err(text_err)?;
                if report.secret_count != 0 {
                    return Err("unexpected secret finding in fixture".into());
                }
            }
        }
        _ => {
            for i in 0..12 {
                store
                    .roll_decide(
                        pid,
                        "mixed",
                        &RollDecisionInput {
                            key: Some(format!("k{i}")),
                            text: format!("concurrent decision {i}"),
                            ..Default::default()
                        },
                    )
                    .map_err(text_err)?;
            }
        }
    }
    Ok(())
}

#[test]
fn mixed_readers_and_writers_share_wal_without_errors_or_deadlock() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::write(ws.join("src/lib.rs"), "pub fn seed() {}\n").unwrap();
    let data = dir.path().join("data");
    let store = Store::open(&CorePaths::new(&data)).unwrap();
    let pid = store.ensure_project_at(&ws).unwrap().id;
    store.set_setting_str("skills.auto_scan", "false").unwrap();
    store
        .set_setting_str("cache.local_prewarm", "false")
        .unwrap();
    store.set_setting_str("rolling.enabled", "true").unwrap();
    store
        .roll_append(
            &pid,
            "mixed",
            &[RollChunkInput {
                kind: Some("text".into()),
                text: "seed chunk for the mixed WAL stream".into(),
            }],
        )
        .unwrap();
    for i in 0..10 {
        store
            .remember(
                &pid,
                RememberInput {
                    kind: Some("note".into()),
                    title: format!("seed {i}"),
                    content: format!("searchable token seed note {i}"),
                    ..Default::default()
                },
            )
            .unwrap();
    }
    drop(store);

    const THREADS: usize = 6;
    let barrier = Arc::new(Barrier::new(THREADS));
    let (tx, rx) = mpsc::channel::<(&'static str, Result<(), String>)>();
    let mut handles = Vec::new();
    for idx in 0..THREADS {
        let data = data.clone();
        let pid = pid.clone();
        let barrier = Arc::clone(&barrier);
        let tx = tx.clone();
        handles.push(std::thread::spawn(move || {
            let label = match idx {
                0 | 1 => "writer",
                2 => "hybrid_search",
                3 => "context_pack",
                4 => "hygiene_scan",
                _ => "roll_decide",
            };
            let open = Store::open(&CorePaths::new(&data));
            barrier.wait();
            let result = worker(idx, open, &pid);
            let _ = tx.send((label, result));
        }));
    }
    drop(tx);

    for _ in 0..handles.len() {
        match rx.recv_timeout(Duration::from_secs(30)) {
            Ok((_, Ok(()))) => {}
            Ok((label, Err(e))) => panic!("{label} failed: {e}"),
            Err(e) => panic!("mixed WAL workload did not finish within 30s: {e}"),
        }
    }
    for handle in handles {
        handle.join().expect("worker thread must not panic");
    }

    let store = Store::open(&CorePaths::new(&data)).unwrap();
    let count: i64 = store
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM nodes WHERE project_id = ?1",
            [&pid],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 10 + 2 * 8);
    let integrity: String = store
        .conn()
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
}
