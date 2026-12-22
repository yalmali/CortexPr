use std::fs;

use cortex_core::config::CorePaths;
use cortex_core::context::{ContextPackOptions, SelectionReason};
use cortex_core::model::RememberInput;
use cortex_core::store::Store;
use serde_json::json;

struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    pid: String,
    ws: std::path::PathBuf,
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
        ws,
    }
}

fn remember(f: &Fixture, input: RememberInput) -> cortex_core::model::Node {
    f.store.remember(&f.pid, input).unwrap().node
}

fn search_text(f: &Fixture, query: &str) -> String {
    let response =
        cortex_core::mcp::call_tool(&f.store, &f.pid, "search", Some(json!({ "query": query })));
    response["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[test]
fn query_aware_snippets_show_end_target_within_budget() {
    let f = fixture();
    f.store.set_setting_str("skills.suggest", "false").unwrap();
    f.store
        .set_setting_str("context.include_code", "false")
        .unwrap();
    let filler = "Unrelated filler sentence about logistics and scheduling. ".repeat(80);
    let content =
        format!("{filler}\n\nThe final sentence mentions Zephyrquartz beacon exactly once.");
    let node = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "Long logistics note".into(),
            content: content.clone(),
            ..Default::default()
        },
    );

    let pack = f
        .store
        .build_context_pack(&f.pid, "Zephyrquartz", 1200, &[])
        .unwrap();
    let item = pack
        .sections
        .iter()
        .flat_map(|s| &s.items)
        .find(|i| i.node_id == node.id)
        .expect("long node should be selected");
    assert!(
        item.snippet.contains("Zephyrquartz"),
        "context snippet missed target: {}",
        item.snippet
    );
    assert!(
        item.snippet.chars().count() <= 460,
        "snippet grew past section budget: {}",
        item.snippet.chars().count()
    );
    assert!(pack.text.contains("Zephyrquartz"));
    assert!(pack.tokens_est <= pack.budget_tokens);

    let hit = search_text(&f, "Zephyrquartz");
    assert!(hit.contains("Zephyrquartz"), "{hit}");
    assert!(
        !hit.contains("Unrelated filler sentence about logistics"),
        "search excerpt was not query-centred: {hit}"
    );
    assert!(
        hit.len() < 900,
        "search output expanded unexpectedly: {hit}"
    );
}

#[test]
fn summary_source_falls_back_to_content_when_query_matches_only_content() {
    let f = fixture();
    let node = remember(
        &f,
        RememberInput {
            kind: Some("note".into()),
            title: "Summary versus content".into(),
            summary: Some("Generic warehouse overview without the marker.".into()),
            content: format!(
                "{}\n\nThe hidden detail is Cobaltsprocket.",
                "Routine paragraph text about shelving. ".repeat(30)
            ),
            ..Default::default()
        },
    );
    let hit = search_text(&f, "Cobaltsprocket");
    assert!(hit.contains(&node.id), "{hit}");
    assert!(
        hit.contains("Cobaltsprocket"),
        "content match should win over a non-matching summary: {hit}"
    );
    assert!(
        !hit.contains("Generic warehouse overview"),
        "non-matching summary should not hide the content match: {hit}"
    );
}

#[test]
fn fenced_code_snippet_stays_balanced_and_bounded() {
    let f = fixture();
    let code = format!(
        "```rust\n{}\nlet result = compute_delta_target();\n```",
        (0..18)
            .map(|i| format!("let step_{i} = {i} * 2;"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let content = format!("{}\n\n{code}", "Prose before the fenced block. ".repeat(30));
    let node = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "Code example note".into(),
            content,
            ..Default::default()
        },
    );
    let pack = f
        .store
        .build_context_pack(&f.pid, "compute_delta_target", 1200, &[])
        .unwrap();
    let item = pack
        .sections
        .iter()
        .flat_map(|s| &s.items)
        .find(|i| i.node_id == node.id)
        .expect("code note should be selected");
    assert!(item.snippet.contains("compute_delta_target"));
    assert_eq!(
        item.snippet.matches("```").count(),
        2,
        "pack fence lost a boundary: {}",
        item.snippet
    );
    assert!(item.snippet.chars().count() <= 460);

    let hit = search_text(&f, "compute_delta_target");
    assert!(hit.contains("compute_delta_target"), "{hit}");
    assert_eq!(
        hit.matches("```").count(),
        2,
        "search fence lost a boundary: {hit}"
    );
    assert!(hit.len() < 1200, "{hit}");
}

#[test]
fn evidence_trail_reports_supports_contradictions_and_gaps() {
    let f = fixture();
    let target = remember(
        &f,
        RememberInput {
            kind: Some("claim".into()),
            title: "Target claim".into(),
            content: "Target claim content with Targetclaim marker.".into(),
            confidence: Some(0.42),
            ..Default::default()
        },
    );
    let support = remember(
        &f,
        RememberInput {
            kind: Some("source".into()),
            title: "Primary source".into(),
            content: "Supporting local evidence.".into(),
            source_url: Some("https://example.invalid/support".into()),
            ..Default::default()
        },
    );
    let counter = remember(
        &f,
        RememberInput {
            kind: Some("source".into()),
            title: "Counter source".into(),
            content: "Contradicting local evidence.".into(),
            source_url: Some("https://example.invalid/counter".into()),
            ..Default::default()
        },
    );
    f.store
        .link(&f.pid, &support.id, &target.id, "supports", None)
        .unwrap();
    f.store
        .link(&f.pid, &counter.id, &target.id, "contradicts", None)
        .unwrap();

    let trail = f.store.evidence_trail(&f.pid, &target.id).unwrap();
    assert_eq!(trail.node_id, target.id);
    assert!(trail.summary.contains("Targetclaim"));
    assert_eq!(trail.approved_trusted_supports.len(), 1);
    assert_eq!(trail.approved_trusted_supports[0].node_id, support.id);
    assert_eq!(trail.approved_contradictions.len(), 1);
    assert_eq!(trail.approved_contradictions[0].node_id, counter.id);
    assert!(trail.mixed_recorded_outcomes);
    assert!(!trail.gaps.contains(&"url_only".to_string()));

    // URL-only and no-support gaps.
    let url_only = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "URL only fact".into(),
            content: "Backed only by a URL.".into(),
            source_url: Some("https://example.invalid/only".into()),
            ..Default::default()
        },
    );
    let url_trail = f.store.evidence_trail(&f.pid, &url_only.id).unwrap();
    assert!(url_trail.gaps.contains(&"url_only".to_string()));
    let bare = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "Bare fact".into(),
            content: "No evidence at hand.".into(),
            ..Default::default()
        },
    );
    let bare_trail = f.store.evidence_trail(&f.pid, &bare.id).unwrap();
    assert!(bare_trail.gaps.contains(&"no_support".to_string()));

    // Provenance-unverifiable gap.
    let dead_ref = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "Dead reference".into(),
            content: "Details live in `src/does_not_exist.rs`.".into(),
            ..Default::default()
        },
    );
    let dead_trail = f.store.evidence_trail(&f.pid, &dead_ref.id).unwrap();
    assert!(
        dead_trail
            .gaps
            .contains(&"provenance_unverifiable".to_string()),
        "{:?}",
        dead_trail.gaps
    );

    // File-stale gap.
    fs::create_dir_all(f.ws.join("src")).unwrap();
    fs::write(f.ws.join("src/live.rs"), "v1\n").unwrap();
    let file_node = remember(
        &f,
        RememberInput {
            kind: Some("file".into()),
            title: "Live file".into(),
            content: "Notes about src/live.rs.".into(),
            file_path: Some("src/live.rs".into()),
            ..Default::default()
        },
    );
    fs::write(f.ws.join("src/live.rs"), "v2 changed\n").unwrap();
    let file_trail = f.store.evidence_trail(&f.pid, &file_node.id).unwrap();
    assert!(file_trail.gaps.contains(&"file_stale".to_string()));
}

#[test]
fn evidence_trail_ignores_pending_rejected_and_hides_secret_evidence() {
    let f = fixture();
    let target = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "Stable target".into(),
            content: "Stable target content Stabletarget.".into(),
            ..Default::default()
        },
    );
    let pending = remember(
        &f,
        RememberInput {
            kind: Some("source".into()),
            title: "Pending evidence".into(),
            content: "PENDING_SECRET_MARKER must not count.".into(),
            capture: true,
            ..Default::default()
        },
    );
    let rejected = remember(
        &f,
        RememberInput {
            kind: Some("source".into()),
            title: "Rejected evidence".into(),
            content: "REJECTED_SECRET_MARKER must not count.".into(),
            capture: true,
            ..Default::default()
        },
    );
    f.store
        .review_reject(&f.pid, &rejected.id, "not trustworthy")
        .unwrap();
    let secret = remember(
        &f,
        RememberInput {
            kind: Some("source".into()),
            title: "SECRET_COUNTER_TITLE".into(),
            content: "SECRET_COUNTER_CONTENT".into(),
            tags: vec!["secret".into()],
            ..Default::default()
        },
    );
    for id in [&pending.id, &rejected.id, &secret.id] {
        f.store
            .link(&f.pid, id, &target.id, "contradicts", None)
            .unwrap();
    }
    let trail = f.store.evidence_trail(&f.pid, &target.id).unwrap();
    assert!(
        trail.approved_contradictions.is_empty(),
        "pending/rejected/secret evidence counted: {:?}",
        trail.approved_contradictions
    );
    assert!(!trail.mixed_recorded_outcomes);
    let serialized = serde_json::to_string(&trail).unwrap();
    for forbidden in [
        &pending.id,
        &rejected.id,
        &secret.id,
        "SECRET_COUNTER_TITLE",
        "SECRET_COUNTER_CONTENT",
        "PENDING_SECRET_MARKER",
        "REJECTED_SECRET_MARKER",
    ] {
        assert!(
            !serialized.contains(forbidden),
            "trail leaked {forbidden}: {serialized}"
        );
    }
    // Secret-tagged target itself is withheld without echoing its ID.
    let secret_target = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "SECRET_TARGET_TITLE".into(),
            content: "SECRET_TARGET_CONTENT".into(),
            tags: vec!["sensitivity:secret".into()],
            ..Default::default()
        },
    );
    let err = f
        .store
        .evidence_trail(&f.pid, &secret_target.id)
        .unwrap_err();
    let msg = err.to_string();
    assert!(!msg.contains(&secret_target.id), "{msg}");
    assert!(!msg.contains("SECRET_TARGET"), "{msg}");
}

#[test]
fn context_pack_marks_disputed_and_keeps_status_confidence_and_explain_equality() {
    let f = fixture();
    f.store.set_setting_str("skills.suggest", "false").unwrap();
    f.store
        .set_setting_str("context.include_code", "false")
        .unwrap();
    let target = remember(
        &f,
        RememberInput {
            kind: Some("claim".into()),
            title: "Disputed target".into(),
            content: "Disputedtarget marker lives here.".into(),
            status: Some("hypothesis".into()),
            confidence: Some(0.42),
            ..Default::default()
        },
    );
    let counter = remember(
        &f,
        RememberInput {
            kind: Some("source".into()),
            title: "Trusted counter".into(),
            content: "Contradictory evidence for Disputedtarget.".into(),
            source_url: Some("https://example.invalid/counter".into()),
            ..Default::default()
        },
    );
    f.store
        .link(&f.pid, &counter.id, &target.id, "contradicts", None)
        .unwrap();

    let plain = f
        .store
        .build_context_pack_with(
            &f.pid,
            "Disputedtarget",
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
            "Disputedtarget",
            1200,
            &[],
            &ContextPackOptions {
                explain: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(plain.text, explained.text);
    let item = plain
        .sections
        .iter()
        .flat_map(|s| &s.items)
        .find(|i| i.node_id == target.id)
        .unwrap();
    assert_eq!(item.status, "hypothesis");
    assert_eq!(item.confidence, 0.42);
    assert!(
        plain.text.contains("DISPUTED (approved contradiction)"),
        "{}",
        plain.text
    );
    let explained_item = explained
        .sections
        .iter()
        .flat_map(|s| &s.items)
        .find(|i| i.node_id == target.id)
        .unwrap();
    assert!(
        explained_item
            .selection_reasons
            .contains(&SelectionReason::TextMatch),
        "{:?}",
        explained_item.selection_reasons
    );
    let line = plain
        .text
        .lines()
        .find(|l| l.contains(&format!("[{}]", target.id)))
        .unwrap();
    assert!(line.contains("HYPOTHESIS"), "{line}");
    assert!(line.contains("conf=0.42"), "{line}");
    assert!(line.contains("DISPUTED (approved contradiction)"), "{line}");

    // Unapproved or secret contradictions must not add the warning.
    let quiet = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "Quiet target".into(),
            content: "Quiettarget marker.".into(),
            ..Default::default()
        },
    );
    let pending = remember(
        &f,
        RememberInput {
            kind: Some("source".into()),
            title: "Pending contradiction".into(),
            content: "PENDING_CONTRA content".into(),
            capture: true,
            ..Default::default()
        },
    );
    let secret = remember(
        &f,
        RememberInput {
            kind: Some("source".into()),
            title: "SECRET_CONTRA_TITLE".into(),
            content: "SECRET_CONTRA_CONTENT".into(),
            tags: vec!["secret".into()],
            ..Default::default()
        },
    );
    for id in [&pending.id, &secret.id] {
        f.store
            .link(&f.pid, id, &quiet.id, "contradicts", None)
            .unwrap();
    }
    let pack = f
        .store
        .build_context_pack(&f.pid, "Quiettarget", 1000, &[])
        .unwrap();
    let quiet_line = pack
        .text
        .lines()
        .find(|l| l.contains(&format!("[{}]", quiet.id)))
        .unwrap_or_else(|| panic!("quiet target missing: {}", pack.text));
    assert!(
        !quiet_line.contains("DISPUTED"),
        "unapproved/secret contradiction marked node: {quiet_line}"
    );
    assert!(!pack.text.contains("SECRET_CONTRA_TITLE"));
    assert!(!pack.text.contains("SECRET_CONTRA_CONTENT"));
    assert!(!pack.text.contains(&secret.id));
}
