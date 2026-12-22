//! Deterministic retrieval evaluation v1 (P1-5).
//!
//! Fixtures are frozen in `fixtures/eval-v1.json` (versioned + hashed). Every
//! query makes exact assertions (rank, context-pack presence, negative/absence
//! controls) and the report includes per-fixture pass/fail plus Recall@5, MRR
//! and pack recall. No statistics and no model/LLM calls: changing ranking
//! without changing fixtures is immediately visible.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Component, Path};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::code_index::CodeEditInput;
use crate::config::CorePaths;
use crate::error::{CortexError, Result};
use crate::ids::{full_hash, new_id};
use crate::mcp::call_tool;
use crate::model::RememberInput;
use crate::store::Store;
use crate::task::{TaskFinishOptions, TaskStartOptions};
use crate::util::{estimate_tokens, truncate_chars};

pub const EVAL_FIXTURE_VERSION: &str = "1";
const FIXTURE_JSON: &str = include_str!("../fixtures/eval-v1.json");
const TRIGRAM_FIXTURE_JSON: &str = include_str!("../fixtures/trigram-v1.json");
const AGENT_LOOP_FIXTURE_JSON: &str = include_str!("../../../evals/agent_loop.jsonl");
pub const TRIGRAM_FIXTURE_VERSION: &str = "1";
pub const TRIGRAM_RECALL_GAIN_MIN: f64 = 0.05;
pub const TRIGRAM_MRR_GAIN_MIN: f64 = 0.03;
pub const TRIGRAM_P95_GROWTH_PCT_MAX: f64 = 25.0;
pub const TRIGRAM_DB_GROWTH_PCT_MAX: f64 = 25.0;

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
    run_eval_variant_flags(false, false)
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
    let baseline = run_eval_variant_flags(false, false)?;
    let rrf = run_eval_variant_flags(true, false)?;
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

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TrigramQueryFixture {
    pub id: String,
    pub query: String,
    pub language: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub expected_key: Option<String>,
    #[serde(default)]
    pub must_not_include: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TrigramFixtureSet {
    pub version: u32,
    #[serde(default)]
    pub description: String,
    pub nodes: Vec<EvalNodeFixture>,
    pub queries: Vec<TrigramQueryFixture>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrigramMetrics {
    pub positives: usize,
    pub negatives: usize,
    pub recall_at_5: f64,
    pub mrr: f64,
    pub negatives_clean: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrigramEvalReport {
    pub fixture_version: String,
    pub fixture_hash: String,
    pub nodes: usize,
    pub queries: usize,
    pub baseline: TrigramMetrics,
    pub trigram: TrigramMetrics,
    pub recall_gain: f64,
    pub mrr_gain: f64,
    pub baseline_p95_ms: f64,
    pub trigram_p95_ms: f64,
    pub p95_regression_pct: f64,
    pub db_bytes_with_trigram: u64,
    pub db_bytes_without_trigram: u64,
    pub db_growth_pct: f64,
    pub frozen_passed: usize,
    pub frozen_queries: usize,
    pub frozen_hash: String,
    pub recall_gate: bool,
    pub mrr_gate: bool,
    pub negative_gate: bool,
    pub frozen_gate: bool,
    pub latency_gate: bool,
    pub db_growth_gate: bool,
    pub kept: bool,
    pub note: String,
}

/// Parse and validate the embedded frozen trigram experiment fixture.
pub fn trigram_fixtures() -> Result<TrigramFixtureSet> {
    let suite: TrigramFixtureSet = serde_json::from_str(TRIGRAM_FIXTURE_JSON)?;
    if suite.version.to_string() != TRIGRAM_FIXTURE_VERSION {
        return Err(CortexError::validation(format!(
            "unsupported trigram fixture version {} (expected {TRIGRAM_FIXTURE_VERSION})",
            suite.version
        )));
    }
    if suite.nodes.len() < 40 {
        return Err(CortexError::validation(format!(
            "trigram fixture must have at least 40 nodes, found {}",
            suite.nodes.len()
        )));
    }
    let mut keys = BTreeSet::new();
    for node in &suite.nodes {
        let key = node.key.trim();
        if key.is_empty() || !keys.insert(key.to_string()) {
            return Err(CortexError::validation(format!(
                "trigram fixture has an empty or duplicate node key '{key}'"
            )));
        }
    }
    if suite.queries.len() < 24 {
        return Err(CortexError::validation(format!(
            "trigram fixture must have at least 24 queries, found {}",
            suite.queries.len()
        )));
    }
    let mut qids = BTreeSet::new();
    let mut positives = 0usize;
    let mut negatives = 0usize;
    for q in &suite.queries {
        if q.id.trim().is_empty() || !qids.insert(q.id.clone()) {
            return Err(CortexError::validation(format!(
                "trigram fixture has an empty or duplicate query id '{}'",
                q.id
            )));
        }
        if q.query.trim().is_empty() {
            return Err(CortexError::validation(format!(
                "trigram fixture '{}' has an empty query",
                q.id
            )));
        }
        if let Some(key) = &q.expected_key {
            if !keys.contains(key.as_str()) {
                return Err(CortexError::validation(format!(
                    "trigram fixture '{}' references unknown node key '{key}'",
                    q.id
                )));
            }
            positives += 1;
        } else {
            negatives += 1;
        }
        for key in &q.must_not_include {
            if !keys.contains(key.as_str()) {
                return Err(CortexError::validation(format!(
                    "trigram fixture '{}' has unknown must_not_include key '{key}'",
                    q.id
                )));
            }
        }
    }
    if positives < 24 || negatives == 0 {
        return Err(CortexError::validation(format!(
            "trigram fixture needs >=24 positive and >=1 negative queries, found {positives}/{negatives}"
        )));
    }
    Ok(suite)
}

pub fn trigram_fixture_hash() -> String {
    full_hash(TRIGRAM_FIXTURE_JSON.as_bytes())
}

fn p95_ms(mut samples: Vec<f64>) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((samples.len() as f64 * 0.95).ceil() as usize)
        .saturating_sub(1)
        .min(samples.len() - 1);
    samples[idx]
}

fn trigram_metrics(
    suite: &TrigramFixtureSet,
    id_by_key: &HashMap<String, String>,
    results: &[Vec<crate::model::SearchHit>],
) -> TrigramMetrics {
    let mut positives = 0usize;
    let mut negatives = 0usize;
    let mut hits5 = 0usize;
    let mut mrr_sum = 0.0f64;
    let mut negatives_clean = 0usize;
    for (q, hits) in suite.queries.iter().zip(results.iter()) {
        if let Some(key) = &q.expected_key {
            positives += 1;
            if let Some(eid) = id_by_key.get(key)
                && let Some(idx) = hits.iter().position(|h| &h.node.id == eid)
            {
                let rank = idx + 1;
                if rank <= 5 {
                    hits5 += 1;
                    mrr_sum += 1.0 / rank as f64;
                }
            }
        } else {
            negatives += 1;
            let clean = hits.iter().all(|h| h.lexical <= 0.0)
                && q.must_not_include.iter().all(|key| {
                    id_by_key
                        .get(key)
                        .map(|bad| hits.iter().all(|h| &h.node.id != bad))
                        .unwrap_or(true)
                });
            if clean {
                negatives_clean += 1;
            }
        }
    }
    let denom = positives.max(1) as f64;
    TrigramMetrics {
        positives,
        negatives,
        recall_at_5: hits5 as f64 / denom,
        mrr: mrr_sum / denom,
        negatives_clean,
    }
}

/// Run the pre-registered trigram experiment on the frozen trigram fixture and
/// the frozen 14-query eval. `retrieval.trigram` stays off by default; kept is
/// true only when every gate passes.
pub fn run_trigram_eval() -> Result<TrigramEvalReport> {
    let suite = trigram_fixtures()?;
    let dir = std::env::temp_dir().join(format!("cortex-trigram-eval-{}", new_id("t")?));
    let result = (|| -> Result<TrigramEvalReport> {
        let paths = CorePaths::new(dir.join("data"));
        let store = Store::open(&paths)?;
        let ws = dir.join("workspace");
        fs::create_dir_all(&ws)?;
        let project = store.ensure_project_at(&ws)?;
        let mut id_by_key: HashMap<String, String> = HashMap::new();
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
        }
        let run_round = |trigram: bool| -> Result<(Vec<Vec<crate::model::SearchHit>>, Vec<f64>)> {
            store.set_setting_str("retrieval.trigram", if trigram { "true" } else { "false" })?;
            for q in &suite.queries {
                let _ = store.hybrid_search(&project.id, &q.query, None, 5)?;
            }
            let mut first: Vec<Vec<crate::model::SearchHit>> =
                Vec::with_capacity(suite.queries.len());
            let mut samples: Vec<f64> = Vec::new();
            for round in 0..5 {
                for q in &suite.queries {
                    let started = Instant::now();
                    let hits = store.hybrid_search(&project.id, &q.query, None, 5)?;
                    let elapsed = started.elapsed().as_secs_f64() * 1000.0;
                    samples.push(elapsed);
                    if round == 0 {
                        first.push(hits);
                    }
                }
            }
            Ok((first, samples))
        };
        let (baseline_results, baseline_samples) = run_round(false)?;
        let (trigram_results, trigram_samples) = run_round(true)?;
        let baseline = trigram_metrics(&suite, &id_by_key, &baseline_results);
        let trigram = trigram_metrics(&suite, &id_by_key, &trigram_results);
        let baseline_p95_ms = p95_ms(baseline_samples);
        let trigram_p95_ms = p95_ms(trigram_samples);
        let p95_regression_pct = if baseline_p95_ms > 0.0 {
            (trigram_p95_ms - baseline_p95_ms) / baseline_p95_ms * 100.0
        } else {
            0.0
        };
        let db_path = paths.root.join("cortex.db");
        let _ = store
            .conn()
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        let db_bytes_with_trigram = fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
        store.conn().execute_batch("DELETE FROM node_fts_tri;")?;
        store
            .conn()
            .execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")?;
        let db_bytes_without_trigram = fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
        let db_growth_pct = if db_bytes_without_trigram > 0 {
            (db_bytes_with_trigram as f64 - db_bytes_without_trigram as f64)
                / db_bytes_without_trigram as f64
                * 100.0
        } else {
            0.0
        };
        let frozen = run_eval_variant_flags(false, true)?;
        let frozen_hash = frozen.fixture_hash.clone();
        let recall_gain = trigram.recall_at_5 - baseline.recall_at_5;
        let mrr_gain = trigram.mrr - baseline.mrr;
        let recall_gate = recall_gain + 1e-9 >= TRIGRAM_RECALL_GAIN_MIN;
        let mrr_gate = mrr_gain + 1e-9 >= TRIGRAM_MRR_GAIN_MIN;
        let negative_gate = trigram.negatives_clean >= baseline.negatives_clean;
        let frozen_gate =
            frozen.queries == 14 && frozen.passed == 14 && frozen_hash == fixture_hash();
        let latency_gate = p95_regression_pct <= TRIGRAM_P95_GROWTH_PCT_MAX;
        let db_growth_gate = db_growth_pct <= TRIGRAM_DB_GROWTH_PCT_MAX;
        let kept = recall_gate
            && mrr_gate
            && negative_gate
            && frozen_gate
            && latency_gate
            && db_growth_gate;
        let note = format!(
            "baseline Recall@5 {:.3}, MRR {:.3}; trigram Recall@5 {:.3}, MRR {:.3}; gains {:.3}/{:.3} (gates >= {:.2}/{:.2}); p95 {:.3}->{:.3} ms ({:+.1}% gate <={:.0}%); DB growth {:+.1}% (gate <={:.0}%); frozen {}/{} hash {}; negatives {}/{} vs {}/{}; kept={} (flag retrieval.trigram stays off by default)",
            baseline.recall_at_5,
            baseline.mrr,
            trigram.recall_at_5,
            trigram.mrr,
            recall_gain,
            mrr_gain,
            TRIGRAM_RECALL_GAIN_MIN,
            TRIGRAM_MRR_GAIN_MIN,
            baseline_p95_ms,
            trigram_p95_ms,
            p95_regression_pct,
            TRIGRAM_P95_GROWTH_PCT_MAX,
            db_growth_pct,
            TRIGRAM_DB_GROWTH_PCT_MAX,
            frozen.passed,
            frozen.queries,
            frozen_hash,
            trigram.negatives_clean,
            trigram.negatives,
            baseline.negatives_clean,
            baseline.negatives,
            kept
        );
        Ok(TrigramEvalReport {
            fixture_version: TRIGRAM_FIXTURE_VERSION.into(),
            fixture_hash: trigram_fixture_hash(),
            nodes: suite.nodes.len(),
            queries: suite.queries.len(),
            baseline,
            trigram,
            recall_gain,
            mrr_gain,
            baseline_p95_ms,
            trigram_p95_ms,
            p95_regression_pct,
            db_bytes_with_trigram,
            db_bytes_without_trigram,
            db_growth_pct,
            frozen_passed: frozen.passed,
            frozen_queries: frozen.queries,
            frozen_hash,
            recall_gate,
            mrr_gate,
            negative_gate,
            frozen_gate,
            latency_gate,
            db_growth_gate,
            kept,
            note,
        })
    })();
    let _ = fs::remove_dir_all(&dir);
    result
}

fn run_eval_variant_flags(rrf_enabled: bool, trigram_enabled: bool) -> Result<EvalReport> {
    let started = Instant::now();
    let suite = eval_fixtures()?;
    let dir = std::env::temp_dir().join(format!("cortex-eval-{}", new_id("t")?));
    let result = (|| -> Result<EvalReport> {
        let paths = CorePaths::new(dir.join("data"));
        let store = Store::open(&paths)?;
        store.set_setting_str("retrieval.rrf", if rrf_enabled { "true" } else { "false" })?;
        store.set_setting_str(
            "retrieval.trigram",
            if trigram_enabled { "true" } else { "false" },
        )?;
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

// ---------------------------------------------------------------------------
// R12 agent-loop evaluation harness (deterministic, local-only)
// ---------------------------------------------------------------------------

/// Default seed for the built-in agent-loop fixture workflow.
pub const AGENT_LOOP_DEFAULT_SEED: u64 = 0xC0DE_2026;

/// Configuration for [`run_agent_loop_eval`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AgentLoopConfig {
    pub trials: u32,
    pub bootstrap_resamples: usize,
    pub seed: u64,
}

impl Default for AgentLoopConfig {
    fn default() -> Self {
        Self {
            trials: 3,
            bootstrap_resamples: 10_000,
            seed: AGENT_LOOP_DEFAULT_SEED,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentLoopScenario {
    EditPass,
    EditRollback,
    CaptureReview,
    PlanOnly,
    ReadOnly,
}

impl AgentLoopScenario {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::EditPass => "edit_pass",
            Self::EditRollback => "edit_rollback",
            Self::CaptureReview => "capture_review",
            Self::PlanOnly => "plan_only",
            Self::ReadOnly => "read_only",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentLoopEdit {
    #[serde(default, alias = "path")]
    pub file: String,
    pub old: String,
    pub new: String,
    #[serde(default)]
    pub symbol: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentLoopTask {
    pub id: String,
    pub group: String,
    pub prompt: String,
    #[serde(default)]
    pub focus_file: Option<String>,
    pub files: BTreeMap<String, String>,
    #[serde(default)]
    pub memory: Vec<RememberInput>,
    pub scenario: AgentLoopScenario,
    #[serde(default)]
    pub edit: Option<AgentLoopEdit>,
    #[serde(default)]
    pub legacy_calls: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentLoopTrial {
    pub id: String,
    pub group: String,
    pub trial: u32,
    pub seed: u64,
    pub success: bool,
    pub tool_calls: usize,
    pub legacy_calls: usize,
    pub estimated_tokens: usize,
    pub wall_ms: u64,
    pub errors: Vec<String>,
    pub approvals: usize,
    pub rollback_ok: Option<bool>,
    pub reasons: Vec<String>,
    pub failures: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentLoopTaskResult {
    pub id: String,
    pub group: String,
    pub scenario: AgentLoopScenario,
    pub prompt: String,
    pub focus_file: Option<String>,
    pub success: bool,
    pub trials: Vec<AgentLoopTrial>,
    pub tool_calls: usize,
    pub legacy_calls: usize,
    pub estimated_tokens: usize,
    pub wall_ms: u64,
    pub errors: Vec<String>,
    pub approvals: usize,
    pub rollback_ok: Option<bool>,
    pub reasons: Vec<String>,
    pub failures: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PairedDiff {
    pub mean: Option<f64>,
    pub ci_low: Option<f64>,
    pub ci_high: Option<f64>,
    pub clusters: usize,
    pub resamples: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentLoopReport {
    pub fixture_hash: String,
    pub tasks: usize,
    pub trials: usize,
    pub all_passed: bool,
    pub success_rate: f64,
    pub total_tool_calls: usize,
    pub legacy_tool_calls: usize,
    /// `(legacyCalls - toolCalls) / legacyCalls`; `None` when the baseline
    /// denominator is zero, so no ratio is invented.
    pub tool_call_reduction: Option<f64>,
    pub paired_diff: PairedDiff,
    /// Always `None`: this local harness has no host/model token accounting.
    pub host_reported_tokens: Option<u64>,
    /// Always `None`: this local harness has no host/model turn accounting.
    pub host_reported_turns: Option<u64>,
    pub results: Vec<AgentLoopTaskResult>,
    pub note: String,
}

/// Parse and validate a JSONL agent-loop fixture.
pub fn parse_agent_loop_fixture(raw: &str) -> Result<Vec<AgentLoopTask>> {
    let mut tasks = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let task: AgentLoopTask = serde_json::from_str(line).map_err(|e| {
            CortexError::validation(format!(
                "agent loop fixture line {} is invalid: {e}",
                idx + 1
            ))
        })?;
        tasks.push(task);
    }
    validate_agent_loop_tasks(tasks)
}

fn validate_agent_loop_tasks(tasks: Vec<AgentLoopTask>) -> Result<Vec<AgentLoopTask>> {
    if !(20..=30).contains(&tasks.len()) {
        return Err(CortexError::validation(format!(
            "agent loop fixture must contain 20-30 tasks, found {}",
            tasks.len()
        )));
    }
    let mut ids = BTreeSet::new();
    let mut groups = BTreeSet::new();
    for task in &tasks {
        let id = task.id.trim();
        if id.is_empty() || !ids.insert(id.to_string()) {
            return Err(CortexError::validation(format!(
                "agent loop fixture has an empty or duplicate task id '{}'",
                task.id
            )));
        }
        let group = task.group.trim();
        if group.is_empty() {
            return Err(CortexError::validation(format!(
                "agent loop fixture '{}' has an empty group",
                task.id
            )));
        }
        groups.insert(group.to_string());
        if task.prompt.trim().is_empty() {
            return Err(CortexError::validation(format!(
                "agent loop fixture '{}' has an empty prompt",
                task.id
            )));
        }
        if let Some(focus) = &task.focus_file
            && (focus.trim().is_empty() || !fixture_path_ok(focus))
        {
            return Err(CortexError::validation(format!(
                "agent loop fixture '{}' has an invalid focusFile '{focus}'",
                task.id
            )));
        }
        if task.files.is_empty() {
            return Err(CortexError::validation(format!(
                "agent loop fixture '{}' has no files",
                task.id
            )));
        }
        for (path, content) in &task.files {
            if !fixture_path_ok(path) {
                return Err(CortexError::validation(format!(
                    "agent loop fixture '{}' has an invalid workspace-relative path '{path}'",
                    task.id
                )));
            }
            if content.trim().is_empty() {
                return Err(CortexError::validation(format!(
                    "agent loop fixture '{}' file '{path}' is empty",
                    task.id
                )));
            }
        }
        if task.legacy_calls == 0 {
            return Err(CortexError::validation(format!(
                "agent loop fixture '{}' must set legacyCalls > 0",
                task.id
            )));
        }
        for (mi, memory) in task.memory.iter().enumerate() {
            if memory.title.trim().is_empty() || memory.content.trim().is_empty() {
                return Err(CortexError::validation(format!(
                    "agent loop fixture '{}' memory #{} needs non-empty title and content",
                    task.id,
                    mi + 1
                )));
            }
        }
        match task.scenario {
            AgentLoopScenario::EditPass | AgentLoopScenario::EditRollback => {
                let Some(edit) = &task.edit else {
                    return Err(CortexError::validation(format!(
                        "agent loop fixture '{}' scenario {} requires an edit block",
                        task.id,
                        task.scenario.as_str()
                    )));
                };
                if edit.file.trim().is_empty() || !fixture_path_ok(&edit.file) {
                    return Err(CortexError::validation(format!(
                        "agent loop fixture '{}' edit has an invalid file '{}'",
                        task.id, edit.file
                    )));
                }
                let Some(original) = task.files.get(&edit.file) else {
                    return Err(CortexError::validation(format!(
                        "agent loop fixture '{}' edit targets unknown file '{}'",
                        task.id, edit.file
                    )));
                };
                if edit.old.trim().is_empty() || edit.new.trim().is_empty() {
                    return Err(CortexError::validation(format!(
                        "agent loop fixture '{}' edit needs non-empty old and new text",
                        task.id
                    )));
                }
                if edit.old == edit.new {
                    return Err(CortexError::validation(format!(
                        "agent loop fixture '{}' edit old and new text are identical",
                        task.id
                    )));
                }
                let occurrences = original.matches(&edit.old).count();
                if occurrences != 1 {
                    return Err(CortexError::validation(format!(
                        "agent loop fixture '{}' edit old text must occur exactly once in '{}' (found {occurrences})",
                        task.id, edit.file
                    )));
                }
                let idx = original.find(&edit.old).unwrap_or(0);
                let end = idx + edit.old.len();
                let starts_line = idx == 0 || original.as_bytes()[idx - 1] == b'\n';
                let ends_line = end == original.len() || original.as_bytes()[end] == b'\n';
                if !starts_line
                    || !ends_line
                    || edit.old.ends_with('\n')
                    || edit.old.ends_with('\r')
                {
                    return Err(CortexError::validation(format!(
                        "agent loop fixture '{}' edit old text must start and end on line boundaries",
                        task.id
                    )));
                }
                if let Some(symbol) = &edit.symbol
                    && symbol.trim().is_empty()
                {
                    return Err(CortexError::validation(format!(
                        "agent loop fixture '{}' edit symbol must not be empty",
                        task.id
                    )));
                }
            }
            AgentLoopScenario::CaptureReview
            | AgentLoopScenario::PlanOnly
            | AgentLoopScenario::ReadOnly => {}
        }
    }
    if groups.len() < 3 {
        return Err(CortexError::validation(format!(
            "agent loop fixture must contain at least 3 groups for cluster bootstrap, found {}",
            groups.len()
        )));
    }
    Ok(tasks)
}

fn fixture_path_ok(path: &str) -> bool {
    let path = path.trim();
    if path.is_empty() || path.contains('\0') || path.contains('\\') {
        return false;
    }
    let p = Path::new(path);
    !p.is_absolute() && p.components().all(|c| matches!(c, Component::Normal(_)))
}

/// Parse and validate the embedded `evals/agent_loop.jsonl` fixture.
pub fn agent_loop_fixture() -> Result<Vec<AgentLoopTask>> {
    parse_agent_loop_fixture(AGENT_LOOP_FIXTURE_JSON)
}

/// Stable hash of the embedded agent-loop fixture bytes.
pub fn agent_loop_fixture_hash() -> String {
    full_hash(AGENT_LOOP_FIXTURE_JSON.as_bytes())
}

/// Run the built-in agent-loop eval with default settings.
pub fn run_builtin_agent_loop_eval() -> Result<AgentLoopReport> {
    run_agent_loop_eval(&AgentLoopConfig::default())
}

fn derive_trial_seed(base: u64, task_idx: usize, trial: u32) -> u64 {
    let mut z = base
        ^ (task_idx as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (trial as u64 + 1).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

struct AgentLcg(u64);

impl AgentLcg {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }
}

/// Generic whole-cluster bootstrap mean with a 95% percentile interval.
/// Each inner slice is one whole cluster. Clusters are resampled as units with
/// replacement for exactly `resamples` draws using a fixed LCG; the point
/// estimate is the mean over every value in every cluster. When there are no
/// values (or zero resamples / zero clusters) the estimate fields are honestly
/// `None`.
pub fn cluster_bootstrap_mean(clusters: &[Vec<f64>], resamples: usize, seed: u64) -> PairedDiff {
    let total: usize = clusters.iter().map(Vec::len).sum();
    let clusters_n = clusters.len();
    if total == 0 || resamples == 0 || clusters_n == 0 {
        return PairedDiff {
            mean: None,
            ci_low: None,
            ci_high: None,
            clusters: clusters_n,
            resamples,
        };
    }
    let sum: f64 = clusters.iter().flatten().sum();
    let mean = sum / total as f64;
    let mut rng = AgentLcg::new(seed);
    let mut replicates = Vec::with_capacity(resamples);
    for _ in 0..resamples {
        let mut draw_sum = 0.0f64;
        let mut draw_n = 0usize;
        for _ in 0..clusters_n {
            let pick = (rng.next() % clusters_n as u64) as usize;
            for value in &clusters[pick] {
                draw_sum += *value;
                draw_n += 1;
            }
        }
        replicates.push(if draw_n == 0 {
            mean
        } else {
            draw_sum / draw_n as f64
        });
    }
    replicates.sort_by(f64::total_cmp);
    let last = replicates.len().saturating_sub(1);
    let low_idx = ((0.025 * last as f64).round() as usize).min(last);
    let high_idx = ((0.975 * last as f64).round() as usize).min(last);
    PairedDiff {
        mean: Some(mean),
        ci_low: Some(replicates[low_idx]),
        ci_high: Some(replicates[high_idx]),
        clusters: clusters_n,
        resamples,
    }
}

/// Per-group cluster bootstrap for paired `legacyCalls - toolCalls` deltas.
/// Each inner slice is one whole cluster (group). Clusters are resampled as
/// units with replacement for exactly `resamples` draws using a fixed LCG;
/// the 95% interval is the percentile interval of the replicate means. When
/// there are no deltas (or zero resamples) the result is honestly `None`.
pub fn cluster_bootstrap_paired_diff(
    clusters: &[Vec<f64>],
    resamples: usize,
    seed: u64,
) -> PairedDiff {
    cluster_bootstrap_mean(clusters, resamples, seed)
}

/// `(legacy - actual) / legacy`, or `None` when `legacy == 0`.
pub fn tool_call_reduction(legacy: usize, actual: usize) -> Option<f64> {
    if legacy == 0 {
        None
    } else {
        Some((legacy as f64 - actual as f64) / legacy as f64)
    }
}

/// Execute every fixture task for `config.trials` isolated trials and return a
/// deterministic report. No host model/LLM is invoked; see `note`.
pub fn run_agent_loop_eval(config: &AgentLoopConfig) -> Result<AgentLoopReport> {
    if config.trials == 0 {
        return Err(CortexError::validation(
            "agent loop eval config: trials must be >= 1",
        ));
    }
    if config.bootstrap_resamples == 0 {
        return Err(CortexError::validation(
            "agent loop eval config: bootstrapResamples must be >= 1",
        ));
    }
    let tasks = agent_loop_fixture()?;
    let fixture_hash = agent_loop_fixture_hash();
    let mut results = Vec::with_capacity(tasks.len());
    for (task_idx, task) in tasks.iter().enumerate() {
        let mut trial_results = Vec::with_capacity(config.trials as usize);
        for trial in 0..config.trials {
            let seed = derive_trial_seed(config.seed, task_idx, trial);
            trial_results.push(run_agent_loop_trial(task, trial, seed));
        }
        let success = trial_results.iter().all(|t| t.success);
        let tool_calls = trial_results.iter().map(|t| t.tool_calls).sum();
        let legacy_calls = trial_results.iter().map(|t| t.legacy_calls).sum();
        let estimated_tokens = trial_results.iter().map(|t| t.estimated_tokens).sum();
        let wall_ms = trial_results.iter().map(|t| t.wall_ms).sum();
        let approvals = trial_results.iter().map(|t| t.approvals).sum();
        let rollback_ok = if trial_results.iter().all(|t| t.rollback_ok.is_some()) {
            Some(trial_results.iter().all(|t| t.rollback_ok == Some(true)))
        } else {
            None
        };
        let mut errors = Vec::new();
        let mut reasons = Vec::new();
        let mut failures = Vec::new();
        for t in &trial_results {
            errors.extend(t.errors.iter().cloned());
            reasons.extend(t.reasons.iter().cloned());
            failures.extend(t.failures.iter().cloned());
        }
        results.push(AgentLoopTaskResult {
            id: task.id.clone(),
            group: task.group.clone(),
            scenario: task.scenario,
            prompt: task.prompt.clone(),
            focus_file: task.focus_file.clone(),
            success,
            trials: trial_results,
            tool_calls,
            legacy_calls,
            estimated_tokens,
            wall_ms,
            errors,
            approvals,
            rollback_ok,
            reasons,
            failures,
        });
    }

    let total_runs: usize = results.iter().map(|r| r.trials.len()).sum();
    let success_count: usize = results
        .iter()
        .flat_map(|r| r.trials.iter())
        .filter(|t| t.success)
        .count();
    let success_rate = if total_runs == 0 {
        0.0
    } else {
        success_count as f64 / total_runs as f64
    };
    let total_tool_calls: usize = results.iter().map(|r| r.tool_calls).sum();
    let legacy_tool_calls: usize = results.iter().map(|r| r.legacy_calls).sum();
    let mut cluster_map: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for task_result in &results {
        for trial in &task_result.trials {
            let delta = trial.legacy_calls as f64 - trial.tool_calls as f64;
            cluster_map
                .entry(task_result.group.clone())
                .or_default()
                .push(delta);
        }
    }
    let clusters: Vec<Vec<f64>> = cluster_map.into_values().collect();
    let paired_diff = cluster_bootstrap_paired_diff(
        &clusters,
        config.bootstrap_resamples,
        config.seed ^ 0x9E37_79B9_7F4A_7C15,
    );
    let note = "Deterministic local-only scripted agent-loop eval: no host model or LLM is called; hostReportedTokens and hostReportedTurns are None (not observed); estimatedTokens is a local character-based estimate (util::estimate_tokens, about chars/4 for Latin text, script-weighted for other scripts) over returned tool text/report payloads, not observed or billed usage, and must not be reported as savings; legacyCalls is a static per-task baseline from the fixture, not a measured legacy run; verification results are scripted records via task_finish, not executed builds/tests; pairedDiff is a per-group cluster bootstrap 95% percentile interval of legacyCalls - toolCalls (whole groups resampled with replacement); seeded fixture setup and indexing are not counted in toolCalls.".to_string();

    Ok(AgentLoopReport {
        fixture_hash,
        tasks: results.len(),
        trials: config.trials as usize,
        all_passed: total_runs > 0 && success_count == total_runs,
        success_rate,
        total_tool_calls,
        legacy_tool_calls,
        tool_call_reduction: tool_call_reduction(legacy_tool_calls, total_tool_calls),
        paired_diff,
        host_reported_tokens: None,
        host_reported_turns: None,
        results,
        note,
    })
}

#[derive(Default)]
struct TrialRecorder {
    tool_calls: usize,
    estimated_tokens: usize,
    errors: Vec<String>,
    reasons: Vec<String>,
    failures: Vec<String>,
    approvals: usize,
    rollback_ok: Option<bool>,
}

impl TrialRecorder {
    fn note(&mut self, message: impl Into<String>) {
        self.reasons.push(message.into());
    }

    fn fail(&mut self, message: impl Into<String>) {
        self.failures.push(message.into());
    }

    fn error(&mut self, message: impl Into<String>) {
        self.errors.push(message.into());
    }

    fn record_text_tokens(&mut self, text: &str) {
        self.estimated_tokens += estimate_tokens(text);
    }
}

fn run_agent_loop_trial(task: &AgentLoopTask, trial: u32, seed: u64) -> AgentLoopTrial {
    let started = Instant::now();
    let mut rec = TrialRecorder::default();
    if let Err(e) = run_trial_workflow(task, seed, &mut rec) {
        rec.error(format!("trial setup/workflow error: {e}"));
    }
    let success = rec.errors.is_empty() && rec.failures.is_empty();
    AgentLoopTrial {
        id: task.id.clone(),
        group: task.group.clone(),
        trial,
        seed,
        success,
        tool_calls: rec.tool_calls,
        legacy_calls: task.legacy_calls,
        estimated_tokens: rec.estimated_tokens,
        wall_ms: started.elapsed().as_millis().min(u64::MAX as u128) as u64,
        errors: rec.errors,
        approvals: rec.approvals,
        rollback_ok: rec.rollback_ok,
        reasons: rec.reasons,
        failures: rec.failures,
    }
}

fn run_trial_workflow(task: &AgentLoopTask, seed: u64, rec: &mut TrialRecorder) -> Result<()> {
    rec.note(format!("trial seed {seed}"));
    let dir = tempfile::tempdir()?;
    let ws = dir.path().join("workspace");
    fs::create_dir_all(&ws)?;
    for (rel, content) in &task.files {
        let full = ws.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(full, content)?;
    }
    let store = Store::open(&CorePaths::new(dir.path().join("data")))?;
    let project = store.ensure_project_at(&ws)?;
    let pid = project.id;

    // Fixture setup: seed approved memories before any capture.review toggle.
    for (idx, memory) in task.memory.iter().enumerate() {
        match store.remember(&pid, memory.clone()) {
            Ok(outcome) => {
                if outcome.review_state == "pending" {
                    rec.fail("seeded fixture memory unexpectedly landed in review");
                }
                rec.note(format!("seeded memory #{} [{}]", idx + 1, outcome.node.id));
            }
            Err(e) => rec.error(format!("seed memory #{} failed: {e}", idx + 1)),
        }
    }

    // Fixture setup: index supported code files when present.
    if task.files.keys().any(|p| is_supported_code_path(p)) {
        match store.index_code(&pid) {
            Ok(rep) => rec.note(format!(
                "code index: {} indexed, {} symbols, {} edges",
                rep.indexed_files, rep.symbols, rep.edges
            )),
            Err(e) => rec.error(format!("index_code failed: {e}")),
        }
    }

    let initial_ws = snapshot_tree(&ws)?;
    if direct_task_start(&store, &pid, task, rec).is_none() {
        return Ok(());
    }
    let after_start = snapshot_tree(&ws)?;
    if after_start != initial_ws {
        rec.fail("task_start mutated workspace files");
    }

    match task.scenario {
        AgentLoopScenario::EditPass => {
            let Some(edit) = &task.edit else {
                rec.fail("edit_pass task has no edit block");
                return Ok(());
            };
            if !run_plan_mcp(&store, &pid, task, rec) {
                return Ok(());
            }
            let input = match line_edit_input(&ws, edit, rec)? {
                Some(input) => input,
                None => return Ok(()),
            };
            let original = task.files.get(&edit.file).cloned().unwrap_or_default();
            if !apply_code_edit(&store, &pid, &input, rec) {
                return Ok(());
            }
            let after = fs::read_to_string(ws.join(&edit.file))?;
            if after == original || !after.contains(&edit.new) {
                rec.fail(format!(
                    "edited file '{}' does not contain the expected new text",
                    edit.file
                ));
            } else {
                rec.note(format!("edited file '{}' contains new text", edit.file));
            }
            let memory = RememberInput {
                kind: Some("fact".into()),
                title: format!("agent loop {} verification passed", task.id),
                content: format!(
                    "Scripted local eval task {} edited {} successfully.",
                    task.id, edit.file
                ),
                file_path: Some(edit.file.clone()),
                ..Default::default()
            };
            let opts = TaskFinishOptions {
                name: Some("agent_loop_edit_check".into()),
                result: Some("pass".into()),
                command: Some("scripted:cargo test".into()),
                notes: Some("scripted local eval verification".into()),
                memories: vec![memory],
                ..Default::default()
            };
            let Some(finish) = direct_task_finish(&store, &pid, opts, rec) else {
                return Ok(());
            };
            if finish.verification_result.as_deref() != Some("pass") {
                rec.fail("task_finish did not record verification result pass");
            } else {
                rec.note("task_finish recorded verification pass");
            }
            if finish.remembered == 0 {
                rec.fail("task_finish did not remember the verification memory");
            }
            if finish.remember_pending != 0 {
                rec.fail("unexpected pending review item without capture.review");
            }
        }
        AgentLoopScenario::EditRollback => {
            let Some(edit) = &task.edit else {
                rec.fail("edit_rollback task has no edit block");
                return Ok(());
            };
            if !run_plan_mcp(&store, &pid, task, rec) {
                return Ok(());
            }
            let Some(checkpoint_id) =
                create_checkpoint_mcp(&store, &pid, &format!("agent-loop {}", task.id), rec)
            else {
                return Ok(());
            };
            let input = match line_edit_input(&ws, edit, rec)? {
                Some(input) => input,
                None => return Ok(()),
            };
            let original = task.files.get(&edit.file).cloned().unwrap_or_default();
            if !apply_code_edit(&store, &pid, &input, rec) {
                return Ok(());
            }
            let after_edit = fs::read_to_string(ws.join(&edit.file))?;
            let edit_changed = after_edit != original && after_edit.contains(&edit.new);
            if !edit_changed {
                rec.fail(format!(
                    "edit_rollback edit did not mutate '{}' before rollback",
                    edit.file
                ));
            }
            let memory = RememberInput {
                kind: Some("dead_end".into()),
                title: format!("agent loop {} failed edit reverted", task.id),
                content: format!(
                    "Attempted edit in {} failed scripted verification and was reverted from checkpoint {checkpoint_id}.",
                    edit.file
                ),
                file_path: Some(edit.file.clone()),
                ..Default::default()
            };
            let opts = TaskFinishOptions {
                name: Some("agent_loop_rollback_check".into()),
                result: Some("fail".into()),
                checkpoint_id: Some(checkpoint_id.clone()),
                command: Some("scripted:cargo test".into()),
                notes: Some("scripted failing verification to exercise auto-rollback".into()),
                memories: vec![memory],
                ..Default::default()
            };
            let Some(finish) = direct_task_finish(&store, &pid, opts, rec) else {
                return Ok(());
            };
            let restored_text = fs::read_to_string(ws.join(&edit.file)).unwrap_or_default();
            let restored = restored_text == original;
            let rollback_ok = edit_changed && restored;
            rec.rollback_ok = Some(rollback_ok);
            if !restored {
                rec.fail(format!(
                    "rollback did not restore '{}' to initial content",
                    edit.file
                ));
            } else {
                rec.note(format!(
                    "checkpoint {checkpoint_id} restored '{}' to initial content",
                    edit.file
                ));
            }
            if !rollback_ok {
                rec.fail("rollbackOk is false");
            }
            if finish.verification_result.as_deref() != Some("fail") {
                rec.fail("task_finish did not record verification result fail");
            } else {
                rec.note("task_finish recorded verification fail with checkpoint");
            }
        }
        AgentLoopScenario::CaptureReview => {
            store.set_setting_str("capture.review", "true")?;
            rec.note("capture.review enabled before task_finish");
            let marker: String = task
                .id
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect::<String>()
                .to_ascii_lowercase();
            let marker = format!("capturemarker{marker}");
            let memory = RememberInput {
                kind: Some("note".into()),
                title: format!("Pending capture {marker}"),
                content: format!(
                    "Candidate note requires human review ({marker}): {}",
                    task.prompt
                ),
                file_path: task.focus_file.clone(),
                ..Default::default()
            };
            let opts = TaskFinishOptions {
                memories: vec![memory],
                notes: None,
                ..Default::default()
            };
            let Some(finish) = direct_task_finish(&store, &pid, opts, rec) else {
                return Ok(());
            };
            if finish.remember_pending < 1 || finish.memory_ids.is_empty() {
                rec.fail("capture_review task_finish did not leave a pending capture");
            }
            let pending_count = store.review_counts(&pid)?.pending.max(0) as usize;
            rec.approvals = pending_count;
            if pending_count < 1 {
                rec.fail("review queue has no pending capture requiring approval");
            }
            let queue = store.review_queue(&pid, Some("pending"), None, 100)?;
            let in_queue = queue
                .iter()
                .any(|item| finish.memory_ids.contains(&item.node.id));
            if !in_queue {
                rec.fail("captured memory is not present in the pending review queue");
            }
            match mcp_call(
                &store,
                &pid,
                "search",
                json!({ "query": marker, "limit": 10 }),
                rec,
            ) {
                Ok((text, resp)) => {
                    let leaked_structured = resp
                        .pointer("/structuredContent/hits")
                        .and_then(Value::as_array)
                        .map(|hits| {
                            hits.iter().any(|h| {
                                h.get("id")
                                    .and_then(Value::as_str)
                                    .is_some_and(|id| finish.memory_ids.iter().any(|m| m == id))
                            })
                        })
                        .unwrap_or(false);
                    let leaked_text = finish.memory_ids.iter().any(|id| text.contains(id));
                    if leaked_structured || leaked_text {
                        rec.fail("pending capture leaked into MCP search results");
                    } else {
                        rec.note("pending capture is hidden from recall/search");
                    }
                }
                Err(()) => return Ok(()),
            }
        }
        AgentLoopScenario::PlanOnly | AgentLoopScenario::ReadOnly => {
            let db_before = table_counts(&store)?;
            let plan_ok = run_plan_mcp(&store, &pid, task, rec);
            let after_plan = snapshot_tree(&ws)?;
            let db_after = table_counts(&store)?;
            if after_plan != initial_ws {
                rec.fail("plan/read-only workflow mutated workspace files");
            } else {
                rec.note("workspace files unchanged");
            }
            if db_after != db_before {
                rec.fail("code plan mutated database rows");
            } else {
                rec.note("code plan left database row counts unchanged");
            }
            if !plan_ok {
                rec.fail("code plan did not return non-empty output");
            }
        }
    }
    Ok(())
}

fn direct_task_start(
    store: &Store,
    pid: &str,
    task: &AgentLoopTask,
    rec: &mut TrialRecorder,
) -> Option<crate::task::TaskStartReport> {
    rec.tool_calls += 1;
    let opts = TaskStartOptions {
        task: task.prompt.clone(),
        budget_tokens: 0,
        focus_files: task.focus_file.iter().cloned().collect(),
        preview: false,
    };
    match store.task_start(pid, &opts) {
        Ok(report) => {
            rec.record_text_tokens(&report.text);
            if !report.sections_failed.is_empty() {
                rec.error(format!(
                    "task_start sections failed: {}",
                    report.sections_failed.join(", ")
                ));
            }
            rec.note(format!(
                "task_start pack items={} packTokensEst={}",
                report.pack_items, report.pack_tokens_est
            ));
            Some(report)
        }
        Err(e) => {
            rec.error(format!("task_start failed: {e}"));
            None
        }
    }
}

fn direct_task_finish(
    store: &Store,
    pid: &str,
    opts: TaskFinishOptions,
    rec: &mut TrialRecorder,
) -> Option<crate::task::TaskFinishReport> {
    rec.tool_calls += 1;
    match store.task_finish(pid, &opts) {
        Ok(report) => {
            rec.record_text_tokens(&report.text);
            if !report.sections_failed.is_empty() {
                rec.error(format!(
                    "task_finish sections failed: {}",
                    report.sections_failed.join(", ")
                ));
            }
            rec.note(format!(
                "task_finish verification={:?} remembered={} pending={}",
                report.verification_result, report.remembered, report.remember_pending
            ));
            Some(report)
        }
        Err(e) => {
            rec.error(format!("task_finish failed: {e}"));
            None
        }
    }
}

fn mcp_call(
    store: &Store,
    pid: &str,
    name: &str,
    args: Value,
    rec: &mut TrialRecorder,
) -> std::result::Result<(String, Value), ()> {
    rec.tool_calls += 1;
    let resp = call_tool(store, pid, name, Some(args));
    let text = resp
        .pointer("/content/0/text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    rec.record_text_tokens(&text);
    let is_error = resp
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if is_error {
        rec.error(format!(
            "mcp {name} error: {}",
            truncate_chars(&text.replace('\n', " "), 200)
        ));
        Err(())
    } else {
        Ok((text, resp))
    }
}

fn run_plan_mcp(store: &Store, pid: &str, task: &AgentLoopTask, rec: &mut TrialRecorder) -> bool {
    let target = plan_target(task);
    let args = json!({
        "action": "plan",
        "file": target,
        "task": task.prompt,
        "limit": 8
    });
    match mcp_call(store, pid, "code", args, rec) {
        Ok((text, _)) if !text.trim().is_empty() => {
            rec.note(format!(
                "code plan target={target} chars={}",
                text.chars().count()
            ));
            true
        }
        Ok(_) => {
            rec.fail(format!("code plan returned empty output for {target}"));
            false
        }
        Err(()) => false,
    }
}

fn create_checkpoint_mcp(
    store: &Store,
    pid: &str,
    label: &str,
    rec: &mut TrialRecorder,
) -> Option<String> {
    let args = json!({ "action": "create", "label": label });
    match mcp_call(store, pid, "checkpoint", args, rec) {
        Ok((text, _)) => {
            let id = text
                .split("checkpoint [")
                .nth(1)
                .and_then(|rest| rest.split(']').next())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if id.is_none() {
                rec.fail("checkpoint create response did not contain a checkpoint id");
            }
            id
        }
        Err(()) => None,
    }
}

fn line_edit_input(
    ws: &Path,
    edit: &AgentLoopEdit,
    rec: &mut TrialRecorder,
) -> Result<Option<CodeEditInput>> {
    let current = match fs::read_to_string(ws.join(&edit.file)) {
        Ok(text) => text,
        Err(e) => {
            rec.fail(format!("could not read '{}' before edit: {e}", edit.file));
            return Ok(None);
        }
    };
    let occurrences = current.matches(&edit.old).count();
    if occurrences != 1 {
        rec.fail(format!(
            "edit old text must occur exactly once in '{}' (found {occurrences})",
            edit.file
        ));
        return Ok(None);
    }
    let idx = current.find(&edit.old).unwrap_or(0);
    let end = idx + edit.old.len();
    if (idx > 0 && current.as_bytes()[idx - 1] != b'\n')
        || (end < current.len() && current.as_bytes()[end] != b'\n')
    {
        rec.fail(format!(
            "edit old text in '{}' is not line-aligned",
            edit.file
        ));
        return Ok(None);
    }
    let start_line = current[..idx].matches('\n').count() as u32 + 1;
    let end_line = start_line + edit.old.matches('\n').count() as u32;
    let sha = full_hash(current.as_bytes());
    Ok(Some(CodeEditInput {
        id: None,
        file: Some(edit.file.clone()),
        start_line: Some(start_line),
        end_line: Some(end_line),
        sha: Some(sha),
        new_text: edit.new.clone(),
    }))
}

fn apply_code_edit(
    store: &Store,
    pid: &str,
    input: &CodeEditInput,
    rec: &mut TrialRecorder,
) -> bool {
    if store.policy_require_preview() {
        rec.tool_calls += 1;
        let preview = match store.edit_code_checked(pid, std::slice::from_ref(input), true, None) {
            Ok(report) => report,
            Err(e) => {
                rec.error(format!("code edit preview failed: {e}"));
                return false;
            }
        };
        rec.record_text_tokens(&serde_json::to_string(&preview).unwrap_or_default());
        let Some(token) = preview.preview_token.clone() else {
            rec.fail("code edit preview did not return a preview token");
            return false;
        };
        rec.tool_calls += 1;
        match store.edit_code_checked(pid, std::slice::from_ref(input), false, Some(&token)) {
            Ok(report) => {
                rec.record_text_tokens(&serde_json::to_string(&report).unwrap_or_default());
                if report.edited_files.is_empty() {
                    rec.fail("code edit apply reported no edited files");
                    false
                } else {
                    rec.note(format!(
                        "code edit applied with preview token to {} file(s)",
                        report.edited_files.len()
                    ));
                    true
                }
            }
            Err(e) => {
                rec.error(format!("code edit apply failed: {e}"));
                false
            }
        }
    } else {
        let args = json!({
            "action": "edit",
            "edits": [{
                "file": input.file.clone(),
                "start_line": input.start_line,
                "end_line": input.end_line,
                "sha": input.sha.clone(),
                "new_text": input.new_text.clone()
            }]
        });
        match mcp_call(store, pid, "code", args, rec) {
            Ok((text, _)) => {
                if text.contains("edited ") {
                    rec.note(format!(
                        "code edit via MCP: {}",
                        truncate_chars(text.lines().next().unwrap_or("edited"), 120)
                    ));
                    true
                } else {
                    rec.fail("MCP code edit did not report edited files");
                    false
                }
            }
            Err(()) => false,
        }
    }
}

fn is_supported_code_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [
        ".rs", ".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", ".py", ".pyi",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

fn plan_target(task: &AgentLoopTask) -> String {
    if let Some(focus) = &task.focus_file
        && is_supported_code_path(focus)
    {
        return focus.clone();
    }
    if let Some((path, _)) = task.files.iter().find(|(p, _)| is_supported_code_path(p)) {
        return path.clone();
    }
    task.focus_file
        .clone()
        .or_else(|| task.files.keys().next().cloned())
        .unwrap_or_default()
}

fn snapshot_tree(root: &Path) -> Result<BTreeMap<String, String>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, String>) -> std::io::Result<()> {
        let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)?;
            if meta.is_dir() {
                walk(base, &path, out)?;
            } else if meta.is_file() {
                let rel = path
                    .strip_prefix(base)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                let bytes = fs::read(&path)?;
                out.insert(rel, String::from_utf8_lossy(&bytes).into_owned());
            }
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out)?;
    Ok(out)
}

fn table_counts(store: &Store) -> Result<Vec<(String, i64)>> {
    const TABLES: [&str; 11] = [
        "code_files",
        "code_symbols",
        "code_edges",
        "nodes",
        "edges",
        "review_items",
        "context_packs",
        "checkpoints",
        "checkpoint_files",
        "verifications",
        "savings_events",
    ];
    let mut out = Vec::with_capacity(TABLES.len());
    for table in TABLES {
        let count: i64 =
            store
                .conn()
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })?;
        out.push((table.to_string(), count));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// R13 evaluation coverage ledger + paired retrieval bootstrap
// ---------------------------------------------------------------------------

/// Closed set of coverage ledger statuses. Any other status is a validation
/// error so typos cannot silently disappear from denominators.
pub const COVERAGE_STATUSES: [&str; 4] = ["reported", "failed", "unrun", "withheld"];

/// Validate that `status` is one of [`COVERAGE_STATUSES`].
pub fn validate_coverage_status(status: &str) -> Result<()> {
    if COVERAGE_STATUSES.contains(&status) {
        Ok(())
    } else {
        Err(CortexError::validation(format!(
            "unknown coverage status '{status}' (expected one of: {})",
            COVERAGE_STATUSES.join(", ")
        )))
    }
}

/// One ledger row: a roster id plus its closed coverage status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverageLedgerEntry {
    pub id: String,
    pub status: String,
}

impl CoverageLedgerEntry {
    /// Build a ledger row after validating the status against the closed set.
    pub fn new(id: impl Into<String>, status: impl Into<String>) -> Result<Self> {
        let entry = Self {
            id: id.into(),
            status: status.into(),
        };
        validate_coverage_status(&entry.status)?;
        Ok(entry)
    }
}

/// Per-status counts over accounted (unique, roster-matching) ledger rows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverageCounts {
    pub reported: usize,
    pub failed: usize,
    pub unrun: usize,
    pub withheld: usize,
}

/// Result of checking a coverage ledger against a planned roster.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverageReport {
    pub roster_hash: String,
    pub ledger_hash: String,
    pub planned: usize,
    pub accounted: usize,
    pub missing: Vec<String>,
    pub unexpected: Vec<String>,
    pub duplicates: Vec<String>,
    pub counts: CoverageCounts,
    pub consistent: bool,
    pub primary_comparison_allowed: bool,
}

fn roster_ids_sorted_checked(roster_ids: &[String]) -> Result<Vec<String>> {
    if roster_ids.is_empty() {
        return Err(CortexError::validation("coverage roster must not be empty"));
    }
    let mut seen = BTreeSet::new();
    for id in roster_ids {
        if id.trim().is_empty() {
            return Err(CortexError::validation(
                "coverage roster contains an empty id",
            ));
        }
        if !seen.insert(id.clone()) {
            return Err(CortexError::validation(format!(
                "coverage roster contains duplicate id '{id}'"
            )));
        }
    }
    Ok(seen.into_iter().collect())
}

fn coverage_roster_hash(sorted_ids: &[String]) -> String {
    full_hash(sorted_ids.join("\n").as_bytes())
}

fn coverage_ledger_hash(ledger: &[CoverageLedgerEntry]) -> String {
    let mut pairs: Vec<(&str, &str)> = ledger
        .iter()
        .map(|entry| (entry.id.as_str(), entry.status.as_str()))
        .collect();
    pairs.sort_unstable();
    let canonical = pairs
        .iter()
        .map(|(id, status)| format!("{id}\t{status}"))
        .collect::<Vec<_>>()
        .join("\n");
    full_hash(canonical.as_bytes())
}

/// Check that a ledger accounts for every planned roster id exactly once.
///
/// `failed`, `unrun` and `withheld` rows remain accounted (and counted in
/// [`CoverageCounts`]) so they stay in denominators; `withheld` is visible in
/// `counts`. Missing ids, unexpected ledger ids and duplicate ledger ids (all
/// rows for a duplicated id are excluded regardless of status) make the report
/// inconsistent and set `primary_comparison_allowed = false`.
pub fn check_coverage(
    roster_ids: &[String],
    ledger: &[CoverageLedgerEntry],
) -> Result<CoverageReport> {
    let roster_sorted = roster_ids_sorted_checked(roster_ids)?;
    for entry in ledger {
        validate_coverage_status(&entry.status)?;
    }
    let planned = roster_sorted.len();
    let mut rows_by_id: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for entry in ledger {
        rows_by_id
            .entry(entry.id.as_str())
            .or_default()
            .push(entry.status.as_str());
    }

    let mut missing = Vec::new();
    let mut unexpected = Vec::new();
    let mut duplicates = Vec::new();
    let mut counts = CoverageCounts::default();
    let mut accounted = 0usize;

    for id in &roster_sorted {
        match rows_by_id.get(id.as_str()) {
            None => missing.push(id.clone()),
            Some(statuses) if statuses.len() > 1 => duplicates.push(id.clone()),
            Some(statuses) => {
                let status = statuses[0];
                accounted += 1;
                match status {
                    "reported" => counts.reported += 1,
                    "failed" => counts.failed += 1,
                    "unrun" => counts.unrun += 1,
                    "withheld" => counts.withheld += 1,
                    _ => unreachable!("status validated above"),
                }
            }
        }
    }
    for (id, statuses) in &rows_by_id {
        if !roster_sorted.iter().any(|planned_id| planned_id == id) {
            unexpected.push((*id).to_string());
            if statuses.len() > 1 {
                duplicates.push((*id).to_string());
            }
        }
    }
    missing.sort();
    unexpected.sort();
    duplicates.sort();

    let consistent = missing.is_empty()
        && unexpected.is_empty()
        && duplicates.is_empty()
        && accounted == planned;
    Ok(CoverageReport {
        roster_hash: coverage_roster_hash(&roster_sorted),
        ledger_hash: coverage_ledger_hash(ledger),
        planned,
        accounted,
        missing,
        unexpected,
        duplicates,
        counts,
        consistent,
        primary_comparison_allowed: consistent,
    })
}

/// One cell of a paired coverage split: count of common ids with `(a_status,
/// b_status)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedCoverageCell {
    pub a_status: String,
    pub b_status: String,
    pub count: usize,
}

/// Deterministic paired comparison of two coverage ledgers on the same roster.
/// Common ids are grouped by status pair (including `failed`, `unrun` and
/// `withheld`); only unique roster-matching slots participate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedCoverage {
    pub common: Vec<String>,
    pub only_a: Vec<String>,
    pub only_b: Vec<String>,
    pub cells: Vec<PairedCoverageCell>,
    pub consistent: bool,
}

fn unique_status<'a>(
    rows_by_id: &BTreeMap<&'a str, Vec<&'a str>>,
    id: &str,
) -> (usize, Option<&'a str>) {
    match rows_by_id.get(id) {
        None => (0, None),
        Some(statuses) if statuses.len() == 1 => (1, Some(statuses[0])),
        Some(statuses) => (statuses.len(), None),
    }
}

/// Split two ledgers over the same roster into common / only-a / only-b and
/// per-status-pair cells. Consistency requires both individual reports to be
/// consistent and their roster hashes to match. Failed/unrun/withheld cells
/// are retained, never dropped from denominators.
pub fn paired_coverage_split(
    roster_ids: &[String],
    ledger_a: &[CoverageLedgerEntry],
    ledger_b: &[CoverageLedgerEntry],
) -> Result<PairedCoverage> {
    let report_a = check_coverage(roster_ids, ledger_a)?;
    let report_b = check_coverage(roster_ids, ledger_b)?;
    let roster_sorted = roster_ids_sorted_checked(roster_ids)?;
    let mut rows_a: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for entry in ledger_a {
        rows_a
            .entry(entry.id.as_str())
            .or_default()
            .push(entry.status.as_str());
    }
    let mut rows_b: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for entry in ledger_b {
        rows_b
            .entry(entry.id.as_str())
            .or_default()
            .push(entry.status.as_str());
    }

    let mut common = Vec::new();
    let mut only_a = Vec::new();
    let mut only_b = Vec::new();
    let mut cell_counts: BTreeMap<(String, String), usize> = BTreeMap::new();
    for id in &roster_sorted {
        let (count_a, status_a) = unique_status(&rows_a, id.as_str());
        let (count_b, status_b) = unique_status(&rows_b, id.as_str());
        match (count_a, status_a, count_b, status_b) {
            (1, Some(a), 1, Some(b)) => {
                common.push(id.clone());
                *cell_counts
                    .entry((a.to_string(), b.to_string()))
                    .or_default() += 1;
            }
            (1, Some(_), 0, None) => only_a.push(id.clone()),
            (0, None, 1, Some(_)) => only_b.push(id.clone()),
            _ => {}
        }
    }
    common.sort();
    only_a.sort();
    only_b.sort();
    let cells = cell_counts
        .into_iter()
        .map(|((a_status, b_status), count)| PairedCoverageCell {
            a_status,
            b_status,
            count,
        })
        .collect();
    let consistent =
        report_a.consistent && report_b.consistent && report_a.roster_hash == report_b.roster_hash;
    Ok(PairedCoverage {
        common,
        only_a,
        only_b,
        cells,
        consistent,
    })
}

/// Whole-language cluster bootstrap of frozen retrieval eval query passes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetrievalBootstrap {
    pub clusters: usize,
    pub resamples: usize,
    pub seed: u64,
    pub success_rate: Option<f64>,
    pub ci_low: Option<f64>,
    pub ci_high: Option<f64>,
    pub note: String,
}

/// Bootstrap per-query pass (1.0/0.0) with `language` as the resampled cluster.
/// Every result is included in the denominator; failed queries score 0.0 and
/// declared fixture queries absent from `eval.results` are also included as
/// 0.0 when the report identifies as the frozen eval suite. No queries or zero
/// resamples yields `None` estimate/interval fields.
pub fn retrieval_bootstrap(eval: &EvalReport, resamples: usize, seed: u64) -> RetrievalBootstrap {
    let mut cluster_map: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    if !eval.results.is_empty() || eval.queries > 0 {
        let mut seen = BTreeSet::new();
        for hit in &eval.results {
            cluster_map
                .entry(hit.language.clone())
                .or_default()
                .push(if hit.passed { 1.0 } else { 0.0 });
            seen.insert(hit.id.as_str());
        }
        let frozen_report =
            eval.fixture_version == EVAL_FIXTURE_VERSION && eval.fixture_hash == fixture_hash();
        if frozen_report
            && eval.queries > eval.results.len()
            && let Ok(suite) = eval_fixtures()
        {
            for query in &suite.queries {
                if !seen.contains(query.id.as_str()) {
                    cluster_map
                        .entry(query.language.clone())
                        .or_default()
                        .push(0.0);
                }
            }
        }
    }
    let clusters: Vec<Vec<f64>> = cluster_map.into_values().collect();
    let stats = cluster_bootstrap_mean(&clusters, resamples, seed);
    let note = if stats.mean.is_none() {
        "Whole-language cluster bootstrap over per-query pass (1.0/0.0): no queries or zero resamples, so no estimate is reported.".to_string()
    } else {
        "Deterministic whole-language cluster bootstrap (languages resampled as units with replacement via a fixed LCG) over per-query pass (1.0/0.0, failed/absent queries stay 0.0) with a 95% percentile interval; mean is the overall per-query pass rate.".to_string()
    };
    RetrievalBootstrap {
        clusters: stats.clusters,
        resamples: stats.resamples,
        seed,
        success_rate: stats.mean,
        ci_low: stats.ci_low,
        ci_high: stats.ci_high,
        note,
    }
}

/// Canonical sorted eval-v1 query ids.
pub fn eval_roster_ids() -> Vec<String> {
    let mut ids: Vec<String> = eval_fixtures()
        .map(|suite| suite.queries.into_iter().map(|q| q.id).collect())
        .unwrap_or_default();
    ids.sort();
    ids
}

/// Stable digest of the canonical sorted eval-v1 query roster.
pub fn eval_roster_hash() -> String {
    coverage_roster_hash(&eval_roster_ids())
}

/// Canonical sorted agent-loop task ids.
pub fn agent_loop_roster_ids() -> Vec<String> {
    let mut ids: Vec<String> = agent_loop_fixture()
        .map(|tasks| tasks.into_iter().map(|t| t.id).collect())
        .unwrap_or_default();
    ids.sort();
    ids
}

/// Stable digest of the canonical sorted agent-loop task roster.
pub fn agent_loop_roster_hash() -> String {
    coverage_roster_hash(&agent_loop_roster_ids())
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
        // Frozen fixtures must all pass with the semantic noise-floor gate:
        // the expected node ranks #1 for every positive query
        // (Recall@5/MRR/pack_recall = 1.0) and no unrelated semantic tail
        // leaks into results/packs; the negative query yields an empty pack.
        // The fixture hash above stays unchanged — ranking changed, fixtures
        // did not.
        assert_eq!(
            report.passed,
            14,
            "baseline changed; inspect failed fixtures: {:#?}",
            report
                .results
                .iter()
                .filter(|r| !r.passed)
                .collect::<Vec<_>>()
        );
        assert_eq!(report.failed, 0);
        assert!(report.all_passed);
        assert_eq!(report.recall_at_5, 1.0);
        assert_eq!(report.mrr, 1.0);
        assert_eq!(report.pack_recall, 1.0);
        let negative = report
            .results
            .iter()
            .find(|r| r.id == "q14_negative")
            .unwrap();
        assert!(negative.passed && negative.rank.is_none());
    }
}
