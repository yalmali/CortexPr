use std::fs;

use cortex_core::config::CorePaths;
use cortex_core::model::RememberInput;
use cortex_core::skills::SkillRoot;
use cortex_core::store::Store;
use cortex_core::util::{estimate_tokens, now_ms};

struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    pid: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let p = store.ensure_project_at(&ws).unwrap();
    Fixture {
        _dir: dir,
        store,
        pid: p.id,
    }
}

#[test]
fn context_pack_ledger_matches_pack_row_and_uses_selected_baseline() {
    let f = fixture();
    f.store
        .set_setting_str("context.include_code", "false")
        .unwrap();
    let relevant = f
        .store
        .remember(
            &f.pid,
            RememberInput {
                kind: Some("fact".into()),
                title: "WAL concurrency note".into(),
                content: "SQLite WAL lets readers run while a writer commits frames; use busy_timeout and short transactions for concurrency. ".repeat(3),
                ..Default::default()
            },
        )
        .unwrap()
        .node;
    // Add several unrelated nodes so the pack can only fit a subset.
    for i in 0..5 {
        f.store
            .remember(
                &f.pid,
                RememberInput {
                    kind: Some("fact".into()),
                    title: format!("Gardening almanac {i}"),
                    content: format!(
                        "Tomatoes need sun and water every morning in summer; compost and mulch help soil {i}. "
                    )
                    .repeat(3),
                    ..Default::default()
                },
            )
            .unwrap();
    }
    let total_nodes = f.store.stats(&f.pid).unwrap().total_nodes;
    let pack = f
        .store
        .build_context_pack(&f.pid, "WAL concurrency busy_timeout", 300, &[])
        .unwrap();
    assert!(pack.items_count >= 1, "{}", pack.text);
    let selected: Vec<_> = pack
        .sections
        .iter()
        .flat_map(|s| s.items.iter())
        .map(|i| i.node_id.clone())
        .collect();
    assert!(selected.contains(&relevant.id), "{selected:?}");
    assert!(
        (selected.len() as i64) < total_nodes,
        "test premise: unchanged nodes remain unselected"
    );
    let expected_baseline: usize = selected
        .iter()
        .map(|id| {
            let n = f.store.get_node(id).unwrap().unwrap();
            estimate_tokens(&n.title) + estimate_tokens(&n.content)
        })
        .sum();
    let all_nodes_baseline: i64 = f
        .store
        .conn()
        .query_row(
            "SELECT COALESCE(SUM((LENGTH(title)+3)/4 + (LENGTH(content)+3)/4),0) FROM nodes WHERE project_id = ?1",
            [&f.pid],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        (expected_baseline as i64) < all_nodes_baseline,
        "test premise: unselected nodes add tokens ({expected_baseline} vs {all_nodes_baseline})"
    );

    let packs = f.store.list_context_packs(&f.pid, 1).unwrap();
    assert_eq!(packs[0]["id"].as_str(), Some(pack.id.as_str()));
    assert_eq!(
        packs[0]["naiveTokensEst"].as_u64().unwrap() as usize,
        expected_baseline,
        "context_packs.naive_tokens_est must equal the ledger baseline"
    );
    assert_eq!(
        packs[0]["tokensEst"].as_u64().unwrap() as usize,
        pack.tokens_est
    );

    let summary = f.store.savings_summary(&f.pid, 20).unwrap();
    let event = summary
        .recent
        .iter()
        .find(|e| e.category == "context_pack")
        .expect("context_pack event");
    assert_eq!(event.label, "measured-in-process");
    assert_eq!(event.baseline_tokens as usize, expected_baseline);
    assert_eq!(
        event.baseline_tokens as usize,
        packs[0]["naiveTokensEst"].as_u64().unwrap() as usize
    );
    assert_eq!(
        event.used_tokens + event.overhead_tokens,
        pack.tokens_est as i64,
        "used + overhead must equal the returned pack"
    );
    assert!(
        event.overhead_tokens > 0,
        "pack scaffolding overhead must be recorded: {event:?}"
    );
    assert_eq!(
        event.net_saved_tokens,
        event.baseline_tokens - event.used_tokens - event.overhead_tokens
    );
    assert_eq!(
        event.net_saved_tokens,
        expected_baseline as i64 - pack.tokens_est as i64
    );
    assert!(
        event.detail.contains("chars/4-tr-script@v3"),
        "estimator id must be stored: {}",
        event.detail
    );
    assert_eq!(summary.measured.net_saved_tokens, event.net_saved_tokens);
    assert_eq!(summary.net_saved_tokens, summary.measured.net_saved_tokens);
    assert_eq!(summary.events, summary.measured.events);
    let measured_sum: i64 = summary
        .by_category
        .iter()
        .filter(|c| c.label == "measured-in-process")
        .map(|c| c.net_saved_tokens)
        .sum();
    assert_eq!(
        measured_sum, summary.measured.net_saved_tokens,
        "bucket total must equal the sum of its category rows"
    );
}

#[test]
fn potential_and_observed_buckets_are_not_counted_as_measured() {
    let f = fixture();
    f.store
        .set_setting_str("context.include_code", "false")
        .unwrap();
    f.store.set_setting_str("skills.suggest", "true").unwrap();
    let host = f._dir.path().join("host-skills");
    let dir = host.join("systematic-debugging");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!(
            "---\nname: systematic-debugging\ndescription: Diagnose bugs and root causes with hypothesis testing\n---\n# Debug\nReproduce the crash and test hypotheses.\n{}\n",
            "Detailed hypothesis testing guidance for diagnosing failures and verifying fixes. ".repeat(30)
        ),
    )
    .unwrap();
    f.store
        .sync_skills_from_roots(&[SkillRoot::new(&host, "global", "opencode")])
        .unwrap();
    f.store
        .remember(
            &f.pid,
            RememberInput {
                kind: Some("fact".into()),
                title: "Crash bug root cause".into(),
                content: "Reproduce the crash deterministically before changing code and test hypotheses. ".repeat(2),
                ..Default::default()
            },
        )
        .unwrap();
    let pack = f
        .store
        .build_context_pack(&f.pid, "debug crash bug root cause failure", 900, &[])
        .unwrap();
    assert!(
        pack.text.contains("Suggested Skills"),
        "test premise: skill card suggested: {}",
        pack.text
    );
    let summary = f.store.savings_summary(&f.pid, 30).unwrap();
    let skill = summary
        .by_category
        .iter()
        .find(|c| c.category == "skill_route")
        .expect("skill_route event");
    assert_eq!(skill.label, "potential");
    assert!(summary.measured.events >= 1, "measured pack event exists");
    assert!(
        summary
            .by_category
            .iter()
            .filter(|c| c.label == "measured-in-process")
            .all(|c| c.category != "skill_route"),
        "skill_route must never be measured: {:?}",
        summary.by_category
    );
    assert!(summary.potential.events >= 1);
    assert!(summary.potential.saved_tokens > 0);
    // Unused skill contributes 0 to realised (measured) totals.
    let unmeasured_sum: i64 = summary
        .by_category
        .iter()
        .filter(|c| c.label == "measured-in-process")
        .map(|c| c.saved_tokens)
        .sum();
    assert_eq!(summary.measured.saved_tokens, unmeasured_sum);
    assert_eq!(summary.saved_tokens, summary.measured.saved_tokens);
    assert!(
        summary.computed.iter().all(|c| c.label == "potential"),
        "computed hidden-tool/skill entries are potential: {:?}",
        summary.computed
    );
    // Observed-billed is its own bucket and never folded into measured.
    let measured_before = summary.measured.net_saved_tokens;
    f.store
        .record_savings_ex(
            Some(&f.pid),
            "context_pack",
            500,
            100,
            0,
            "observed-billed",
            "imported host usage",
        )
        .unwrap();
    let s2 = f.store.savings_summary(&f.pid, 30).unwrap();
    assert_eq!(s2.measured.net_saved_tokens, measured_before);
    assert_eq!(s2.observed_billed.events, 1);
    assert_eq!(s2.observed_billed.net_saved_tokens, 400);
}

#[test]
fn overhead_and_negative_net_are_visible_and_totals_reconcile() {
    let f = fixture();
    f.store
        .record_savings_ex(
            Some(&f.pid),
            "context_pack",
            100,
            120,
            30,
            "measured-in-process",
            "used above baseline",
        )
        .unwrap();
    f.store
        .record_savings_ex(
            Some(&f.pid),
            "context_pack",
            100,
            100,
            0,
            "measured-in-process",
            "no-op",
        )
        .unwrap();
    let s = f.store.savings_summary(&f.pid, 20).unwrap();
    assert_eq!(s.measured.events, 2);
    assert_eq!(s.measured.saved_tokens, -20);
    assert_eq!(s.measured.overhead_tokens, 30);
    assert_eq!(s.measured.net_saved_tokens, -50);
    assert!(
        s.measured.net_saved_tokens < 0,
        "negative net must stay visible"
    );
    assert!(
        s.recent.iter().all(|e| !e.value_delivered),
        "negative/no-op events deliver no value: {:?}",
        s.recent
    );
    let cat = s
        .by_category
        .iter()
        .find(|c| c.category == "context_pack")
        .unwrap();
    assert_eq!(cat.net_saved_tokens, -50);
    assert_eq!(cat.overhead_tokens, 30);
    assert_eq!(s.events, s.measured.events);
    assert_eq!(s.net_saved_tokens, s.measured.net_saved_tokens);
}

#[test]
fn legacy_ledger_is_recomputed_honestly_and_pack_rows_aligned() {
    let f = fixture();
    let node = f
        .store
        .remember(
            &f.pid,
            RememberInput {
                kind: Some("fact".into()),
                title: "Selected legacy node".into(),
                content: "The legacy pack selected this node only. ".repeat(4),
                ..Default::default()
            },
        )
        .unwrap()
        .node;
    let selected_tokens = estimate_tokens(&node.title) + estimate_tokens(&node.content);
    f.store
        .record_context_pack(
            &f.pid,
            "k_legacy_pack",
            "legacy task",
            1200,
            80,
            99_999,
            &[(Some(node.id.clone()), "facts".into(), 80, 0.9)],
        )
        .unwrap();
    let created = now_ms();
    // Simulate the pre-P0-4 ledger: inflated all-memory baseline, legacy
    // labels, zero overhead, unverifiable skill/roll entries.
    f.store
        .conn()
        .execute(
            "INSERT INTO savings_events(project_id, category, label, counterfactual, baseline_tokens, used_tokens, saved_tokens, overhead_tokens, net_saved_tokens, value_delivered, detail, created_at)
             VALUES (?1, 'context_pack', 'estimated', 'naive_all_memory_plus_used_files', 99999, 80, 99919, 0, 99919, 1, 'old inflated baseline', ?2)",
            rusqlite::params![f.pid, created],
        )
        .unwrap();
    f.store
        .conn()
        .execute(
            "INSERT INTO savings_events(project_id, category, label, counterfactual, baseline_tokens, used_tokens, saved_tokens, overhead_tokens, net_saved_tokens, value_delivered, detail, created_at)
             VALUES (?1, 'skill_route', 'estimated', 'full_skill_bodies', 500, 10, 490, 0, 490, 1, 'old skill route', ?2)",
            rusqlite::params![f.pid, created],
        )
        .unwrap();
    f.store
        .conn()
        .execute(
            "INSERT INTO savings_events(project_id, category, label, counterfactual, baseline_tokens, used_tokens, saved_tokens, overhead_tokens, net_saved_tokens, value_delivered, detail, created_at)
             VALUES (?1, 'code_search', 'estimated', 'full_matched_files', 800, 40, 760, 0, 760, 1, 'old code search', ?2)",
            rusqlite::params![f.pid, created],
        )
        .unwrap();
    // Simulate an upgraded P0 database (v1 marker present) that still has
    // legacy rows written by an older running process; v2 maintenance reruns.
    f.store
        .conn()
        .execute_batch(
            "DELETE FROM settings WHERE key = '__cortex.maintenance_v2';
             INSERT OR REPLACE INTO settings(key, value, updated_at) VALUES ('__cortex.maintenance_v1', '1', 1);",
        )
        .unwrap();
    drop(f.store);
    let store = Store::open(&CorePaths::new(f._dir.path().join("data"))).unwrap();

    let packs = store.list_context_packs(&f.pid, 1).unwrap();
    assert_eq!(
        packs[0]["naiveTokensEst"].as_u64().unwrap() as usize,
        selected_tokens,
        "legacy pack row must align with recomputed baseline"
    );
    let s = store.savings_summary(&f.pid, 20).unwrap();
    let pack_ev = s
        .recent
        .iter()
        .find(|e| e.category == "context_pack")
        .unwrap();
    assert_eq!(pack_ev.label, "measured-in-process");
    assert_eq!(pack_ev.baseline_tokens as usize, selected_tokens);
    assert_eq!(
        pack_ev.net_saved_tokens,
        selected_tokens as i64 - pack_ev.used_tokens - pack_ev.overhead_tokens
    );
    assert!(
        pack_ev.net_saved_tokens < 0,
        "80-token pack vs small selected baseline should show negative: {}",
        pack_ev.net_saved_tokens
    );
    assert!(!pack_ev.value_delivered);
    assert!(
        pack_ev.detail.contains("chars/4-tr-script@v3"),
        "{}",
        pack_ev.detail
    );
    let skill_ev = s
        .recent
        .iter()
        .find(|e| e.category == "skill_route")
        .unwrap();
    assert_eq!(skill_ev.label, "potential");
    assert!(!skill_ev.value_delivered);
    let code_ev = s
        .recent
        .iter()
        .find(|e| e.category == "code_search")
        .unwrap();
    assert_eq!(code_ev.label, "measured-in-process");
    // Measured total never includes the potential skill event.
    assert_eq!(s.events, 2);
    assert_eq!(s.measured.events, 2);
    assert_eq!(s.potential.events, 1);
    assert_eq!(
        s.measured.net_saved_tokens,
        pack_ev.net_saved_tokens + code_ev.net_saved_tokens
    );
}

#[test]
fn measured_pack_detail_states_truncation_only_baseline() {
    let f = fixture();
    f.store
        .remember(
            &f.pid,
            RememberInput {
                kind: Some("fact".into()),
                title: "WAL concurrency note".into(),
                content: "SQLite WAL readers and busy_timeout for concurrency. ".repeat(20),
                ..Default::default()
            },
        )
        .unwrap();
    f.store
        .build_context_pack(&f.pid, "WAL concurrency busy_timeout", 300, &[])
        .unwrap();
    let summary = f.store.savings_summary(&f.pid, 10).unwrap();
    let detail = summary
        .recent
        .iter()
        .find(|e| e.category == "context_pack")
        .map(|e| e.detail.clone())
        .expect("context_pack savings event");
    assert!(detail.contains("truncation only"), "{detail}");
    assert!(
        detail.contains("withheld candidates not counted"),
        "{detail}"
    );
    assert!(!detail.contains("selected-items baseline"), "{detail}");
}
