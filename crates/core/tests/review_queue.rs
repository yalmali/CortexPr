use std::fs;

use cortex_core::api::graph_data;
use cortex_core::config::CorePaths;
use cortex_core::mcp::handle_rpc;
use cortex_core::model::RememberInput;
use cortex_core::store::Store;
use serde_json::{Value, json};

struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    project_id: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let project = store.ensure_project_at(&ws).unwrap();
    Fixture {
        _dir: dir,
        store,
        project_id: project.id,
    }
}

fn base_input(title: &str, content: &str) -> RememberInput {
    RememberInput {
        kind: Some("fact".into()),
        title: title.into(),
        content: content.into(),
        ..Default::default()
    }
}

fn capture(f: &Fixture, title: &str, content: &str) -> cortex_core::model::Node {
    let outcome = f
        .store
        .remember(
            &f.project_id,
            RememberInput {
                capture: true,
                ..base_input(title, content)
            },
        )
        .unwrap();
    assert_eq!(outcome.review_state, "pending");
    outcome.node
}

fn rpc(store: &Store, project_id: &str, msg: Value) -> Value {
    handle_rpc(store, project_id, &msg, "0.1.0").expect("json-rpc response")
}

#[test]
fn capture_is_hidden_from_recall_until_approved() {
    let f = fixture();
    let approved = f
        .store
        .remember(
            &f.project_id,
            base_input("Approved fact", "PUBLIC_MARKER one"),
        )
        .unwrap();
    assert_eq!(approved.review_state, "approved");
    let pending = capture(&f, "Pending capture", "ZEBRA_CAPTURE_MARKER fact");

    // Hidden from every recall surface while pending.
    let hits = f
        .store
        .hybrid_search(&f.project_id, "ZEBRA_CAPTURE_MARKER", None, 10)
        .unwrap();
    assert!(
        hits.iter().all(|h| h.node.id != pending.id),
        "pending capture leaked into search: {hits:?}"
    );
    assert!(
        !f.store
            .fts_candidates(&f.project_id, "ZEBRA_CAPTURE_MARKER", 10)
            .unwrap()
            .contains(&pending.id)
    );
    let pack = f
        .store
        .build_context_pack(&f.project_id, "ZEBRA_CAPTURE_MARKER", 800, &[])
        .unwrap();
    assert!(!pack.text.contains(&pending.id));
    let graph = graph_data(&f.store, &f.project_id).unwrap();
    assert_eq!(graph.total, 1);
    assert!(graph.nodes.iter().all(|n| n.id == approved.node.id));
    let recent = f.store.recent_nodes(&f.project_id, 10).unwrap();
    assert!(recent.iter().all(|n| n.id == approved.node.id));
    let stats = f.store.stats(&f.project_id).unwrap();
    assert_eq!(stats.total_nodes, 1);

    // Visible in the review queue, with capture event.
    assert_eq!(
        f.store.review_state(&f.project_id, &pending.id).unwrap(),
        "pending"
    );
    let queue = f.store.review_queue(&f.project_id, None, None, 20).unwrap();
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].node.id, pending.id);
    let counts = f.store.review_counts(&f.project_id).unwrap();
    assert_eq!(
        (counts.pending, counts.approved, counts.rejected),
        (1, 0, 0)
    );

    // Approve with closed-set evidence and reason.
    let decided = f
        .store
        .review_approve(
            &f.project_id,
            &pending.id,
            "verified against runtime",
            "test",
            "cargo test review_queue::captures",
        )
        .unwrap();
    assert_eq!(decided.state, "approved");
    assert_eq!(decided.reason, "verified against runtime");
    assert_eq!(decided.evidence_kind, "test");
    assert_eq!(decided.evidence_ref, "cargo test review_queue::captures");
    assert!(decided.reviewed_at.is_some());
    let events = f.store.review_events(&f.project_id, &pending.id).unwrap();
    let decisions: Vec<&str> = events.iter().map(|e| e.decision.as_str()).collect();
    assert_eq!(decisions, vec!["captured", "approved"]);

    // Now visible on every recall surface.
    let hits = f
        .store
        .hybrid_search(&f.project_id, "ZEBRA_CAPTURE_MARKER", None, 10)
        .unwrap();
    assert!(hits.iter().any(|h| h.node.id == pending.id));
    let pack = f
        .store
        .build_context_pack(&f.project_id, "ZEBRA_CAPTURE_MARKER", 800, &[])
        .unwrap();
    assert!(pack.text.contains(&pending.id));
    let graph = graph_data(&f.store, &f.project_id).unwrap();
    assert_eq!(graph.total, 2);
    assert_eq!(f.store.stats(&f.project_id).unwrap().total_nodes, 2);
}

#[test]
fn reject_keeps_tombstone_and_hides_from_recall() {
    let f = fixture();
    let node = capture(&f, "Rejected capture", "ZEBRA_REJECT_MARKER fact");
    let rejected = f
        .store
        .review_reject(&f.project_id, &node.id, "duplicate of existing note")
        .unwrap();
    assert_eq!(rejected.state, "rejected");
    assert_eq!(rejected.reason, "duplicate of existing note");
    assert!(rejected.reviewed_at.is_some());
    // Tombstone is still readable and exported in rejected queue.
    assert!(f.store.get_node(&node.id).unwrap().is_some());
    assert_eq!(
        f.store.review_state(&f.project_id, &node.id).unwrap(),
        "rejected"
    );
    let rejected_queue = f
        .store
        .review_queue(&f.project_id, Some("rejected"), None, 20)
        .unwrap();
    assert_eq!(rejected_queue.len(), 1);
    let hits = f
        .store
        .hybrid_search(&f.project_id, "ZEBRA_REJECT_MARKER", None, 10)
        .unwrap();
    assert!(hits.is_empty());
    assert_eq!(graph_data(&f.store, &f.project_id).unwrap().total, 0);
    let events = f.store.review_events(&f.project_id, &node.id).unwrap();
    assert_eq!(
        events
            .iter()
            .map(|e| e.decision.as_str())
            .collect::<Vec<_>>(),
        vec!["captured", "rejected"]
    );

    // A rejected capture can be re-reviewed and approved later.
    let approved = f
        .store
        .review_approve(&f.project_id, &node.id, "re-checked", "user", "alice")
        .unwrap();
    assert_eq!(approved.state, "approved");
    let hits = f
        .store
        .hybrid_search(&f.project_id, "ZEBRA_REJECT_MARKER", None, 10)
        .unwrap();
    assert!(hits.iter().any(|h| h.node.id == node.id));
}

#[test]
fn review_validation_evidence_and_transitions() {
    let f = fixture();
    let pending = capture(&f, "Validation capture", "VALIDATE_MARKER");
    assert!(
        f.store
            .review_approve(&f.project_id, &pending.id, "  ", "test", "t")
            .is_err()
    );
    assert!(
        f.store
            .review_approve(&f.project_id, &pending.id, "ok", "intuition", "t")
            .is_err()
    );
    assert!(
        f.store
            .review_approve(&f.project_id, &pending.id, "ok", "test", " ")
            .is_err()
    );
    assert!(
        f.store
            .review_reject(&f.project_id, &pending.id, "")
            .is_err()
    );

    // Normal nodes are not in the queue.
    let normal = f
        .store
        .remember(&f.project_id, base_input("Normal", "normal content"))
        .unwrap();
    assert!(
        f.store
            .review_approve(&f.project_id, &normal.node.id, "ok", "user", "me")
            .is_err()
    );
    assert!(
        f.store
            .review_reject(&f.project_id, &normal.node.id, "nope")
            .is_err()
    );

    // Pending captures cannot be used as evidence for verified status.
    let ev = f.store.remember(
        &f.project_id,
        RememberInput {
            kind: Some("claim".into()),
            title: "Depends on pending".into(),
            content: "should fail".into(),
            status: Some("verified".into()),
            source_url: Some("https://example.test/x".into()),
            evidence_ids: vec![pending.id.clone()],
            ..Default::default()
        },
    );
    assert!(
        ev.is_err(),
        "pending capture must not support verified claims"
    );

    // Approve then reject (quarantine) and idempotency errors.
    f.store
        .review_approve(&f.project_id, &pending.id, "ok", "commit", "abc1234")
        .unwrap();
    assert!(
        f.store
            .review_approve(&f.project_id, &pending.id, "again", "user", "me")
            .is_err()
    );
    let rejected = f
        .store
        .review_reject(&f.project_id, &pending.id, "superseded later")
        .unwrap();
    assert_eq!(rejected.state, "rejected");
    assert!(
        f.store
            .review_reject(&f.project_id, &pending.id, "again")
            .is_err()
    );
    let events = f.store.review_events(&f.project_id, &pending.id).unwrap();
    assert_eq!(
        events
            .iter()
            .map(|e| e.decision.as_str())
            .collect::<Vec<_>>(),
        vec!["captured", "approved", "rejected"]
    );
}

#[test]
fn mcp_capture_flag_and_capture_review_setting() {
    let f = fixture();
    let call = |args: Value| {
        rpc(
            &f.store,
            &f.project_id,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "remember", "arguments": args }
            }),
        )
    };
    // Explicit capture via MCP.
    let res = call(json!({
        "kind": "fact",
        "title": "MCP capture",
        "content": "MCP_CAPTURE_MARKER content",
        "capture": true
    }));
    let text = res["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("pending review"), "{text}");
    let queue = f.store.review_queue(&f.project_id, None, None, 20).unwrap();
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].node.title, "MCP capture");

    // Setting forces MCP writes to pending even without capture flag.
    f.store.set_setting_str("capture.review", "true").unwrap();
    let res = call(json!({
        "kind": "fact",
        "title": "Forced capture",
        "content": "FORCED_MARKER content"
    }));
    let text = res["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("pending review"), "{text}");
    let queue = f.store.review_queue(&f.project_id, None, None, 20).unwrap();
    assert_eq!(queue.len(), 2);

    // Batch applies capture to all items and reports it once.
    let res = call(json!({
        "capture": true,
        "items": [
            { "kind": "note", "title": "Batch A", "content": "BATCH_A content" },
            { "kind": "note", "title": "Batch B", "content": "BATCH_B content" }
        ]
    }));
    let text = res["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("pending review: 2 capture(s)"), "{text}");
    assert_eq!(
        f.store
            .review_queue(&f.project_id, None, None, 50)
            .unwrap()
            .len(),
        4
    );

    // Turning the setting off restores immediate approval for normal writes.
    f.store.set_setting_str("capture.review", "false").unwrap();
    let res = call(json!({
        "kind": "fact",
        "title": "Immediate",
        "content": "IMMEDIATE_MARKER content"
    }));
    let text = res["result"]["content"][0]["text"].as_str().unwrap();
    assert!(!text.contains("pending review"), "{text}");
    let hits = f
        .store
        .hybrid_search(&f.project_id, "IMMEDIATE_MARKER", None, 10)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].node.title, "Immediate");
}

#[test]
fn pending_capture_cannot_support_and_does_not_leak_through_links_or_edges() {
    use cortex_core::api::node_detail;

    let f = fixture();
    let approved = f
        .store
        .remember(
            &f.project_id,
            RememberInput {
                kind: Some("fact".into()),
                title: "Approved evidence".into(),
                content: "APPROVED_EVIDENCE content".into(),
                status: Some("verified".into()),
                source_url: Some("https://example.test/evidence".into()),
                ..Default::default()
            },
        )
        .unwrap();
    // Capture with an evidence link from the approved node creates a supports
    // edge from approved -> pending (allowed), while pending -> approved is
    // rejected by insert_edge.
    let pending = f
        .store
        .remember(
            &f.project_id,
            RememberInput {
                kind: Some("fact".into()),
                title: "Pending capture".into(),
                content: "PENDING_CAPTURE content".into(),
                status: Some("verified".into()),
                source_url: Some("https://example.test/pending".into()),
                evidence_ids: vec![approved.node.id.clone()],
                capture: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(pending.review_state, "pending");
    let bad_link = f.store.link(
        &f.project_id,
        &pending.node.id,
        &approved.node.id,
        "supports",
        None,
    );
    assert!(
        bad_link.is_err(),
        "pending capture must not support approved node"
    );

    // Overview stats and node detail exclude the hidden pending endpoint.
    assert_eq!(f.store.stats(&f.project_id).unwrap().total_edges, 0);
    let detail = node_detail(&f.store, &f.project_id, &approved.node.id).unwrap();
    assert!(
        detail.links.is_empty(),
        "pending neighbour leaked into node_detail: {:?}",
        detail.links
    );
    assert_eq!(detail.evidence_count, 0);

    // Even a pre-existing supports edge from a hidden node is ignored by the
    // trusted-support check (defence in depth for legacy/direct rows).
    let target = f
        .store
        .remember(
            &f.project_id,
            RememberInput {
                kind: Some("claim".into()),
                title: "Target claim".into(),
                content: "TARGET_CLAIM content".into(),
                ..Default::default()
            },
        )
        .unwrap();
    f.store
        .conn()
        .execute(
            "INSERT INTO edges(project_id, from_id, to_id, relation, weight, note, created_at)
             VALUES (?1, ?2, ?3, 'supports', 1.0, NULL, 1)",
            rusqlite::params![f.project_id, pending.node.id, target.node.id],
        )
        .unwrap();
    assert!(
        !f.store
            .node_has_trusted_support(&f.project_id, &target.node.id)
            .unwrap()
    );
    // Remove that manual edge before checking post-approval visibility.
    f.store
        .conn()
        .execute(
            "DELETE FROM edges WHERE from_id = ?1 AND to_id = ?2",
            rusqlite::params![pending.node.id, target.node.id],
        )
        .unwrap();

    f.store
        .review_approve(
            &f.project_id,
            &pending.node.id,
            "checked",
            "test",
            "cargo test",
        )
        .unwrap();
    assert_eq!(f.store.stats(&f.project_id).unwrap().total_edges, 1);
    // With the capture approved, a supports edge from it is trusted again.
    // Pin the approved supporting node's content digest to match R13 trust.
    f.store
        .conn()
        .execute(
            "INSERT INTO edges(project_id, from_id, to_id, relation, weight, note, created_at, pinned_hash)
             VALUES (?1, ?2, ?3, 'supports', 1.0, NULL, 2, ?4)",
            rusqlite::params![
                f.project_id,
                pending.node.id,
                target.node.id,
                pending.node.content_hash
            ],
        )
        .unwrap();
    assert!(
        f.store
            .node_has_trusted_support(&f.project_id, &target.node.id)
            .unwrap()
    );
    let detail = node_detail(&f.store, &f.project_id, &approved.node.id).unwrap();
    assert_eq!(detail.links.len(), 1);
    assert_eq!(detail.links[0].other.id, pending.node.id);
}

#[test]
fn dedupe_never_mutates_or_promotes_a_capture() {
    let f = fixture();
    let pending = capture(&f, "Dedupe capture", "DEDUPE_CAPTURE content");
    // Same content as a new normal verified write: must not promote/mutate.
    let deduped = f
        .store
        .remember(
            &f.project_id,
            RememberInput {
                kind: Some("fact".into()),
                title: "Dedupe capture".into(),
                content: "DEDUPE_CAPTURE content".into(),
                status: Some("unverified".into()),
                source_url: Some("https://example.test/new".into()),
                evidence_ids: vec![],
                ..Default::default()
            },
        )
        .unwrap();
    assert!(deduped.deduped);
    assert_eq!(deduped.review_state, "pending");
    assert_eq!(deduped.node.id, pending.id);
    assert_eq!(deduped.node.status, "unverified");
    assert!(deduped.node.source_url.is_none());
    assert_eq!(deduped.edges_added, 0);

    // Even a verified write with source evidence cannot bypass review via dedupe.
    let blocked = f
        .store
        .remember(
            &f.project_id,
            RememberInput {
                kind: Some("fact".into()),
                title: "Dedupe capture".into(),
                content: "DEDUPE_CAPTURE content".into(),
                status: Some("verified".into()),
                source_url: Some("https://example.test/verified".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(blocked.deduped);
    assert_eq!(blocked.review_state, "pending");
    assert_eq!(blocked.node.status, "unverified");

    // After approval, the normal dedupe upgrade path works again.
    f.store
        .review_approve(&f.project_id, &pending.id, "ok", "user", "alice")
        .unwrap();
    let promoted = f
        .store
        .remember(
            &f.project_id,
            RememberInput {
                kind: Some("fact".into()),
                title: "Dedupe capture".into(),
                content: "DEDUPE_CAPTURE content".into(),
                status: Some("verified".into()),
                source_url: Some("https://example.test/verified".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(promoted.deduped);
    assert_eq!(promoted.review_state, "approved");
    assert_eq!(promoted.node.status, "verified");

    // Rejected tombstones also refuse dedupe mutation.
    let rejected = capture(&f, "Rejected dedupe", "REJECTED_DEDUPE content");
    f.store
        .review_reject(&f.project_id, &rejected.id, "no")
        .unwrap();
    let again = f
        .store
        .remember(
            &f.project_id,
            RememberInput {
                kind: Some("fact".into()),
                title: "Rejected dedupe".into(),
                content: "REJECTED_DEDUPE content".into(),
                status: Some("verified".into()),
                source_url: Some("https://example.test/verified".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(again.deduped);
    assert_eq!(again.review_state, "rejected");
    assert_eq!(again.node.status, "unverified");
}

#[test]
fn review_reason_and_evidence_are_control_free_and_redacted() {
    let f = fixture();
    let pending = capture(&f, "Sanitize capture", "SANITIZE_MARKER");
    let reason = "\u{1b}[31mchecked\u{202e} key=sk-abcdefghijklmnopqrstuvwxyz";
    let approved = f
        .store
        .review_approve(
            &f.project_id,
            &pending.id,
            reason,
            "test",
            "cargo test\u{1b}[0m\u{2066}name",
        )
        .unwrap();
    assert!(!approved.reason.contains('\u{1b}'));
    assert!(!approved.reason.contains('\u{202e}'));
    assert!(!approved.reason.contains("sk-abcdefghijklmnopqrstuvwxyz"));
    assert!(approved.reason.contains("checked"));
    assert!(!approved.evidence_ref.contains('\u{1b}'));
    assert!(!approved.evidence_ref.contains('\u{2066}'));
}

#[test]
fn concurrent_same_review_decision_has_one_winner_and_one_event() {
    use std::sync::{Arc, Barrier};

    let f = fixture();
    let pending = capture(&f, "Concurrent capture", "CONCURRENT_MARKER");
    let paths = f._dir.path().join("data");
    let barrier = Arc::new(Barrier::new(3));
    let mut handles = Vec::new();
    for _ in 0..2 {
        let paths = paths.clone();
        let barrier = barrier.clone();
        let project_id = f.project_id.clone();
        let node_id = pending.id.clone();
        handles.push(std::thread::spawn(move || {
            let store = Store::open(&CorePaths::new(paths)).unwrap();
            barrier.wait();
            store
                .review_approve(&project_id, &node_id, "ok", "test", "cargo test")
                .map(|_| "approved")
        }));
    }
    barrier.wait();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let successes: Vec<&str> = results
        .iter()
        .filter_map(|r| r.as_ref().ok().copied())
        .collect();
    assert_eq!(
        successes.len(),
        1,
        "exactly one same decision must win: {results:?}"
    );
    assert_eq!(
        f.store.review_state(&f.project_id, &pending.id).unwrap(),
        "approved"
    );
    let events = f.store.review_events(&f.project_id, &pending.id).unwrap();
    assert_eq!(
        events
            .iter()
            .map(|e| e.decision.as_str())
            .collect::<Vec<_>>(),
        vec!["captured", "approved"]
    );
}

#[test]
fn a_decision_can_be_taken_back_and_the_history_keeps_it() {
    let f = fixture();
    let node = capture(&f, "Undo me", "UNDO_MARKER quokka");
    let hits = |f: &Fixture| {
        f.store
            .hybrid_search(&f.project_id, "UNDO_MARKER quokka", None, 10)
            .unwrap()
            .len()
    };
    assert!(f.store.review_reopen(&f.project_id, &node.id).is_err());

    f.store
        .review_approve(&f.project_id, &node.id, "ok", "test", "cargo test")
        .unwrap();
    assert_eq!(hits(&f), 1);
    let item = f.store.review_reopen(&f.project_id, &node.id).unwrap();
    assert_eq!(item.state, "pending");
    assert_eq!((item.reason.as_str(), item.evidence_ref.as_str()), ("", ""));
    assert!(item.reviewed_at.is_none());
    assert_eq!(hits(&f), 0, "a capture without a decision is not recalled");

    f.store
        .review_reject(&f.project_id, &node.id, "wrong button")
        .unwrap();
    f.store.review_reopen(&f.project_id, &node.id).unwrap();
    let decisions: Vec<String> = f
        .store
        .review_events(&f.project_id, &node.id)
        .unwrap()
        .into_iter()
        .map(|e| e.decision)
        .collect();
    assert_eq!(
        decisions,
        ["captured", "approved", "captured", "rejected", "captured"]
    );
}
