//! Hard retrieval eval: a fixed mixed English/Turkish clinic project with
//! near-miss topics, replaced values, paraphrases, Turkish suffixes, file names,
//! an error text and shared-word unanswerable questions.

use std::collections::{HashMap, HashSet};
use std::fs;

use cortex_core::config::CorePaths;
use cortex_core::context::ContextPackOptions;
use cortex_core::model::RememberInput;
use cortex_core::store::Store;

const FIXTURE: &str = include_str!("../../../evals/retrieval_hard.jsonl");

// Measured on 29 Dec 2026: recall 1.000 in both halves, MRR 0.933 and 0.967.
const DEV_RECALL_FLOOR: f64 = 1.0;
const HELD_RECALL_FLOOR: f64 = 1.0;
const DEV_MRR_FLOOR: f64 = 0.93;
const HELD_MRR_FLOOR: f64 = 0.96;
// Nearly every unanswerable question shares a word with some memory and gets
// one back. Asking for two shared words would silence 7 of the 10, but it also
// loses 3 of the 30 real answers, so the pack shows the shared words instead.
const DEV_UNANSWERABLE_MAX: f64 = 1.0;
const HELD_UNANSWERABLE_MAX: f64 = 0.8;
const DEV_PACK_UNANSWERABLE_MAX: f64 = 1.0;
const HELD_PACK_UNANSWERABLE_MAX: f64 = 0.8;

struct Memory {
    key: String,
    kind: String,
    status: String,
    title: String,
    content: String,
    file_path: Option<String>,
}

struct Question {
    id: String,
    split: String,
    query: String,
    expect: Option<String>,
}

fn parse_fixture() -> (Vec<Memory>, Vec<Question>) {
    let mut memories = Vec::new();
    let mut questions = Vec::new();
    for (line_no, line) in FIXTURE.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let value: serde_json::Value =
            serde_json::from_str(line).unwrap_or_else(|e| panic!("line {}: {e}", line_no + 1));
        let text = |key: &str| {
            value
                .get(key)
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| panic!("line {}: missing {key}", line_no + 1))
                .to_string()
        };
        match value.get("record").and_then(|v| v.as_str()) {
            Some("memory") => memories.push(Memory {
                key: text("key"),
                kind: text("kind"),
                status: text("status"),
                title: text("title"),
                content: text("content"),
                file_path: value
                    .get("file_path")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
            }),
            Some("question") => questions.push(Question {
                id: text("id"),
                split: text("split"),
                query: text("query"),
                expect: value
                    .get("expect")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
            }),
            other => panic!("line {}: unknown record {other:?}", line_no + 1),
        }
    }
    (memories, questions)
}

fn fixture_store(
    memories: &[Memory],
) -> (tempfile::TempDir, Store, String, HashMap<String, String>) {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let pid = store.ensure_project_at(&ws).unwrap().id;
    let mut ids = HashMap::new();
    for memory in memories {
        let node = store
            .remember(
                &pid,
                RememberInput {
                    kind: Some(memory.kind.clone()),
                    status: Some(memory.status.clone()),
                    title: memory.title.clone(),
                    content: memory.content.clone(),
                    file_path: memory.file_path.clone(),
                    ..Default::default()
                },
            )
            .unwrap()
            .node;
        assert!(
            ids.insert(memory.key.clone(), node.id).is_none(),
            "duplicate memory key {}",
            memory.key
        );
    }
    (dir, store, pid, ids)
}

#[derive(Default)]
struct Half {
    positives: usize,
    recall_sum: f64,
    mrr_sum: f64,
    negatives: usize,
    returned: usize,
    pack_returned: usize,
}

#[test]
fn retrieval_hard_fixture_shape_is_valid() {
    let (memories, questions) = parse_fixture();
    assert!(
        (50..=70).contains(&memories.len()),
        "expected about 60 memories, got {}",
        memories.len()
    );
    assert_eq!(questions.len(), 40);
    let keys: HashSet<&str> = memories.iter().map(|m| m.key.as_str()).collect();
    assert_eq!(keys.len(), memories.len(), "memory keys must be unique");
    let ids: HashSet<&str> = questions.iter().map(|q| q.id.as_str()).collect();
    assert_eq!(ids.len(), questions.len(), "question ids must be unique");

    let mut previous: Option<&str> = None;
    let mut positives = 0usize;
    let mut negatives = 0usize;
    let mut dev = 0usize;
    let mut held = 0usize;
    for question in &questions {
        assert!(
            previous.is_none_or(|p| p != question.split),
            "split must alternate: {}",
            question.id
        );
        previous = Some(&question.split);
        match question.split.as_str() {
            "dev" => dev += 1,
            "held" => held += 1,
            other => panic!("unknown split {other}"),
        }
        match &question.expect {
            Some(key) => {
                positives += 1;
                assert!(
                    keys.contains(key.as_str()),
                    "{} expects unknown key {key}",
                    question.id
                );
            }
            None => negatives += 1,
        }
    }
    assert_eq!((dev, held), (20, 20));
    assert_eq!((positives, negatives), (30, 10));
}

#[test]
fn retrieval_hard_metrics_are_reported_per_split() {
    let (memories, questions) = parse_fixture();
    let (_dir, store, pid, ids) = fixture_store(&memories);
    let pack_opts = ContextPackOptions {
        record: false,
        include_code: false,
        include_skills: false,
        explain: false,
    };
    let mut halves: HashMap<&str, Half> = HashMap::new();
    for question in &questions {
        let half = halves.entry(question.split.as_str()).or_default();
        let hits = store.hybrid_search(&pid, &question.query, None, 5).unwrap();
        if let Some(key) = &question.expect {
            let expected = &ids[key];
            half.positives += 1;
            let rank = hits
                .iter()
                .position(|hit| &hit.node.id == expected)
                .map(|idx| idx + 1);
            if let Some(rank) = rank
                && rank <= 5
            {
                half.recall_sum += 1.0;
                half.mrr_sum += 1.0 / rank as f64;
            }
        } else {
            half.negatives += 1;
            if !hits.is_empty() {
                half.returned += 1;
            }
            let pack = store
                .build_context_pack_with(&pid, &question.query, 900, &[], &pack_opts)
                .unwrap();
            if pack.items_count > 0 {
                half.pack_returned += 1;
            }
        }
    }
    let metrics = |split: &str| {
        let h = &halves[split];
        let recall = h.recall_sum / h.positives as f64;
        let mrr = h.mrr_sum / h.positives as f64;
        let unanswerable = h.returned as f64 / h.negatives as f64;
        let pack_unanswerable = h.pack_returned as f64 / h.negatives as f64;
        println!(
            "retrieval_hard {split}: recall@5={recall:.3} mrr={mrr:.3} unanswerable_return={unanswerable:.3} unanswerable_pack_return={pack_unanswerable:.3} (positives={} negatives={})",
            h.positives, h.negatives
        );
        (recall, mrr, unanswerable, pack_unanswerable)
    };
    let (dev_recall, dev_mrr, dev_unanswerable, dev_pack) = metrics("dev");
    let (held_recall, held_mrr, held_unanswerable, held_pack) = metrics("held");

    assert!(
        dev_recall >= DEV_RECALL_FLOOR,
        "dev recall@5 {dev_recall:.3} below floor {DEV_RECALL_FLOOR}"
    );
    assert!(
        held_recall >= HELD_RECALL_FLOOR,
        "held recall@5 {held_recall:.3} below floor {HELD_RECALL_FLOOR}"
    );
    assert!(
        dev_mrr >= DEV_MRR_FLOOR,
        "dev MRR {dev_mrr:.3} below floor {DEV_MRR_FLOOR}"
    );
    assert!(
        held_mrr >= HELD_MRR_FLOOR,
        "held MRR {held_mrr:.3} below floor {HELD_MRR_FLOOR}"
    );
    assert!(
        dev_unanswerable <= DEV_UNANSWERABLE_MAX,
        "dev unanswerable return share {dev_unanswerable:.3} above ceiling {DEV_UNANSWERABLE_MAX}"
    );
    assert!(
        held_unanswerable <= HELD_UNANSWERABLE_MAX,
        "held unanswerable return share {held_unanswerable:.3} above ceiling {HELD_UNANSWERABLE_MAX}"
    );
    assert!(
        dev_pack <= DEV_PACK_UNANSWERABLE_MAX,
        "dev unanswerable pack return share {dev_pack:.3} above ceiling {DEV_PACK_UNANSWERABLE_MAX}"
    );
    assert!(
        held_pack <= HELD_PACK_UNANSWERABLE_MAX,
        "held unanswerable pack return share {held_pack:.3} above ceiling {HELD_PACK_UNANSWERABLE_MAX}"
    );
}
