//! R13 evaluation coverage ledger + paired retrieval cluster bootstrap tests.

use std::collections::BTreeSet;

use cortex_core::eval::{
    COVERAGE_STATUSES, CoverageLedgerEntry, agent_loop_roster_hash, agent_loop_roster_ids,
    check_coverage, cluster_bootstrap_mean, cluster_bootstrap_paired_diff, eval_roster_hash,
    eval_roster_ids, fixture_hash, paired_coverage_split, retrieval_bootstrap,
    run_builtin_retrieval_eval, validate_coverage_status,
};

fn entry(id: &str, status: &str) -> CoverageLedgerEntry {
    CoverageLedgerEntry {
        id: id.to_string(),
        status: status.to_string(),
    }
}

fn ok_entry(id: &str, status: &str) -> CoverageLedgerEntry {
    CoverageLedgerEntry::new(id, status).unwrap()
}

fn is_hex_64(value: &str) -> bool {
    value.len() == 64 && value.chars().all(|c| c.is_ascii_hexdigit())
}

#[test]
fn check_coverage_counts_all_closed_statuses_and_allows_primary_comparison() {
    assert_eq!(
        COVERAGE_STATUSES,
        ["reported", "failed", "unrun", "withheld"]
    );
    for status in COVERAGE_STATUSES {
        validate_coverage_status(status).unwrap();
    }
    let roster: Vec<String> = ["q1", "q2", "q3", "q4"]
        .into_iter()
        .map(str::to_string)
        .collect();
    let ledger = vec![
        ok_entry("q1", "reported"),
        ok_entry("q2", "failed"),
        ok_entry("q3", "unrun"),
        ok_entry("q4", "withheld"),
    ];
    let report = check_coverage(&roster, &ledger).unwrap();
    assert_eq!(report.planned, 4);
    assert_eq!(report.accounted, 4);
    assert!(report.missing.is_empty());
    assert!(report.unexpected.is_empty());
    assert!(report.duplicates.is_empty());
    assert_eq!(report.counts.reported, 1);
    assert_eq!(report.counts.failed, 1);
    assert_eq!(report.counts.unrun, 1);
    assert_eq!(report.counts.withheld, 1);
    assert!(report.consistent);
    assert!(report.primary_comparison_allowed);
    assert!(is_hex_64(&report.roster_hash));
    assert!(is_hex_64(&report.ledger_hash));
}

#[test]
fn check_coverage_missing_unexpected_and_duplicates_suppress_primary_comparison() {
    let roster = vec!["q1".to_string(), "q2".to_string()];

    let missing = check_coverage(&roster, &[entry("q1", "reported")]).unwrap();
    assert_eq!(missing.missing, vec!["q2"]);
    assert_eq!(missing.accounted, 1);
    assert!(!missing.consistent);
    assert!(!missing.primary_comparison_allowed);

    let unexpected = check_coverage(
        &["q1".to_string()],
        &[entry("q1", "reported"), entry("extra", "reported")],
    )
    .unwrap();
    assert_eq!(unexpected.unexpected, vec!["extra"]);
    assert_eq!(unexpected.accounted, 1);
    assert!(!unexpected.consistent);
    assert!(!unexpected.primary_comparison_allowed);

    // A duplicate id is excluded entirely regardless of status: the reported
    // row for the duplicated slot must not inflate accounted or counts.
    let duplicate = check_coverage(
        &["q1".to_string()],
        &[entry("q1", "reported"), entry("q1", "failed")],
    )
    .unwrap();
    assert_eq!(duplicate.planned, 1);
    assert_eq!(duplicate.accounted, 0);
    assert!(duplicate.missing.is_empty(), "a row exists for q1");
    assert_eq!(duplicate.duplicates, vec!["q1"]);
    assert!(duplicate.unexpected.is_empty());
    assert_eq!(duplicate.counts.reported, 0);
    assert_eq!(duplicate.counts.failed, 0);
    assert_eq!(duplicate.counts.unrun, 0);
    assert_eq!(duplicate.counts.withheld, 0);
    assert!(!duplicate.consistent);
    assert!(!duplicate.primary_comparison_allowed);

    // Duplicate ledger ids also work when the duplicated id is unexpected.
    let unexpected_dup = check_coverage(
        &["q1".to_string()],
        &[
            entry("q1", "reported"),
            entry("ghost", "failed"),
            entry("ghost", "reported"),
        ],
    )
    .unwrap();
    assert_eq!(unexpected_dup.accounted, 1);
    assert_eq!(unexpected_dup.counts.reported, 1);
    assert_eq!(unexpected_dup.counts.failed, 0);
    assert_eq!(unexpected_dup.unexpected, vec!["ghost"]);
    assert_eq!(unexpected_dup.duplicates, vec!["ghost"]);
    assert!(!unexpected_dup.consistent);
    assert!(!unexpected_dup.primary_comparison_allowed);
}

#[test]
fn check_coverage_rejects_empty_or_duplicate_roster_and_unknown_status() {
    let err = check_coverage(&[], &[]).unwrap_err();
    assert!(err.to_string().contains("roster"));
    assert!(err.to_string().contains("empty"));

    let dup_roster = vec!["q1".to_string(), "q1".to_string()];
    let err = check_coverage(&dup_roster, &[entry("q1", "reported")]).unwrap_err();
    assert!(err.to_string().contains("duplicate"));

    let err = CoverageLedgerEntry::new("q1", "skipped").unwrap_err();
    assert!(err.to_string().contains("unknown coverage status"));
    assert!(err.to_string().contains("skipped"));
    let err = check_coverage(&["q1".to_string()], &[entry("q1", "skipped")]).unwrap_err();
    assert!(err.to_string().contains("unknown coverage status"));
    let err = check_coverage(&["q1".to_string()], &[entry("q1", "Reported")]).unwrap_err();
    assert!(err.to_string().contains("unknown coverage status"));
}

#[test]
fn coverage_hashes_are_order_independent_and_json_is_camel_case() {
    let roster_a = vec!["b".to_string(), "a".to_string(), "c".to_string()];
    let ledger_a = vec![
        entry("a", "reported"),
        entry("b", "failed"),
        entry("c", "withheld"),
    ];
    let roster_b = vec!["c".to_string(), "a".to_string(), "b".to_string()];
    let ledger_b = vec![
        entry("c", "withheld"),
        entry("b", "failed"),
        entry("a", "reported"),
    ];
    let report_a = check_coverage(&roster_a, &ledger_a).unwrap();
    let report_b = check_coverage(&roster_b, &ledger_b).unwrap();
    assert_eq!(report_a, report_b);
    assert_eq!(report_a.roster_hash, report_b.roster_hash);
    assert_eq!(report_a.ledger_hash, report_b.ledger_hash);

    let value = serde_json::to_value(&report_a).unwrap();
    for key in [
        "rosterHash",
        "ledgerHash",
        "planned",
        "accounted",
        "missing",
        "unexpected",
        "duplicates",
        "counts",
        "consistent",
        "primaryComparisonAllowed",
    ] {
        assert!(value.get(key).is_some(), "coverage JSON missing {key}");
    }
    for key in ["reported", "failed", "unrun", "withheld"] {
        assert!(
            value["counts"].get(key).is_some(),
            "counts JSON missing {key}"
        );
    }
    let roundtrip: cortex_core::eval::CoverageReport =
        serde_json::from_value(value.clone()).unwrap();
    assert_eq!(roundtrip, report_a);
}

#[test]
fn paired_coverage_split_retains_failed_cells_and_reports_only_lists() {
    let roster: Vec<String> = ["a", "b", "c", "d"]
        .into_iter()
        .map(str::to_string)
        .collect();
    let ledger_a = vec![
        entry("a", "reported"),
        entry("b", "failed"),
        entry("c", "unrun"),
        entry("d", "reported"),
    ];
    let ledger_b = vec![
        entry("a", "failed"),
        entry("b", "reported"),
        entry("c", "withheld"),
        entry("d", "reported"),
    ];
    let split = paired_coverage_split(&roster, &ledger_a, &ledger_b).unwrap();
    assert_eq!(split.common, roster);
    assert!(split.only_a.is_empty());
    assert!(split.only_b.is_empty());
    assert!(split.consistent);
    assert_eq!(split.cells.len(), 4);
    let cell = |a_status: &str, b_status: &str| {
        split
            .cells
            .iter()
            .find(|c| c.a_status == a_status && c.b_status == b_status)
            .map(|c| c.count)
            .unwrap_or(0)
    };
    assert_eq!(cell("reported", "failed"), 1);
    assert_eq!(cell("failed", "reported"), 1);
    assert_eq!(cell("unrun", "withheld"), 1);
    assert_eq!(cell("reported", "reported"), 1);
    assert_eq!(
        split.cells.iter().map(|c| c.count).sum::<usize>(),
        split.common.len(),
        "failed/unrun/withheld cells must stay in the denominator"
    );

    // only-a / only-b and inconsistent suppression.
    let roster3 = vec!["a".to_string(), "b".to_string(), "c".to_string()];
    let split = paired_coverage_split(
        &roster3,
        &[entry("a", "reported"), entry("b", "reported")],
        &[entry("a", "reported"), entry("c", "failed")],
    )
    .unwrap();
    assert_eq!(split.common, vec!["a"]);
    assert_eq!(split.only_a, vec!["b"]);
    assert_eq!(split.only_b, vec!["c"]);
    assert!(!split.consistent);

    // A duplicate slot is excluded from common/cells and breaks consistency.
    let roster2 = vec!["a".to_string(), "b".to_string()];
    let split = paired_coverage_split(
        &roster2,
        &[
            entry("a", "reported"),
            entry("a", "failed"),
            entry("b", "reported"),
        ],
        &[entry("a", "reported"), entry("b", "reported")],
    )
    .unwrap();
    assert_eq!(split.common, vec!["b"]);
    assert_eq!(split.cells.len(), 1);
    assert_eq!(split.cells[0].count, 1);
    assert!(!split.consistent);

    let value = serde_json::to_value(&split).unwrap();
    for key in ["common", "onlyA", "onlyB", "cells", "consistent"] {
        assert!(value.get(key).is_some(), "paired JSON missing {key}");
    }
    for key in ["aStatus", "bStatus", "count"] {
        assert!(
            value["cells"][0].get(key).is_some(),
            "cell JSON missing {key}"
        );
    }
}

#[test]
fn cluster_bootstrap_mean_reuses_whole_cluster_rng_and_matches_paired_diff() {
    let clusters = vec![vec![4.0, 6.0], vec![7.0, 9.0], vec![10.0, 12.0]];
    let mean = cluster_bootstrap_mean(&clusters, 500, 42);
    let paired = cluster_bootstrap_paired_diff(&clusters, 500, 42);
    assert_eq!(mean, paired);
    assert_eq!(mean.clusters, 3);
    assert_eq!(mean.resamples, 500);
    assert!((mean.mean.unwrap() - 8.0).abs() < 1e-9);
    assert!(mean.ci_low.unwrap() <= mean.ci_high.unwrap());

    // Whole-cluster resampling: with clusters [1.0] and [5.0, 5.0, 5.0] the
    // replicate means are either 1.0 or 5.0; splitting queries individually
    // would allow intermediate means like 3.0 or 4.0.
    let whole = cluster_bootstrap_mean(&[vec![1.0], vec![5.0, 5.0, 5.0]], 2000, 7);
    assert!((whole.mean.unwrap() - 4.0).abs() < 1e-12);
    assert_eq!(whole.ci_low, Some(1.0));
    assert_eq!(whole.ci_high, Some(5.0));

    // Deterministic same seed, zero denominator/resamples are None.
    assert_eq!(
        cluster_bootstrap_mean(&clusters, 100, 9),
        cluster_bootstrap_mean(&clusters, 100, 9)
    );
    let empty = cluster_bootstrap_mean(&[], 100, 1);
    assert_eq!(empty.clusters, 0);
    assert!(empty.mean.is_none() && empty.ci_low.is_none() && empty.ci_high.is_none());
    let no_values = cluster_bootstrap_mean(&[vec![], vec![]], 100, 1);
    assert!(no_values.mean.is_none());
    let no_resamples = cluster_bootstrap_mean(&clusters, 0, 1);
    assert!(no_resamples.mean.is_none());
    assert!(no_resamples.ci_low.is_none());
    assert!(no_resamples.ci_high.is_none());
}

#[test]
fn retrieval_bootstrap_preserves_frozen_eval_and_is_deterministic() {
    let report = run_builtin_retrieval_eval().unwrap();
    // Frozen gate: do not regress 14/14.
    assert_eq!(report.fixture_version, "1");
    assert_eq!(report.fixture_hash, fixture_hash());
    assert_eq!(report.queries, 14);
    assert_eq!(report.passed, 14);
    assert_eq!(report.failed, 0);
    assert!(report.all_passed);
    assert_eq!(report.recall_at_5, 1.0);
    assert_eq!(report.mrr, 1.0);
    assert_eq!(report.pack_recall, 1.0);

    let languages: BTreeSet<&str> = report.results.iter().map(|r| r.language.as_str()).collect();
    let first = retrieval_bootstrap(&report, 500, 42);
    let second = retrieval_bootstrap(&report, 500, 42);
    assert_eq!(first, second, "same seed must yield identical bootstrap");
    assert_eq!(first.clusters, languages.len());
    assert_eq!(first.resamples, 500);
    assert_eq!(first.seed, 42);
    assert_eq!(first.success_rate, Some(1.0));
    assert_eq!(first.ci_low, Some(1.0));
    assert_eq!(first.ci_high, Some(1.0));
    assert!(!first.note.trim().is_empty());

    // A failed query stays in the denominator as 0.0.
    let mut with_failure = report.clone();
    with_failure
        .results
        .iter_mut()
        .find(|r| r.id == "q09_turkish_kullanici")
        .unwrap()
        .passed = false;
    let failed = retrieval_bootstrap(&with_failure, 500, 42);
    assert_eq!(failed.clusters, languages.len());
    let rate = failed.success_rate.unwrap();
    assert!((rate - 13.0 / 14.0).abs() < 1e-12, "rate={rate}");
    let low = failed.ci_low.unwrap();
    let high = failed.ci_high.unwrap();
    assert!(low.is_finite() && high.is_finite() && low <= high);
    assert!((0.0..=1.0).contains(&low) && (0.0..=1.0).contains(&high));
    assert_eq!(
        failed,
        retrieval_bootstrap(&with_failure, 500, 42),
        "bootstrap must be deterministic for non-perfect results too"
    );

    // A fixture query absent from results remains in the denominator as 0.0.
    let mut absent = report.clone();
    absent.results.retain(|r| r.id != "q09_turkish_kullanici");
    assert_eq!(absent.queries, 14);
    let absent_boot = retrieval_bootstrap(&absent, 500, 42);
    let absent_rate = absent_boot.success_rate.unwrap();
    assert!(
        (absent_rate - 13.0 / 14.0).abs() < 1e-12,
        "absent query must count as 0.0, rate={absent_rate}"
    );

    // All declared queries absent score 0.0, not None.
    let mut all_absent = report.clone();
    all_absent.results.clear();
    let all_absent_boot = retrieval_bootstrap(&all_absent, 500, 42);
    assert_eq!(all_absent_boot.success_rate, Some(0.0));
    assert_eq!(all_absent_boot.ci_low, Some(0.0));
    assert_eq!(all_absent_boot.ci_high, Some(0.0));

    // Zero queries / zero resamples yield None fields.
    let mut no_queries = report.clone();
    no_queries.results.clear();
    no_queries.queries = 0;
    let none = retrieval_bootstrap(&no_queries, 500, 42);
    assert_eq!(none.clusters, 0);
    assert!(none.success_rate.is_none());
    assert!(none.ci_low.is_none());
    assert!(none.ci_high.is_none());
    let no_resamples = retrieval_bootstrap(&report, 0, 42);
    assert_eq!(no_resamples.resamples, 0);
    assert_eq!(no_resamples.clusters, languages.len());
    assert!(no_resamples.success_rate.is_none());
    assert!(no_resamples.ci_low.is_none());
    assert!(no_resamples.ci_high.is_none());

    let value = serde_json::to_value(&first).unwrap();
    for key in [
        "clusters",
        "resamples",
        "seed",
        "successRate",
        "ciLow",
        "ciHigh",
        "note",
    ] {
        assert!(value.get(key).is_some(), "bootstrap JSON missing {key}");
    }
}

#[test]
fn roster_hashes_are_pinned_deterministic_and_match_coverage_roster_hash() {
    let eval_ids = eval_roster_ids();
    assert_eq!(eval_ids.len(), 14);
    assert_eq!(
        eval_ids.iter().collect::<BTreeSet<_>>().len(),
        eval_ids.len()
    );
    let eval_hash = eval_roster_hash();
    assert!(is_hex_64(&eval_hash), "not a 64-hex hash: {eval_hash}");
    assert_eq!(eval_hash, eval_roster_hash());
    // Pinned canonical sorted eval-v1 query ids (q01..q14).
    assert_eq!(
        eval_hash, "e7c7de03445f57ec61f1bd3f1ce31a4e59381b3849462562de08e989267d19d8",
        "eval-v1 query roster changed: update this pinned hash deliberately"
    );
    assert_eq!(
        check_coverage(
            &eval_ids,
            &eval_ids
                .iter()
                .map(|id| entry(id, "reported"))
                .collect::<Vec<_>>()
        )
        .unwrap()
        .roster_hash,
        eval_hash
    );

    let loop_ids = agent_loop_roster_ids();
    assert_eq!(loop_ids.len(), 24);
    assert_eq!(
        loop_ids.iter().collect::<BTreeSet<_>>().len(),
        loop_ids.len()
    );
    let loop_hash = agent_loop_roster_hash();
    assert!(is_hex_64(&loop_hash), "not a 64-hex hash: {loop_hash}");
    assert_eq!(loop_hash, agent_loop_roster_hash());
    assert_eq!(
        loop_hash, "5ec93257b297f879b520007afc1a94ef5b30a1143ad44921afa9036421cb1d77",
        "agent-loop task roster changed: update this pinned hash deliberately"
    );
    assert_eq!(
        check_coverage(
            &loop_ids,
            &loop_ids
                .iter()
                .map(|id| entry(id, "withheld"))
                .collect::<Vec<_>>()
        )
        .unwrap()
        .roster_hash,
        loop_hash
    );
    assert_ne!(eval_hash, loop_hash);
}
