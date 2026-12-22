use std::fs;

use cortex_core::config::CorePaths;
use cortex_core::context::ContextPackOptions;
use cortex_core::model::{Node, RememberInput};
use cortex_core::store::Store;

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
    let project = store.ensure_project_at(&ws).unwrap();
    Fixture {
        _dir: dir,
        store,
        pid: project.id,
    }
}

fn remember(f: &Fixture, input: RememberInput) -> Node {
    f.store.remember(&f.pid, input).unwrap().node
}

fn capture(f: &Fixture, title: &str, content: &str) -> Node {
    remember(
        f,
        RememberInput {
            kind: Some("note".into()),
            title: title.into(),
            content: content.into(),
            capture: true,
            ..Default::default()
        },
    )
}

#[test]
fn review_capture_pins_content_and_rejects_stale_approval() {
    let f = fixture();
    let pending = capture(&f, "Pinned capture", "ORIGINAL_PIN_CONTENT");

    let item = f.store.review_item(&f.pid, &pending.id).unwrap();
    assert_eq!(item.pin_state, "pinned");
    let queue = f.store.review_queue(&f.pid, None, None, 20).unwrap();
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].pin_state, "pinned");

    // Re-remembering identical pending content dedupes without resetting pin.
    let deduped = f
        .store
        .remember(
            &f.pid,
            RememberInput {
                kind: Some("note".into()),
                title: "Pinned capture".into(),
                content: "ORIGINAL_PIN_CONTENT".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(deduped.deduped);
    assert_eq!(deduped.review_state, "pending");
    assert_eq!(
        f.store.review_item(&f.pid, &pending.id).unwrap().pin_state,
        "pinned"
    );

    // Editing the pending node changes its content hash -> pin is stale.
    f.store
        .update_node(
            &f.pid,
            &pending.id,
            None,
            Some("CHANGED_AFTER_CAPTURE"),
            None,
            None,
            None,
        )
        .unwrap();
    assert_eq!(
        f.store.review_item(&f.pid, &pending.id).unwrap().pin_state,
        "stale"
    );
    let events_before = f.store.review_events(&f.pid, &pending.id).unwrap();
    assert_eq!(events_before.len(), 1);

    let err = f
        .store
        .review_approve(
            &f.pid,
            &pending.id,
            "trying stale approval",
            "test",
            "cargo test",
        )
        .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("changed since capture") && msg.contains("stale"),
        "{msg}"
    );
    assert_eq!(
        f.store.review_state(&f.pid, &pending.id).unwrap(),
        "pending"
    );
    assert_eq!(
        f.store.review_events(&f.pid, &pending.id).unwrap().len(),
        1,
        "failed approval must not append an event"
    );
    assert_eq!(
        f.store.review_item(&f.pid, &pending.id).unwrap().state,
        "pending"
    );

    // Reject is always allowed, and re-approval after reject hits the same stale check.
    let rejected = f
        .store
        .review_reject(&f.pid, &pending.id, "content changed after capture")
        .unwrap();
    assert_eq!(rejected.state, "rejected");
    assert_eq!(rejected.pin_state, "stale");
    assert_eq!(f.store.review_events(&f.pid, &pending.id).unwrap().len(), 2);
    let err = f
        .store
        .review_approve(
            &f.pid,
            &pending.id,
            "re-approve stale",
            "test",
            "cargo test",
        )
        .unwrap_err();
    assert!(err.to_string().contains("stale"), "{err}");
    assert_eq!(
        f.store.review_state(&f.pid, &pending.id).unwrap(),
        "rejected"
    );
    assert_eq!(f.store.review_events(&f.pid, &pending.id).unwrap().len(), 2);

    // A fresh capture gets a fresh pin and can be approved.
    let fresh = capture(&f, "Fresh capture", "FRESH_PIN_CONTENT");
    let approved = f
        .store
        .review_approve(
            &f.pid,
            &fresh.id,
            "verified fresh capture",
            "test",
            "cargo test evidence_pins",
        )
        .unwrap();
    assert_eq!(approved.state, "approved");
    assert_eq!(approved.pin_state, "pinned");
}

#[test]
fn legacy_unpinned_review_row_shows_unpinned_and_can_be_approved() {
    let f = fixture();
    let pending = capture(&f, "Legacy capture", "LEGACY_REVIEW_CONTENT");
    f.store
        .conn()
        .execute(
            "UPDATE review_items SET content_hash = NULL WHERE node_id = ?1",
            [&pending.id],
        )
        .unwrap();

    let item = f.store.review_item(&f.pid, &pending.id).unwrap();
    assert_eq!(item.pin_state, "unpinned");
    let queue = f.store.review_queue(&f.pid, None, None, 20).unwrap();
    assert_eq!(queue[0].pin_state, "unpinned");

    // Legacy row is explicitly unpinned (not silently pinned): edits do not
    // block approval and pin_state remains unpinned.
    f.store
        .update_node(
            &f.pid,
            &pending.id,
            None,
            Some("LEGACY_REVIEW_CONTENT_EDITED"),
            None,
            None,
            None,
        )
        .unwrap();
    let item = f.store.review_item(&f.pid, &pending.id).unwrap();
    assert_eq!(item.pin_state, "unpinned");
    let approved = f
        .store
        .review_approve(
            &f.pid,
            &pending.id,
            "human reviewed legacy capture",
            "user",
            "local reviewer",
        )
        .unwrap();
    assert_eq!(approved.state, "approved");
    assert_eq!(approved.pin_state, "unpinned");
}

#[test]
fn support_edge_pin_becomes_stale_when_evidence_content_changes() {
    let f = fixture();
    let target = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "Supported target".into(),
            content: "SUPPORTED_TARGET_CONTENT".into(),
            ..Default::default()
        },
    );
    let evidence = remember(
        &f,
        RememberInput {
            kind: Some("source".into()),
            title: "Pinned evidence".into(),
            content: "EVIDENCE_V1".into(),
            source_url: Some("https://example.invalid/evidence".into()),
            ..Default::default()
        },
    );
    let edge = f
        .store
        .link(&f.pid, &evidence.id, &target.id, "supports", None)
        .unwrap();
    assert_eq!(
        edge.pinned_hash.as_deref(),
        Some(evidence.content_hash.as_str())
    );
    assert!(
        f.store
            .node_has_trusted_support(&f.pid, &target.id)
            .unwrap()
    );
    let trail = f.store.evidence_trail(&f.pid, &target.id).unwrap();
    assert_eq!(trail.approved_trusted_supports.len(), 1);
    assert_eq!(trail.approved_trusted_supports[0].node_id, evidence.id);
    assert_eq!(trail.approved_trusted_supports[0].pin_state, "pinned");
    assert!(trail.unpinned_supports.is_empty());
    assert!(trail.stale_supports.is_empty());
    assert!(!trail.gaps.contains(&"support_stale".to_string()));

    // Editing the source node (retrieved status allows in-place edits) changes
    // its content hash while the edge keeps its capture-time pin.
    let updated = f
        .store
        .update_node(
            &f.pid,
            &evidence.id,
            None,
            Some("EVIDENCE_V2_CHANGED"),
            None,
            None,
            None,
        )
        .unwrap();
    assert_ne!(updated.content_hash, evidence.content_hash);

    assert!(
        !f.store
            .node_has_trusted_support(&f.pid, &target.id)
            .unwrap()
    );
    let trail = f.store.evidence_trail(&f.pid, &target.id).unwrap();
    assert!(trail.approved_trusted_supports.is_empty());
    assert!(trail.unpinned_supports.is_empty());
    assert_eq!(trail.stale_supports.len(), 1);
    assert_eq!(trail.stale_supports[0].node_id, evidence.id);
    assert_eq!(trail.stale_supports[0].pin_state, "stale");
    assert!(
        trail.gaps.contains(&"support_stale".to_string()),
        "{:?}",
        trail.gaps
    );
    assert!(!trail.gaps.contains(&"no_support".to_string()));
    assert!(!trail.gaps.contains(&"support_unpinned".to_string()));
    assert!(!trail.mixed_recorded_outcomes);
}

#[test]
fn stale_contradiction_loses_disputed_warning_and_keeps_explain_text_equal() {
    let f = fixture();
    f.store.set_setting_str("skills.suggest", "false").unwrap();
    f.store
        .set_setting_str("context.include_code", "false")
        .unwrap();
    let target = remember(
        &f,
        RememberInput {
            kind: Some("claim".into()),
            title: "Disputed claim".into(),
            content: "STALE_DISPUTE_MARKER target body".into(),
            status: Some("hypothesis".into()),
            confidence: Some(0.42),
            ..Default::default()
        },
    );
    let counter = remember(
        &f,
        RememberInput {
            kind: Some("source".into()),
            title: "Counter evidence".into(),
            content: "COUNTER_V1 for STALE_DISPUTE_MARKER".into(),
            source_url: Some("https://example.invalid/counter".into()),
            ..Default::default()
        },
    );
    let edge = f
        .store
        .link(&f.pid, &counter.id, &target.id, "contradicts", None)
        .unwrap();
    assert_eq!(
        edge.pinned_hash.as_deref(),
        Some(counter.content_hash.as_str())
    );
    assert!(
        f.store
            .node_has_approved_trusted_contradiction(&f.pid, &target.id)
            .unwrap()
    );

    let plain = f
        .store
        .build_context_pack_with(
            &f.pid,
            "STALE_DISPUTE_MARKER",
            1200,
            &[],
            &ContextPackOptions {
                explain: false,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(
        plain.text.contains("DISPUTED (approved contradiction)"),
        "{}",
        plain.text
    );

    // Change the counter node content so the contradiction pin is stale.
    f.store
        .update_node(
            &f.pid,
            &counter.id,
            None,
            Some("COUNTER_V2_CHANGED for STALE_DISPUTE_MARKER"),
            None,
            None,
            None,
        )
        .unwrap();
    assert!(
        !f.store
            .node_has_approved_trusted_contradiction(&f.pid, &target.id)
            .unwrap()
    );
    let trail = f.store.evidence_trail(&f.pid, &target.id).unwrap();
    assert!(trail.approved_contradictions.is_empty());
    assert_eq!(trail.stale_contradictions.len(), 1);
    assert_eq!(trail.stale_contradictions[0].node_id, counter.id);
    assert_eq!(trail.stale_contradictions[0].pin_state, "stale");

    let plain = f
        .store
        .build_context_pack_with(
            &f.pid,
            "STALE_DISPUTE_MARKER",
            1200,
            &[],
            &ContextPackOptions {
                explain: false,
                ..Default::default()
            },
        )
        .unwrap();
    let explained = f
        .store
        .build_context_pack_with(
            &f.pid,
            "STALE_DISPUTE_MARKER",
            1200,
            &[],
            &ContextPackOptions {
                explain: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(plain.text, explained.text);
    assert!(!plain.text.contains("DISPUTED"), "{}", plain.text);
}

#[test]
fn legacy_unpinned_edge_is_not_trusted_and_reported_in_unpinned_lists() {
    let f = fixture();
    let target = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "Legacy supported target".into(),
            content: "LEGACY_SUPPORT_TARGET".into(),
            ..Default::default()
        },
    );
    let support = remember(
        &f,
        RememberInput {
            kind: Some("source".into()),
            title: "Legacy support evidence".into(),
            content: "LEGACY_SUPPORT_EVIDENCE".into(),
            ..Default::default()
        },
    );
    f.store
        .link(&f.pid, &support.id, &target.id, "supports", None)
        .unwrap();
    f.store
        .conn()
        .execute(
            "UPDATE edges SET pinned_hash = NULL
             WHERE from_id = ?1 AND to_id = ?2 AND relation = 'supports'",
            rusqlite::params![support.id, target.id],
        )
        .unwrap();

    assert!(
        !f.store
            .node_has_trusted_support(&f.pid, &target.id)
            .unwrap()
    );
    let trail = f.store.evidence_trail(&f.pid, &target.id).unwrap();
    assert!(trail.approved_trusted_supports.is_empty());
    assert!(trail.stale_supports.is_empty());
    assert_eq!(trail.unpinned_supports.len(), 1);
    assert_eq!(trail.unpinned_supports[0].node_id, support.id);
    assert_eq!(trail.unpinned_supports[0].pin_state, "unpinned");
    assert!(
        trail.gaps.contains(&"support_unpinned".to_string()),
        "{:?}",
        trail.gaps
    );
    assert!(!trail.gaps.contains(&"no_support".to_string()));
    // Unpinned support cannot be used to verify the target.
    let err = f
        .store
        .update_node(&f.pid, &target.id, None, None, Some("verified"), None, None)
        .unwrap_err();
    assert!(
        err.to_string().contains("requires trusted evidence"),
        "{err}"
    );

    // Same for a legacy unpinned contradiction.
    let counter = remember(
        &f,
        RememberInput {
            kind: Some("source".into()),
            title: "Legacy counter evidence".into(),
            content: "LEGACY_COUNTER_EVIDENCE".into(),
            ..Default::default()
        },
    );
    f.store
        .link(&f.pid, &counter.id, &target.id, "contradicts", None)
        .unwrap();
    f.store
        .conn()
        .execute(
            "UPDATE edges SET pinned_hash = NULL
             WHERE from_id = ?1 AND to_id = ?2 AND relation = 'contradicts'",
            rusqlite::params![counter.id, target.id],
        )
        .unwrap();
    assert!(
        !f.store
            .node_has_approved_trusted_contradiction(&f.pid, &target.id)
            .unwrap()
    );
    let trail = f.store.evidence_trail(&f.pid, &target.id).unwrap();
    assert!(trail.approved_contradictions.is_empty());
    assert_eq!(trail.unpinned_contradictions.len(), 1);
    assert_eq!(trail.unpinned_contradictions[0].node_id, counter.id);
    assert_eq!(trail.unpinned_contradictions[0].pin_state, "unpinned");
}

#[test]
fn hidden_and_secret_evidence_is_omitted_from_trusted_and_pin_lists() {
    let f = fixture();
    let target = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "Visibility target".into(),
            content: "VISIBILITY_TARGET".into(),
            ..Default::default()
        },
    );
    let secret = remember(
        &f,
        RememberInput {
            kind: Some("source".into()),
            title: "SECRET_PIN_TITLE".into(),
            content: "SECRET_PIN_CONTENT".into(),
            tags: vec!["secret".into()],
            ..Default::default()
        },
    );
    let pending = remember(
        &f,
        RememberInput {
            kind: Some("source".into()),
            title: "Pending evidence".into(),
            content: "PENDING_PIN_CONTENT".into(),
            capture: true,
            ..Default::default()
        },
    );
    let rejected = remember(
        &f,
        RememberInput {
            kind: Some("source".into()),
            title: "Rejected evidence".into(),
            content: "REJECTED_PIN_CONTENT".into(),
            capture: true,
            ..Default::default()
        },
    );
    f.store
        .review_reject(&f.pid, &rejected.id, "not trustworthy")
        .unwrap();
    for (id, relation) in [
        (&secret.id, "supports"),
        (&secret.id, "contradicts"),
        (&pending.id, "contradicts"),
        (&rejected.id, "contradicts"),
    ] {
        f.store
            .link(&f.pid, id, &target.id, relation, None)
            .unwrap();
    }
    let trail = f.store.evidence_trail(&f.pid, &target.id).unwrap();
    assert!(trail.approved_trusted_supports.is_empty());
    assert!(trail.approved_contradictions.is_empty());
    assert!(trail.unpinned_supports.is_empty());
    assert!(trail.stale_supports.is_empty());
    assert!(trail.unpinned_contradictions.is_empty());
    assert!(trail.stale_contradictions.is_empty());
    assert!(!trail.mixed_recorded_outcomes);
    assert!(
        trail.gaps.contains(&"no_support".to_string()),
        "{:?}",
        trail.gaps
    );
    let serialized = serde_json::to_string(&trail).unwrap();
    for forbidden in [
        &secret.id,
        &pending.id,
        &rejected.id,
        "SECRET_PIN_TITLE",
        "SECRET_PIN_CONTENT",
        "PENDING_PIN_CONTENT",
        "REJECTED_PIN_CONTENT",
    ] {
        assert!(
            !serialized.contains(forbidden),
            "trail leaked {forbidden}: {serialized}"
        );
    }
}

#[test]
fn review_and_evidence_pins_are_project_scoped() {
    let f = fixture();
    let other_dir = f._dir.path().join("other-workspace");
    fs::create_dir_all(&other_dir).unwrap();
    let other = f.store.ensure_project_at(&other_dir).unwrap();
    let target = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "Scoped target".into(),
            content: "SCOPED_TARGET_CONTENT".into(),
            ..Default::default()
        },
    );
    let pending = capture(&f, "Scoped capture", "SCOPED_CAPTURE_CONTENT");
    assert!(f.store.review_item(&other.id, &pending.id).is_err());
    assert!(
        f.store
            .review_approve(&other.id, &pending.id, "wrong project", "user", "x")
            .is_err()
    );
    assert_eq!(
        f.store.review_state(&f.pid, &pending.id).unwrap(),
        "pending"
    );
    assert!(f.store.evidence_trail(&other.id, &target.id).is_err());
    assert!(
        f.store
            .link(&other.id, &target.id, &pending.id, "contradicts", None)
            .is_err()
    );
}
