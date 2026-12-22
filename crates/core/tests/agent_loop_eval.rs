//! R12 agent-loop evaluation harness tests (deterministic, local-only).

use std::collections::BTreeSet;

use cortex_core::eval::{
    AgentLoopConfig, AgentLoopScenario, agent_loop_fixture, agent_loop_fixture_hash,
    cluster_bootstrap_paired_diff, parse_agent_loop_fixture, run_agent_loop_eval,
    tool_call_reduction,
};

fn test_config() -> AgentLoopConfig {
    AgentLoopConfig {
        trials: 1,
        bootstrap_resamples: 200,
        ..Default::default()
    }
}

#[test]
fn fixture_loads_twenty_to_thirty_unique_tasks_with_enough_groups() {
    let tasks = agent_loop_fixture().unwrap();
    assert!(
        (20..=30).contains(&tasks.len()),
        "fixture count {} outside 20..=30",
        tasks.len()
    );
    let ids: BTreeSet<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids.len(), tasks.len(), "fixture ids must be unique");
    let groups: BTreeSet<&str> = tasks.iter().map(|t| t.group.as_str()).collect();
    assert!(
        groups.len() >= 3,
        "need at least 3 groups for cluster bootstrap, got {}",
        groups.len()
    );
    assert_eq!(agent_loop_fixture_hash().len(), 64);
    for task in &tasks {
        assert!(!task.prompt.trim().is_empty());
        assert!(!task.files.is_empty());
        assert!(task.legacy_calls > 0);
    }
}

#[test]
fn fixture_parser_reports_clear_validation_errors() {
    let err = parse_agent_loop_fixture("not-json").unwrap_err();
    assert!(err.to_string().contains("line 1"));
    let err = parse_agent_loop_fixture("").unwrap_err();
    assert!(err.to_string().contains("20-30"));
}

#[test]
fn agent_loop_eval_passes_deterministically_and_serializes_camel_case() {
    let cfg = test_config();
    let first = run_agent_loop_eval(&cfg).unwrap();
    let second = run_agent_loop_eval(&cfg).unwrap();

    assert!(
        first.all_passed,
        "failed results: {:#?}",
        first
            .results
            .iter()
            .filter(|r| !r.success)
            .map(|r| (&r.id, &r.errors, &r.failures))
            .collect::<Vec<_>>()
    );
    assert_eq!(first.success_rate, 1.0);
    assert_eq!(first.tasks, 24);
    assert_eq!(first.trials, 1);
    assert!(first.results.len() >= 20);
    assert_eq!(first.fixture_hash, agent_loop_fixture_hash());
    assert_eq!(first.fixture_hash, second.fixture_hash);
    assert_eq!(first.paired_diff, second.paired_diff);
    assert_eq!(first.total_tool_calls, second.total_tool_calls);
    assert_eq!(first.tool_call_reduction, second.tool_call_reduction);

    assert_eq!(
        first.total_tool_calls,
        first.results.iter().map(|r| r.tool_calls).sum::<usize>()
    );
    assert_eq!(
        first.legacy_tool_calls,
        first.results.iter().map(|r| r.legacy_calls).sum::<usize>()
    );
    assert!(first.paired_diff.clusters >= 3);
    assert_eq!(first.paired_diff.resamples, 200);
    let mean = first.paired_diff.mean.expect("paired diff mean");
    let ci_low = first.paired_diff.ci_low.expect("paired diff ciLow");
    let ci_high = first.paired_diff.ci_high.expect("paired diff ciHigh");
    assert!(mean.is_finite() && ci_low.is_finite() && ci_high.is_finite());
    assert!(ci_low <= ci_high, "CI inverted: {ci_low} > {ci_high}");
    assert!(
        first
            .tool_call_reduction
            .is_some_and(|v| v.is_finite() && v > 0.0)
    );
    assert!(first.host_reported_tokens.is_none());
    assert!(first.host_reported_turns.is_none());
    assert!(first.note.contains("no host model"));
    assert!(first.note.contains("not observed or billed usage"));

    let value = serde_json::to_value(&first).unwrap();
    for key in [
        "fixtureHash",
        "tasks",
        "trials",
        "allPassed",
        "successRate",
        "totalToolCalls",
        "legacyToolCalls",
        "toolCallReduction",
        "pairedDiff",
        "hostReportedTokens",
        "hostReportedTurns",
        "results",
        "note",
    ] {
        assert!(value.get(key).is_some(), "report JSON missing {key}");
    }
    assert!(value["hostReportedTokens"].is_null());
    assert!(value["hostReportedTurns"].is_null());
    let paired = &value["pairedDiff"];
    for key in ["mean", "ciLow", "ciHigh", "clusters", "resamples"] {
        assert!(paired.get(key).is_some(), "pairedDiff missing {key}");
    }
    let first_result = &value["results"][0];
    for key in [
        "id",
        "group",
        "scenario",
        "prompt",
        "focusFile",
        "success",
        "trials",
        "toolCalls",
        "legacyCalls",
        "estimatedTokens",
        "wallMs",
        "errors",
        "approvals",
        "rollbackOk",
        "reasons",
        "failures",
    ] {
        assert!(first_result.get(key).is_some(), "result JSON missing {key}");
    }
    let trial = &first_result["trials"][0];
    for key in [
        "id",
        "group",
        "trial",
        "seed",
        "success",
        "toolCalls",
        "legacyCalls",
        "estimatedTokens",
        "wallMs",
        "errors",
        "approvals",
        "rollbackOk",
        "reasons",
        "failures",
    ] {
        assert!(trial.get(key).is_some(), "trial JSON missing {key}");
    }
}

#[test]
fn rollback_and_capture_scenarios_hold_their_invariants() {
    let report = run_agent_loop_eval(&test_config()).unwrap();

    let rollback: Vec<_> = report
        .results
        .iter()
        .filter(|r| r.scenario == AgentLoopScenario::EditRollback)
        .collect();
    assert!(!rollback.is_empty());
    for result in rollback {
        assert!(
            result.success,
            "{} failed: {:?}",
            result.id, result.failures
        );
        assert_eq!(result.rollback_ok, Some(true), "{}", result.id);
        assert!(
            result.reasons.iter().any(|r| r.contains("restored")),
            "{} reasons missing restore trace: {:?}",
            result.id,
            result.reasons
        );
        assert!(
            result.errors.is_empty(),
            "{}: {:?}",
            result.id,
            result.errors
        );
    }

    let capture: Vec<_> = report
        .results
        .iter()
        .filter(|r| r.scenario == AgentLoopScenario::CaptureReview)
        .collect();
    assert!(!capture.is_empty());
    for result in capture {
        assert!(
            result.success,
            "{} failed: {:?}",
            result.id, result.failures
        );
        assert!(
            result.approvals >= 1,
            "{} approvals {}",
            result.id,
            result.approvals
        );
        assert!(
            result
                .reasons
                .iter()
                .any(|r| r.contains("hidden from recall/search")),
            "{} reasons missing hidden trace: {:?}",
            result.id,
            result.reasons
        );
        assert!(
            result.errors.is_empty(),
            "{}: {:?}",
            result.id,
            result.errors
        );
    }

    let edit_pass: Vec<_> = report
        .results
        .iter()
        .filter(|r| r.scenario == AgentLoopScenario::EditPass)
        .collect();
    assert!(!edit_pass.is_empty());
    for result in edit_pass {
        assert!(
            result.success,
            "{} failed: {:?}",
            result.id, result.failures
        );
        assert!(
            result.tool_calls >= 4,
            "{} calls {}",
            result.id,
            result.tool_calls
        );
        assert!(result.estimated_tokens > 0);
    }

    let plan: Vec<_> = report
        .results
        .iter()
        .filter(|r| {
            matches!(
                r.scenario,
                AgentLoopScenario::PlanOnly | AgentLoopScenario::ReadOnly
            )
        })
        .collect();
    assert!(!plan.is_empty());
    for result in plan {
        assert!(
            result.success,
            "{} failed: {:?}",
            result.id, result.failures
        );
        assert_eq!(result.tool_calls, 2, "{}", result.id);
        assert!(
            result
                .reasons
                .iter()
                .any(|r| r.contains("workspace files unchanged")),
            "{} missing workspace check",
            result.id
        );
        assert!(
            result
                .reasons
                .iter()
                .any(|r| r.contains("row counts unchanged")),
            "{} missing db check",
            result.id
        );
    }
}

#[test]
fn cluster_bootstrap_is_seeded_whole_cluster_and_handles_zero_denominator() {
    let clusters = vec![vec![4.0, 6.0], vec![7.0, 9.0], vec![10.0, 12.0]];
    let a = cluster_bootstrap_paired_diff(&clusters, 500, 42);
    let b = cluster_bootstrap_paired_diff(&clusters, 500, 42);
    assert_eq!(a, b, "same seed must yield identical interval");
    assert_eq!(a.clusters, 3);
    assert_eq!(a.resamples, 500);
    assert!((a.mean.unwrap() - 8.0).abs() < 1e-9);
    let low = a.ci_low.unwrap();
    let high = a.ci_high.unwrap();
    assert!(low <= high);
    assert!(low >= 4.0 && high <= 12.0);

    // Whole-cluster resampling: a singleton cluster cannot be split/fractioned.
    let whole = cluster_bootstrap_paired_diff(&[vec![0.0], vec![100.0]], 400, 7);
    let whole_low = whole.ci_low.unwrap();
    let whole_high = whole.ci_high.unwrap();
    assert!(whole_low >= 0.0 && whole_high <= 100.0);
    assert!(whole.mean.is_some());

    let empty = cluster_bootstrap_paired_diff(&[], 100, 1);
    assert_eq!(empty.clusters, 0);
    assert!(empty.mean.is_none());
    assert!(empty.ci_low.is_none());
    assert!(empty.ci_high.is_none());
    let no_values = cluster_bootstrap_paired_diff(&[vec![], vec![]], 100, 1);
    assert!(no_values.mean.is_none());
    let no_resamples = cluster_bootstrap_paired_diff(&clusters, 0, 1);
    assert!(no_resamples.mean.is_none());

    // Zero baseline denominator is reported as None, never a fake ratio.
    assert!(tool_call_reduction(0, 5).is_none());
    assert!((tool_call_reduction(10, 4).unwrap() - 0.6).abs() < 1e-12);
}

#[test]
fn invalid_config_is_rejected_with_clear_errors() {
    let mut cfg = test_config();
    cfg.trials = 0;
    let err = run_agent_loop_eval(&cfg).unwrap_err();
    assert!(err.to_string().contains("trials"));

    let mut cfg = test_config();
    cfg.bootstrap_resamples = 0;
    let err = run_agent_loop_eval(&cfg).unwrap_err();
    assert!(err.to_string().contains("bootstrapResamples"));
}
