//! Deterministic retrieval evaluation v1 (P1-5).
//!
//! Fixtures are frozen in `fixtures/eval-v1.json` (versioned + hashed). Every
//! query makes exact assertions (rank, context-pack presence, negative/absence
//! controls) and the report includes per-fixture pass/fail plus Recall@5, MRR
//! and pack recall. No statistics and no model/LLM calls: changing ranking
//! without changing fixtures is immediately visible.

use std::collections::HashMap;
use std::fs;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::config::CorePaths;
use crate::error::Result;
use crate::ids::{full_hash, new_id};
use crate::model::RememberInput;
use crate::store::Store;

pub const EVAL_FIXTURE_VERSION: &str = "1";
const FIXTURE_JSON: &str = include_str!("../fixtures/eval-v1.json");

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EvalNodeFixture {
    pub key: String,
    pub kind: String,
    pub title: String,
    pub content: String,
    #[serde(default)]
    pub file_path: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EvalQueryFixture {
    pub id: String,
    pub query: String,
    pub language: String,
    #[serde(default)]
    pub expected_key: Option<String>,
    #[serde(default)]
    pub expected_rank: Option<usize>,
    #[serde(default)]
    pub expect_in_pack: bool,
    #[serde(default)]
    pub expect_empty_pack: bool,
    #[serde(default)]
    pub must_not_include: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EvalFixtureSet {
    pub version: u32,
    #[serde(default)]
    pub description: String,
    pub nodes: Vec<EvalNodeFixture>,
    pub queries: Vec<EvalQueryFixture>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvalHit {
    pub id: String,
    pub query: String,
    pub language: String,
    pub expected_title: String,
    pub expected_rank: Option<usize>,
    pub rank: Option<usize>,
    pub in_pack: bool,
    pub expected_in_pack: bool,
    pub passed: bool,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvalReport {
    pub fixture_version: String,
    pub fixture_hash: String,
    pub queries: usize,
    pub positives: usize,
    pub passed: usize,
    pub failed: usize,
    pub all_passed: bool,
    pub recall_at_5: f64,
    pub mrr: f64,
    pub pack_recall: f64,
    pub duration_ms: u128,
    pub results: Vec<EvalHit>,
}

/// Parse and validate the embedded frozen fixture suite.
pub fn eval_fixtures() -> Result<EvalFixtureSet> {
    let suite: EvalFixtureSet = serde_json::from_str(FIXTURE_JSON)?;
    if suite.version.to_string() != EVAL_FIXTURE_VERSION {
        return Err(crate::error::CortexError::validation(format!(
            "unsupported eval fixture version {} (expected {EVAL_FIXTURE_VERSION})",
            suite.version
        )));
    }
    let mut keys = std::collections::HashSet::new();
    for node in &suite.nodes {
        let key = node.key.trim();
        if key.is_empty() || !keys.insert(key.to_string()) {
            return Err(crate::error::CortexError::validation(format!(
                "eval fixture has an empty or duplicate node key '{key}'"
            )));
        }
    }
    for q in &suite.queries {
        if q.query.trim().is_empty() {
            return Err(crate::error::CortexError::validation(format!(
                "eval fixture '{}' has an empty query",
                q.id
            )));
        }
        if let Some(key) = &q.expected_key
            && !keys.contains(key)
        {
            return Err(crate::error::CortexError::validation(format!(
                "eval fixture '{}' references unknown node key '{key}'",
                q.id
            )));
        }
        for key in &q.must_not_include {
            if !keys.contains(key) {
                return Err(crate::error::CortexError::validation(format!(
                    "eval fixture '{}' must_not_include unknown node key '{key}'",
                    q.id
                )));
            }
        }
    }
    Ok(suite)
}

pub fn fixture_hash() -> String {
    full_hash(FIXTURE_JSON.as_bytes())
}

/// Run the frozen deterministic retrieval evaluation in a throwaway database
/// with the default fixed lexical/semantic weights.
pub fn run_builtin_retrieval_eval() -> Result<EvalReport> {
    run_eval_variant(false)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvalAbReport {
    pub baseline: EvalReport,
    pub rrf: EvalReport,
    pub recall_non_regression: bool,
    pub mrr_non_regression: bool,
    pub fixture_improvement: bool,
    pub kept: bool,
    pub note: String,
}

/// A/B the fixed weights against RRF (k default 60) on the frozen fixture suite.
/// RRF is only "kept" when Recall@5 and MRR do not regress AND strict fixture
/// pass count improves; it remains opt-in via `retrieval.rrf` regardless.
pub fn run_builtin_retrieval_ab() -> Result<EvalAbReport> {
    let baseline = run_eval_variant(false)?;
    let rrf = run_eval_variant(true)?;
    let recall_non_regression = rrf.recall_at_5 >= baseline.recall_at_5;
    let mrr_non_regression = rrf.mrr >= baseline.mrr;
    let fixture_improvement = rrf.passed > baseline.passed;
    let kept = recall_non_regression && mrr_non_regression && fixture_improvement;
    let note = format!(
        "baseline: {}/{} fixtures, Recall@5 {:.3}, MRR {:.3}; RRF(k=60): {}/{} fixtures, Recall@5 {:.3}, MRR {:.3}; kept={} (requires no Recall/MRR regression and strict fixture improvement; flag retrieval.rrf stays opt-in)",
        baseline.passed,
        baseline.queries,
        baseline.recall_at_5,
        baseline.mrr,
        rrf.passed,
        rrf.queries,
        rrf.recall_at_5,
        rrf.mrr,
        kept
    );
    Ok(EvalAbReport {
        baseline,
        rrf,
        recall_non_regression,
        mrr_non_regression,
        fixture_improvement,
        kept,
        note,
    })
}

fn run_eval_variant(rrf_enabled: bool) -> Result<EvalReport> {
    let started = Instant::now();
    let suite = eval_fixtures()?;
    let dir = std::env::temp_dir().join(format!("cortex-eval-{}", new_id("t")?));
    let result = (|| -> Result<EvalReport> {
        let paths = CorePaths::new(dir.join("data"));
        let store = Store::open(&paths)?;
        store.set_setting_str("retrieval.rrf", if rrf_enabled { "true" } else { "false" })?;
        let ws = dir.join("workspace");
        fs::create_dir_all(&ws)?;
        let project = store.ensure_project_at(&ws)?;

        let mut id_by_key: HashMap<String, String> = HashMap::new();
        let mut title_by_key: HashMap<String, String> = HashMap::new();
        for node in &suite.nodes {
            let outcome = store.remember(
                &project.id,
                RememberInput {
                    kind: Some(node.kind.clone()),
                    title: node.title.clone(),
                    content: node.content.clone(),
                    file_path: node.file_path.clone(),
                    ..Default::default()
                },
            )?;
            id_by_key.insert(node.key.clone(), outcome.node.id.clone());
            title_by_key.insert(node.key.clone(), outcome.node.title.clone());
        }

        let mut results = Vec::with_capacity(suite.queries.len());
        let mut positives = 0usize;
        let mut hits5 = 0usize;
        let mut mrr_sum = 0.0f64;
        let mut pack_hits = 0usize;
        for q in &suite.queries {
            let search = store.hybrid_search(&project.id, &q.query, None, 5)?;
            let pack = store.build_context_pack(&project.id, &q.query, 900, &[])?;
            let mut reasons = Vec::new();
            let expected_id = q
                .expected_key
                .as_ref()
                .and_then(|key| id_by_key.get(key).cloned());
            let rank = expected_id
                .as_ref()
                .and_then(|eid| search.iter().position(|h| &h.node.id == eid))
                .map(|i| i + 1);
            let in_pack = expected_id
                .as_ref()
                .map(|eid| pack.text.contains(eid))
                .unwrap_or(false);
            if let Some(expected_key) = &q.expected_key {
                positives += 1;
                if let Some(expected_rank) = q.expected_rank
                    && rank != Some(expected_rank)
                {
                    reasons.push(format!("rank: expected {expected_rank}, got {:?}", rank));
                }
                if let Some(r) = rank
                    && r <= 5
                {
                    hits5 += 1;
                    mrr_sum += 1.0 / r as f64;
                }
                if in_pack != q.expect_in_pack {
                    reasons.push(format!(
                        "pack presence: expected {}, got {in_pack} for {expected_key}",
                        q.expect_in_pack
                    ));
                }
                if in_pack {
                    pack_hits += 1;
                }
            } else if in_pack || q.expect_in_pack {
                reasons.push("unexpected expected node for negative fixture".into());
            }
            if q.expect_empty_pack && pack.items_count != 0 {
                reasons.push(format!(
                    "negative fixture: expected empty pack, got {} item(s)",
                    pack.items_count
                ));
            }
            let top_ids: Vec<&str> = search.iter().map(|h| h.node.id.as_str()).collect();
            for key in &q.must_not_include {
                if let Some(bad_id) = id_by_key.get(key)
                    && (top_ids.contains(&bad_id.as_str()) || pack.text.contains(bad_id))
                {
                    reasons.push(format!("must_not_include '{key}' appeared in results/pack"));
                }
            }
            results.push(EvalHit {
                id: q.id.clone(),
                query: q.query.clone(),
                language: q.language.clone(),
                expected_title: q
                    .expected_key
                    .as_ref()
                    .and_then(|k| title_by_key.get(k).cloned())
                    .unwrap_or_default(),
                expected_rank: q.expected_rank,
                rank,
                in_pack,
                expected_in_pack: q.expect_in_pack,
                passed: reasons.is_empty(),
                reasons,
            });
        }
        let passed = results.iter().filter(|r| r.passed).count();
        let failed = results.len().saturating_sub(passed);
        let positive_f = positives.max(1) as f64;
        Ok(EvalReport {
            fixture_version: EVAL_FIXTURE_VERSION.into(),
            fixture_hash: fixture_hash(),
            queries: results.len(),
            positives,
            passed,
            failed,
            all_passed: failed == 0,
            recall_at_5: hits5 as f64 / positive_f,
            mrr: mrr_sum / positive_f,
            pack_recall: pack_hits as f64 / positive_f,
            duration_ms: started.elapsed().as_millis(),
            results,
        })
    })();
    let _ = fs::remove_dir_all(&dir);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frozen_fixture_suite_matches_exact_expectations_and_hash() {
        let suite = eval_fixtures().unwrap();
        assert_eq!(suite.version, 1);
        assert_eq!(suite.nodes.len(), 14);
        assert_eq!(suite.queries.len(), 14);
        assert_eq!(
            fixture_hash(),
            "434282fda852931504d54a09d870d5ee3597cdd2e87e0f6f9f3591277f6212df",
            "fixture changed: update this frozen hash deliberately with the fixture diff"
        );
        let report = run_builtin_retrieval_eval().unwrap();
        assert_eq!(report.fixture_version, "1");
        assert_eq!(report.fixture_hash, fixture_hash());
        assert_eq!(report.queries, 14);
        assert_eq!(report.positives, 13);
        // Frozen baseline: retrieval ranks the expected node #1 for every
        // positive query (Recall@5/MRR/pack_recall = 1.0), while 9 fixtures
        // fail the strict precision/absence assertions because hash-embedding
        // semantic noise leaks unrelated nodes into results/packs. A ranking
        // change without a fixture change alters this exact baseline.
        assert_eq!(
            report.passed,
            5,
            "baseline changed; inspect failed fixtures: {:#?}",
            report
                .results
                .iter()
                .filter(|r| !r.passed)
                .collect::<Vec<_>>()
        );
        assert_eq!(report.failed, 9);
        assert!(!report.all_passed);
        assert_eq!(report.recall_at_5, 1.0);
        assert_eq!(report.mrr, 1.0);
        assert_eq!(report.pack_recall, 1.0);
        let negative = report
            .results
            .iter()
            .find(|r| r.id == "q14_negative")
            .unwrap();
        assert!(
            negative
                .reasons
                .iter()
                .any(|r| r.contains("expected empty pack")),
            "{negative:#?}"
        );
    }
}
