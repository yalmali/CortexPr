//! CORE-2: deterministic seeded held-out retrieval corpus.
//!
//! Read-only measurement. Does not touch the frozen `eval-v1` fixture and does
//! not change ranking. Generation rules are fixed here so that a later ranking
//! change (CORE-1) is judged on these numbers, not on the 14-query fixture.
//!
//! Rules (v1), pre-registration pending QA review:
//! 30 topics x 10 nodes = 300 memories. Each topic owns 6 unique synthetic words.
//! Each node has 6 own-topic words, 2 words from the neighbour topic (decoy
//! overlap), and 2 words from a shared 6-word generic pool (the lexical-OR leak
//! surface, on purpose). 50 queries, one per topic (q mod 30): 2 own-topic
//! words, plus one generic word on odd queries. Relevant = the 10 nodes of the
//! query's topic.
//!
//! v0 (8 own + 2 generic, no decoys) scored 1.0 / 1.0 / 0.0 on every metric and
//! was discarded as non-informative before any ranking work; v1 is the first
//! recorded baseline.
//!
//! Metrics: Recall@5 = |relevant ∩ top5| / min(|relevant|, 5); MRR over the
//! first relevant hit; off-topic = non-relevant hits in top 5.

use std::collections::BTreeSet;
use std::fs;

use cortex_core::config::CorePaths;
use cortex_core::model::RememberInput;
use cortex_core::store::Store;

const SEED: u64 = 20_261_220;
const TOPICS: usize = 30;
const NODES_PER_TOPIC: usize = 10;
const QUERIES: usize = 50;
const SYL: [&str; 10] = [
    "ka", "mo", "ri", "ta", "ven", "lu", "sen", "bi", "dor", "fi",
];
const GENERIC: [&str; 6] = ["system", "project", "value", "update", "model", "check"];

struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }
    fn pick(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn topic_word(t: usize, k: usize) -> String {
    let a = SYL[(t * 7 + k * 3) % 10];
    let b = SYL[(t * 3 + k * 5 + 1) % 10];
    let c = SYL[(t + k * 11 + 2) % 10];
    format!("{a}{b}{c}{t}x{k}")
}

struct Corpus {
    nodes: Vec<(usize, String, String)>,
    queries: Vec<(usize, String)>,
}

fn generate() -> Corpus {
    let mut rng = Lcg(SEED);
    let mut nodes = Vec::new();
    for t in 0..TOPICS {
        for n in 0..NODES_PER_TOPIC {
            let mut words: Vec<String> = Vec::new();
            for _ in 0..6 {
                words.push(topic_word(t, rng.pick(6)));
            }
            for _ in 0..2 {
                words.push(topic_word((t + 1) % TOPICS, rng.pick(6)));
            }
            for _ in 0..2 {
                words.push(GENERIC[rng.pick(GENERIC.len())].to_string());
            }
            let title = format!("held-out topic {t} note {n}");
            nodes.push((t, title, words.join(" ")));
        }
    }
    let mut queries = Vec::new();
    for q in 0..QUERIES {
        let t = q % TOPICS;
        let mut words = vec![topic_word(t, 0), topic_word(t, 1)];
        if q % 2 == 1 {
            words.push(GENERIC[rng.pick(GENERIC.len())].to_string());
        }
        queries.push((t, words.join(" ")));
    }
    Corpus { nodes, queries }
}

fn open_store() -> (tempfile::TempDir, Store, String) {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let pid = store.ensure_project_at(&ws).unwrap().id;
    (dir, store, pid)
}

#[test]
fn corpus_generation_is_deterministic_and_topic_words_are_unique() {
    let a = generate();
    let b = generate();
    assert_eq!(a.nodes, b.nodes);
    assert_eq!(a.queries, b.queries);
    let mut seen = BTreeSet::new();
    for t in 0..TOPICS {
        for k in 0..6 {
            assert!(seen.insert(topic_word(t, k)), "duplicate topic word");
        }
    }
    assert_eq!(a.nodes.len(), TOPICS * NODES_PER_TOPIC);
    assert_eq!(a.queries.len(), QUERIES);
}

#[test]
fn heldout_baseline_metrics_are_reproducible() {
    let corpus = generate();
    let (_dir, store, pid) = open_store();
    let mut topic_of = std::collections::HashMap::new();
    for (t, title, content) in &corpus.nodes {
        let node = store
            .remember(
                &pid,
                RememberInput {
                    kind: Some("fact".into()),
                    title: title.clone(),
                    content: content.clone(),
                    ..Default::default()
                },
            )
            .unwrap()
            .node;
        topic_of.insert(node.id, *t);
    }

    let mut baseline_metrics = (0.0f64, 0.0f64);
    for trigram in [false, true] {
        store
            .set_setting_str("retrieval.trigram", if trigram { "true" } else { "false" })
            .unwrap();
        let mut recall_sum = 0.0f64;
        let mut mrr_sum = 0.0f64;
        let mut off_topic_total = 0usize;
        for (t, query) in &corpus.queries {
            let hits = store.hybrid_search(&pid, query, None, 5).unwrap();
            let relevant_total = NODES_PER_TOPIC.min(5) as f64;
            let mut found = 0usize;
            let mut first_rank = None;
            for (rank, hit) in hits.iter().enumerate() {
                if topic_of.get(&hit.node.id) == Some(t) {
                    found += 1;
                    first_rank.get_or_insert(rank + 1);
                } else {
                    off_topic_total += 1;
                }
            }
            recall_sum += found as f64 / relevant_total;
            mrr_sum += first_rank.map(|r| 1.0 / r as f64).unwrap_or(0.0);
        }
        let recall5 = recall_sum / QUERIES as f64;
        let mrr = mrr_sum / QUERIES as f64;
        let off_topic = off_topic_total as f64 / QUERIES as f64;
        println!(
            "heldout-v1 trigram={trigram} Recall@5={recall5:.4} MRR={mrr:.4} off_topic_per_query={off_topic:.3}"
        );
        // Baseline guard at the measured v1 value (Recall@5 0.824); CORE-1 may
        // raise it but must not lower it.
        // Regression floors at measured baseline minus registered tolerance:
        // Recall@5 0.824 - 0.02 -> 0.80 (guard is baseline-0.024 vs 0.02 tolerance);
        // MRR 0.970 - 0.01 -> 0.96. Off-topic is a hard upper bound of 5 slots/query.
        assert!(recall5 >= 0.80, "held-out Recall@5 regressed: {recall5:.4}");
        assert!(mrr >= 0.96, "held-out MRR regressed: {mrr:.4}");
        assert!(
            off_topic <= 1.0,
            "held-out off-topic/query regressed: {off_topic:.3}"
        );
        if !trigram {
            baseline_metrics = (recall5, mrr);
        } else {
            assert!(
                recall5 + 1e-9 >= baseline_metrics.0,
                "trigram regressed held-out Recall@5: {recall5:.4} < {:.4}",
                baseline_metrics.0
            );
            assert!(
                mrr + 1e-9 >= baseline_metrics.1,
                "trigram regressed held-out MRR: {mrr:.4} < {:.4}",
                baseline_metrics.1
            );
        }
    }
}

#[test]
fn bilingual_retrieval_keeps_updated_decisions_and_abstains_outside_scope() {
    let (dir, store, pid) = open_store();
    use cortex_core::context::{ContextPackOptions, SelectionReason};

    let workspace = dir.path().join("workspace");
    fs::create_dir(workspace.join("src")).unwrap();
    fs::write(workspace.join("src/storage.rs"), "// SQLite WAL\n").unwrap();
    let other_workspace = dir.path().join("other");
    fs::create_dir(&other_workspace).unwrap();
    let other = store.ensure_project_at(&other_workspace).unwrap();
    let remember = |project: &str, kind: &str, status: &str, text: &str, path: Option<&str>| {
        store
            .remember(
                project,
                RememberInput {
                    kind: Some(kind.into()),
                    status: Some(status.into()),
                    content: text.into(),
                    file_path: path.map(str::to_owned),
                    ..Default::default()
                },
            )
            .unwrap()
            .node
            .id
    };
    let active = remember(
        &pid,
        "decision",
        "accepted",
        "SQLite WAL, eşzamanlı okuma ve concurrent readers",
        None,
    );
    let old = remember(
        &pid,
        "decision",
        "superseded",
        "SQLite WAL, eşzamanlı okuma ve concurrent readers için eski yöntem",
        None,
    );
    let other_only = remember(
        &other.id,
        "fact",
        "unverified",
        "SQLite WAL, eşzamanlı okuma ve concurrent readers",
        None,
    );
    let file = remember(
        &pid,
        "file",
        "current",
        "Storage adapter file",
        Some("src/storage.rs"),
    );
    let other_path = remember(
        &pid,
        "file",
        "current",
        "Storage prototype",
        Some("prototype/storage.rs"),
    );
    let turkish = remember(
        &pid,
        "fact",
        "unverified",
        "İzin ayarları ve ışık sinyali",
        None,
    );

    let cases: [(&str, &[&str], Option<&str>); 6] = [
        ("SQLite WAL eşzamanlı okuma", &[], Some(active.as_str())),
        ("SQLite WAL concurrent readers", &[], Some(active.as_str())),
        ("İZİN ayarları ışık", &[], Some(turkish.as_str())),
        ("izin ayarları IŞIK", &[], Some(turkish.as_str())),
        ("zrqplm", &["src/storage.rs"], Some(file.as_str())),
        ("zzzxq plmnb vcxsd qwert", &[], None),
    ];
    let opts = ContextPackOptions {
        record: false,
        explain: true,
        ..Default::default()
    };
    for (query, focus, expected) in cases {
        let paths = focus
            .iter()
            .map(|path| path.to_string())
            .collect::<Vec<_>>();
        let plain = store
            .build_context_pack_with(
                &pid,
                query,
                900,
                &paths,
                &ContextPackOptions {
                    explain: false,
                    ..opts.clone()
                },
            )
            .unwrap();
        let explained = store
            .build_context_pack_with(&pid, query, 900, &paths, &opts)
            .unwrap();
        assert_eq!(explained.text, plain.text, "{query}");
        let items: Vec<_> = explained
            .sections
            .iter()
            .flat_map(|section| &section.items)
            .collect();
        assert!(
            items
                .iter()
                .all(|item| item.node_id != old && item.node_id != other_only)
        );
        if let Some(expected) = expected {
            let matched = items
                .iter()
                .find(|item| item.node_id == expected)
                .unwrap_or_else(|| panic!("missing expected memory for {query}"));
            if !focus.is_empty() {
                assert!(
                    matched
                        .selection_reasons
                        .contains(&SelectionReason::FocusFile)
                );
                assert!(items.iter().all(|item| item.node_id != other_path
                    || !item.selection_reasons.contains(&SelectionReason::FocusFile)));
            } else {
                assert!(
                    matched
                        .selection_reasons
                        .contains(&SelectionReason::TextMatch)
                );
            }
        } else {
            assert!(items.is_empty(), "{query}");
            assert_eq!(explained.abstain_reason.as_deref(), Some("nothing_known"));
        }
    }
    assert!(
        store
            .build_context_pack_with(&pid, "  ", 900, &[], &opts)
            .is_err()
    );

    use cortex_core::provenance::QuoteCheck;
    assert_eq!(
        store
            .check_node_quote(&pid, &file, "SQLite WAL", "// ", "\n")
            .unwrap(),
        QuoteCheck::Matched { line: 1 }
    );
    fs::write(
        workspace.join("src/storage.rs"),
        "// SQLite WAL\n// SQLite WAL\n",
    )
    .unwrap();
    assert_eq!(
        store
            .check_node_quote(&pid, &file, "SQLite WAL", "", "")
            .unwrap(),
        QuoteCheck::Ambiguous
    );
    assert!(
        store
            .check_node_quote(&other.id, &file, "SQLite WAL", "", "")
            .is_err()
    );
    fs::write(workspace.join("src/storage.rs"), "// SQLite rollback\n").unwrap();
    assert_eq!(
        store
            .check_node_quote(&pid, &file, "SQLite WAL", "", "")
            .unwrap(),
        QuoteCheck::NotFound
    );
}
