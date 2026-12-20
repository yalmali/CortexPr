use std::fs;

use cortex_core::config::CorePaths;
use cortex_core::eval::run_builtin_retrieval_ab;
use cortex_core::model::RememberInput;
use cortex_core::store::Store;

fn fixture() -> (tempfile::TempDir, Store, String) {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let p = store.ensure_project_at(&ws).unwrap();
    (dir, store, p.id)
}

#[test]
fn rrf_is_behind_an_off_by_default_flag_and_keeps_expected_top_hit() {
    let (_dir, store, pid) = fixture();
    assert!(!store.setting_bool("retrieval.rrf"));
    assert_eq!(store.setting_int("retrieval.rrf_k"), 60);
    assert!(store.set_setting_str("retrieval.rrf_k", "0").is_err());
    for (title, content) in [
        (
            "SQLite WAL concurrency",
            "Write-ahead logging lets readers continue while a writer commits frames; busy_timeout retries locks.",
        ),
        (
            "Rust ownership",
            "Borrow checker rules prevent data races at compile time.",
        ),
        (
            "CSS Grid layout",
            "Grid rows and columns use fractional fr units; Flexbox aligns one axis.",
        ),
    ] {
        store
            .remember(
                &pid,
                RememberInput {
                    kind: Some("fact".into()),
                    title: title.into(),
                    content: content.into(),
                    ..Default::default()
                },
            )
            .unwrap();
    }
    let baseline = store
        .hybrid_search(&pid, "sqlite wal busy_timeout readers", None, 5)
        .unwrap();
    assert!(baseline[0].node.title.contains("SQLite WAL"));
    let baseline_score = baseline[0].score;
    store.set_setting_str("retrieval.rrf", "true").unwrap();
    let rrf = store
        .hybrid_search(&pid, "sqlite wal busy_timeout readers", None, 5)
        .unwrap();
    assert!(rrf[0].node.title.contains("SQLite WAL"));
    assert!(
        rrf[0].score >= 0.0 && rrf[0].score <= 1.0,
        "normalized RRF score: {}",
        rrf[0].score
    );
    assert!(
        (rrf[0].score - baseline_score).abs() > 1e-6,
        "RRF must change fusion scores (baseline {baseline_score}, rrf {})",
        rrf[0].score
    );
    let pack = store
        .build_context_pack(&pid, "sqlite wal busy_timeout readers", 700, &[])
        .unwrap();
    assert!(pack.text.contains("SQLite WAL"), "{}", pack.text);
    // Changing k changes the fused score deterministically.
    store.set_setting_str("retrieval.rrf_k", "10").unwrap();
    let rrf_k10 = store
        .hybrid_search(&pid, "sqlite wal busy_timeout readers", None, 5)
        .unwrap();
    assert!(rrf_k10[0].node.title.contains("SQLite WAL"));
    assert!(
        (Store::rrf_normalized(60.0, Some(1), Some(2))
            - Store::rrf_normalized(10.0, Some(1), Some(2)))
        .abs()
            > 1e-6,
        "k must affect RRF scoring for mixed ranks"
    );
    assert_eq!(Store::rrf_normalized(60.0, Some(1), Some(1)), 1.0);
}

#[test]
fn frozen_eval_ab_reports_rrf_decision_honestly() {
    let ab = run_builtin_retrieval_ab().unwrap();
    assert_eq!(ab.baseline.queries, 14);
    assert_eq!(ab.rrf.queries, 14);
    assert_eq!(ab.baseline.passed, 14);
    assert_eq!(ab.baseline.recall_at_5, 1.0);
    assert_eq!(ab.baseline.mrr, 1.0);
    assert_eq!(ab.rrf.recall_at_5, 1.0);
    assert_eq!(ab.rrf.mrr, 1.0);
    assert!(ab.recall_non_regression);
    assert!(ab.mrr_non_regression);
    // With the semantic noise floor + relative BM25 floor both variants pass
    // all 14 strict fixtures; RRF shows no strict improvement over baseline,
    // so it is NOT promoted and stays opt-in.
    assert_eq!(ab.rrf.passed, 14);
    assert!(!ab.fixture_improvement);
    assert!(!ab.kept);
    assert!(ab.note.contains("kept=false"), "{}", ab.note);
    // Default setting stays off after A/B (throwaway DB only).
    let (_dir, store, _pid) = fixture();
    assert!(!store.setting_bool("retrieval.rrf"));
}
