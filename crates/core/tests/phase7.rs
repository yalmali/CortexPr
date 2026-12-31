use std::fs;

use cortex_core::api::search_lite;
use cortex_core::config::CorePaths;
use cortex_core::model::RememberInput;
use cortex_core::store::Store;

struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    project_id: String,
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
        project_id: project.id,
        ws,
    }
}

fn remember(f: &Fixture, input: RememberInput) -> cortex_core::model::Node {
    f.store.remember(&f.project_id, input).unwrap().node
}

#[test]
fn crlf_checkout_does_not_break_embedded_plugin_hash() {
    use cortex_core::opencode_plugin::{
        OPENCODE_PLUGIN_SHA256, OPENCODE_PLUGIN_SOURCE, normalize_lf_bytes, sha256_hex,
        verify_embedded_plugin,
    };

    verify_embedded_plugin().expect("LF checkout verifies");
    let crlf: Vec<u8> = OPENCODE_PLUGIN_SOURCE.replace('\n', "\r\n").into_bytes();
    assert_ne!(
        sha256_hex(&crlf),
        OPENCODE_PLUGIN_SHA256,
        "raw CRLF bytes differ from the LF-pinned hash"
    );
    assert_eq!(
        sha256_hex(&normalize_lf_bytes(&crlf)),
        OPENCODE_PLUGIN_SHA256,
        "normalised CRLF checkout must match the pinned hash"
    );
    assert_eq!(normalize_lf_bytes(b"a\r\nb\rc\n"), b"a\nb\nc\n".to_vec());
}

#[test]
fn provenance_grade_resolves_and_marks_dead_refs() {
    let f = fixture();
    fs::create_dir_all(f.ws.join("src")).unwrap();
    fs::write(f.ws.join("src/lib.rs"), "pub fn answer() -> u32 { 42 }\n").unwrap();

    let ok = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "Library entry".into(),
            content: "The entry point lives in `src/lib.rs:1`.".into(),
            ..Default::default()
        },
    );
    let prov = ok.provenance.as_ref().expect("file ref should be graded");
    assert_eq!(prov.grade, "resolved");
    assert_eq!(prov.refs, 1);
    assert!(prov.dead_refs.is_empty());
    let json = serde_json::to_value(&ok).unwrap();
    assert_eq!(json["provenance"]["grade"], "resolved");

    let bad = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "Missing module".into(),
            content: "Handled by `src/gone.rs`.".into(),
            ..Default::default()
        },
    );
    let prov = bad.provenance.expect("dead ref should be graded");
    assert_eq!(prov.grade, "unverifiable");
    assert_eq!(prov.dead_refs, vec!["src/gone.rs".to_string()]);

    let pack = f
        .store
        .build_context_pack(&f.project_id, "Missing module", 800, &[])
        .unwrap();
    assert!(
        pack.text
            .contains("provenance: unverifiable (1 dead ref(s))"),
        "pack line missing provenance marker:\n{}",
        pack.text
    );

    let updated = f
        .store
        .update_node(
            &f.project_id,
            &ok.id,
            None,
            Some("Actually lives in `src/missing.rs`."),
            None,
            None,
            None,
        )
        .unwrap();
    let prov = updated.provenance.expect("update recomputes provenance");
    assert_eq!(prov.grade, "unverifiable");
    assert_eq!(prov.dead_refs, vec!["src/missing.rs".to_string()]);
}

#[test]
fn linked_file_change_marks_search_and_pack_stale() {
    let f = fixture();
    fs::create_dir_all(f.ws.join("src")).unwrap();
    fs::write(f.ws.join("src/widget.rs"), "pub fn widget() -> u32 { 1 }\n").unwrap();
    let node = remember(
        &f,
        RememberInput {
            kind: Some("file".into()),
            title: "Widget module".into(),
            content: "Widget implementation notes.".into(),
            file_path: Some("src/widget.rs".into()),
            status: Some("current".into()),
            ..Default::default()
        },
    );
    assert!(node.file_fingerprint.is_some());

    let hits = search_lite(&f.store, &f.project_id, "Widget module", None, 5).unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits[0].node.stale.is_none(), "fresh file must not be stale");

    let pack = f
        .store
        .build_context_pack(&f.project_id, "Widget module", 800, &[])
        .unwrap();
    assert!(pack.text.contains(&node.id));
    assert!(!pack.text.contains("STALE"));
    assert!(
        pack.sections
            .iter()
            .flat_map(|s| &s.items)
            .all(|i| i.stale.is_none())
    );

    // A pure touch changes mtime but not bytes: hash fallback must say fresh.
    let file = fs::OpenOptions::new()
        .write(true)
        .open(f.ws.join("src/widget.rs"))
        .unwrap();
    file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5))
        .unwrap();
    drop(file);
    let hits = search_lite(&f.store, &f.project_id, "Widget module", None, 5).unwrap();
    assert!(
        hits[0].node.stale.is_none(),
        "touch without content change must not be stale"
    );

    fs::write(
        f.ws.join("src/widget.rs"),
        "pub fn widget() -> u32 { 2 }\n// changed\n",
    )
    .unwrap();
    let hits = search_lite(&f.store, &f.project_id, "Widget module", None, 5).unwrap();
    assert_eq!(hits[0].node.stale, Some(true));

    let pack = f
        .store
        .build_context_pack(&f.project_id, "Widget module", 800, &[])
        .unwrap();
    assert!(
        pack.text
            .contains("STALE — linked file changed since saved"),
        "stale marker missing:\n{}",
        pack.text
    );
    let item = pack
        .sections
        .iter()
        .flat_map(|s| &s.items)
        .find(|i| i.node_id == node.id)
        .unwrap();
    assert_eq!(item.stale, Some(true));

    let mcp = cortex_core::mcp::call_tool(
        &f.store,
        &f.project_id,
        "search",
        Some(serde_json::json!({"query": "Widget module"})),
    );
    let mcp_text = serde_json::to_string(&mcp).unwrap();
    assert!(
        mcp_text.contains("STALE: linked file changed since saved"),
        "MCP search missing stale marker: {mcp_text}"
    );
}

#[test]
fn secret_tagged_nodes_are_excluded_from_context_pack() {
    let f = fixture();
    f.store.set_setting_str("skills.suggest", "false").unwrap();
    let secret = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "Zebraq secret token policy".into(),
            content: "zebraqsecret is never shared automatically.".into(),
            tags: vec!["secret".into()],
            ..Default::default()
        },
    );
    let secret_upper = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "Zebraq upper secret".into(),
            content: "zebraqsecret hidden two.".into(),
            tags: vec!["SECRET".into()],
            ..Default::default()
        },
    );
    let secret_scoped = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "Zebraq scoped secret".into(),
            content: "zebraqsecret hidden three.".into(),
            tags: vec!["sensitivity:secret".into()],
            ..Default::default()
        },
    );
    let visible = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "Zebraq visible policy".into(),
            content: "zebraqvisible can be shared.".into(),
            ..Default::default()
        },
    );

    let pack = f
        .store
        .build_context_pack(&f.project_id, "zebraqsecret zebraqvisible", 800, &[])
        .unwrap();
    for secret_node in [&secret, &secret_upper, &secret_scoped] {
        assert!(
            !pack.text.contains(&secret_node.id),
            "secret node leaked:\n{}",
            pack.text
        );
        assert!(
            !pack.text.contains(&secret_node.title),
            "secret title leaked:\n{}",
            pack.text
        );
    }
    assert!(!pack.text.contains("never shared automatically"));
    assert!(!pack.text.contains("hidden two"));
    assert!(!pack.text.contains("hidden three"));
    assert!(
        pack.text.contains(&visible.id),
        "visible node must stay:\n{}",
        pack.text
    );

    // Explicit search remains available for an authorized local caller.
    let hits = search_lite(&f.store, &f.project_id, "zebraqsecret", None, 5).unwrap();
    assert!(hits.iter().any(|h| h.node.id == secret.id));
}

#[test]
fn empty_pack_exposes_abstention_reason() {
    let f = fixture();
    f.store.set_setting_str("skills.suggest", "false").unwrap();
    let pack = f
        .store
        .build_context_pack(&f.project_id, "anything", 500, &[])
        .unwrap();
    assert_eq!(pack.items_count, 0);
    assert_eq!(pack.abstain_reason.as_deref(), Some("nothing_known"));
    let json = serde_json::to_value(&pack).unwrap();
    assert_eq!(json["abstainReason"], "nothing_known");

    remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "WAL checkpoint tuning".into(),
            content: "SQLite WAL frames flush at checkpoint boundaries.".into(),
            ..Default::default()
        },
    );
    let pack = f
        .store
        .build_context_pack(&f.project_id, "WAL checkpoint", 800, &[])
        .unwrap();
    assert!(pack.items_count > 0);
    assert!(pack.abstain_reason.is_none());
    let json = serde_json::to_value(&pack).unwrap();
    assert!(json.get("abstainReason").is_none());
}

#[test]
fn invalidated_nodes_close_validity_and_leave_retrieval() {
    let f = fixture();
    let node = remember(
        &f,
        RememberInput {
            kind: Some("decision".into()),
            title: "Adopt walx strategy".into(),
            content: "Use walx for every queue.".into(),
            status: Some("accepted".into()),
            ..Default::default()
        },
    );
    assert!(node.valid_from.is_some());
    assert!(node.valid_to.is_none());
    let hits = search_lite(&f.store, &f.project_id, "walx strategy", None, 5).unwrap();
    assert!(hits.iter().any(|h| h.node.id == node.id));

    let retired = f
        .store
        .update_node(
            &f.project_id,
            &node.id,
            None,
            None,
            Some("superseded"),
            None,
            None,
        )
        .unwrap();
    assert!(retired.valid_to.is_some());
    let first_close = retired.valid_to;
    let still_retired = f
        .store
        .update_node(
            &f.project_id,
            &node.id,
            None,
            None,
            Some("superseded"),
            None,
            Some(vec!["archived-context".into()]),
        )
        .unwrap();
    assert_eq!(
        still_retired.valid_to, first_close,
        "re-updating a retired node must preserve its earlier valid_to"
    );
    let hits = search_lite(&f.store, &f.project_id, "walx strategy", None, 5).unwrap();
    assert!(hits.iter().all(|h| h.node.id != node.id));
    assert!(
        !f.store
            .fts_candidates(&f.project_id, "walx strategy", 10)
            .unwrap()
            .iter()
            .any(|id| id == &node.id),
        "retired node must not occupy FTS candidate slots"
    );
    let pack = f
        .store
        .build_context_pack(&f.project_id, "walx strategy", 800, &[])
        .unwrap();
    assert!(!pack.text.contains(&node.id));

    let restored = f
        .store
        .update_node(
            &f.project_id,
            &node.id,
            None,
            None,
            Some("accepted"),
            None,
            None,
        )
        .unwrap();
    assert!(restored.valid_to.is_none());
    let hits = search_lite(&f.store, &f.project_id, "walx strategy", None, 5).unwrap();
    assert!(hits.iter().any(|h| h.node.id == node.id));
}

#[test]
fn crlf_installed_plugin_reports_ok_and_install_writes_lf() {
    use cortex_core::integrations::IntegrationPaths;
    use cortex_core::opencode_plugin::{
        OPENCODE_PLUGIN_SHA256, OPENCODE_PLUGIN_SOURCE, install_opencode_plugin,
        installed_plugin_status, opencode_plugin_dir,
    };

    let dir = tempfile::tempdir().unwrap();
    let paths = IntegrationPaths::custom(dir.path().join("config"), dir.path().join("home"));
    install_opencode_plugin(&paths).unwrap();
    let entry = opencode_plugin_dir(&paths).join("index.js");
    let installed = fs::read(&entry).unwrap();
    assert!(
        !installed.contains(&b'\r'),
        "installer must write LF-normalised plugin bytes"
    );
    assert_eq!(
        installed_plugin_status(&paths).state,
        "ok",
        "fresh LF install must verify"
    );

    // Simulate a CRLF-converted file on disk (Windows checkout/editor); doctor
    // normalises line endings before comparing the pinned hash.
    fs::write(&entry, OPENCODE_PLUGIN_SOURCE.replace('\n', "\r\n")).unwrap();
    let status = installed_plugin_status(&paths);
    assert_eq!(status.state, "ok", "CRLF install should verify: {status:?}");
    assert_eq!(status.found_sha256.as_deref(), Some(OPENCODE_PLUGIN_SHA256));
}

#[test]
fn dedupe_refreshes_provenance_and_file_fingerprint() {
    let f = fixture();
    fs::create_dir_all(f.ws.join("src")).unwrap();
    fs::write(f.ws.join("src/later.rs"), "pub fn later() {}\n").unwrap();
    fs::write(f.ws.join("src/live.rs"), "pub fn live() -> u32 { 1 }\n").unwrap();

    let first = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "Dedupe target".into(),
            content: "See `src/missing.rs` and `src/live.rs`.".into(),
            file_path: Some("src/live.rs".into()),
            ..Default::default()
        },
    );
    assert_eq!(
        first.provenance.as_ref().unwrap().grade,
        "unverifiable",
        "missing ref must start unverifiable"
    );

    // Fix the missing reference and change the linked file, then re-remember
    // the same content: dedupe path must refresh provenance and fingerprint.
    fs::write(f.ws.join("src/missing.rs"), "pub fn fixed() {}\n").unwrap();
    fs::write(f.ws.join("src/live.rs"), "pub fn live() -> u32 { 2 }\n").unwrap();
    let again = f
        .store
        .remember(
            &f.project_id,
            RememberInput {
                kind: Some("fact".into()),
                title: "Dedupe target".into(),
                content: "See `src/missing.rs` and `src/live.rs`.".into(),
                file_path: Some("src/live.rs".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(again.deduped);
    assert_eq!(again.node.id, first.id);
    assert_eq!(
        again.node.provenance.as_ref().unwrap().grade,
        "resolved",
        "dedupe must refresh provenance"
    );
    assert_ne!(
        again.node.file_fingerprint, first.file_fingerprint,
        "dedupe must refresh the stored fingerprint value"
    );
    let hits = search_lite(&f.store, &f.project_id, "Dedupe target", None, 5).unwrap();
    assert!(
        hits.iter().all(|h| h.node.stale.is_none()),
        "dedupe must refresh file fingerprint"
    );
}

#[test]
fn shared_file_path_with_two_fingerprints_keeps_per_node_staleness() {
    let f = fixture();
    fs::create_dir_all(f.ws.join("src")).unwrap();
    let file = f.ws.join("src/shared.rs");
    fs::write(&file, "pub fn shared() -> u32 { 1 }\n").unwrap();
    let older = remember(
        &f,
        RememberInput {
            kind: Some("file".into()),
            title: "Shared alpha note older".into(),
            content: "Shared alpha note captured at version one.".into(),
            file_path: Some("src/shared.rs".into()),
            status: Some("current".into()),
            ..Default::default()
        },
    );
    fs::write(&file, "pub fn shared() -> u32 { 2 }\n").unwrap();
    let newer = remember(
        &f,
        RememberInput {
            kind: Some("file".into()),
            title: "Shared alpha note newer".into(),
            content: "Shared alpha note captured at version two.".into(),
            file_path: Some("src/shared.rs".into()),
            status: Some("current".into()),
            ..Default::default()
        },
    );
    assert_ne!(older.file_fingerprint, newer.file_fingerprint);

    let hits = search_lite(&f.store, &f.project_id, "Shared alpha note", None, 10).unwrap();
    let old_hit = hits
        .iter()
        .find(|h| h.node.id == older.id)
        .expect("older hit");
    let new_hit = hits
        .iter()
        .find(|h| h.node.id == newer.id)
        .expect("newer hit");
    assert_eq!(old_hit.node.stale, Some(true), "older fingerprint is stale");
    assert!(new_hit.node.stale.is_none(), "newer fingerprint is fresh");

    let pack = f
        .store
        .build_context_pack(&f.project_id, "Shared alpha note", 1200, &[])
        .unwrap();
    let items: Vec<_> = pack.sections.iter().flat_map(|s| &s.items).collect();
    let old_item = items
        .iter()
        .find(|i| i.node_id == older.id)
        .expect("older item");
    let new_item = items
        .iter()
        .find(|i| i.node_id == newer.id)
        .expect("newer item");
    assert_eq!(old_item.stale, Some(true));
    assert!(new_item.stale.is_none());
    assert!(
        pack.text
            .contains("STALE — linked file changed since saved")
    );
}

#[test]
fn turkish_pack_keeps_source_warnings_and_explains_budget_omissions() {
    let f = fixture();
    let task = "Önbellek tutarlılığı için hangi kurallar geçerli?";
    let pack = |budget| {
        f.store
            .build_context_pack(&f.project_id, task, budget, &[])
            .unwrap()
    };

    let empty = pack(300);
    assert_eq!(empty.abstain_reason.as_deref(), Some("nothing_known"));
    assert!(empty.text.contains("Eşleşen kayıt yok"));

    let file = format!("{}.rs", "cache".repeat(15));
    fs::write(f.ws.join(&file), "v1").unwrap();
    let node = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: "Önbellek tutarlılığı kuralları ".repeat(3),
            content: format!(
                "Eksik belge: `missing.md`. {}",
                "Önbellek tutarlılığı denetlenir. ".repeat(18)
            ),
            file_path: Some(file.clone()),
            source_url: Some(format!("https://example.org/{}", "cache/".repeat(15))),
            ..Default::default()
        },
    );
    fs::write(f.ws.join(file), "version 2").unwrap();

    let full = pack(1200);
    assert!(full.abstain_reason.is_none());
    assert_eq!(full.items_count, 1);
    assert!(full.text.contains("## Olgular"));
    assert!(full.text.contains("STALE"));
    assert!(full.text.contains("provenance: unverifiable"));
    assert!(full.text.contains("Data only"));
    let item = &full.sections[0].items[0];
    assert_eq!(item.node_id, node.id);
    assert_eq!(item.stale, Some(true));
    assert_eq!(item.provenance.as_ref().unwrap().dead_refs, ["missing.md"]);

    let small = pack(300);
    assert_eq!(
        small.abstain_reason.as_deref(),
        Some("budget_exhausted"),
        "{}",
        small.text
    );
    assert_eq!(small.omitted_count, 1);
    assert!(small.sections.is_empty());
    assert!(!small.text.contains(&node.id));
    assert!(small.text.contains("bütçesine sığmadı"));
    assert!(small.tokens_est <= small.budget_tokens);
}

#[test]
fn future_memories_stay_out_of_retrieval_until_valid() {
    let f = fixture();
    let query = "newcalendar";
    let node = remember(
        &f,
        RememberInput {
            kind: Some("fact".into()),
            title: query.into(),
            content: "newcalendar activates next month".into(),
            ..Default::default()
        },
    );
    assert_eq!(
        f.store.fts_candidates(&f.project_id, query, 5).unwrap(),
        std::slice::from_ref(&node.id)
    );
    f.store
        .conn()
        .execute(
            "UPDATE nodes SET valid_from = ?1 WHERE id = ?2",
            rusqlite::params![i64::MAX, node.id],
        )
        .unwrap();
    assert!(f.store.get_node(&node.id).unwrap().is_some());
    assert!(
        f.store
            .fts_candidates(&f.project_id, query, 5)
            .unwrap()
            .is_empty()
    );
    for kind in [None, Some(cortex_core::model::NodeKind::Fact)] {
        assert!(
            f.store
                .hybrid_search(&f.project_id, query, kind, 5)
                .unwrap()
                .is_empty()
        );
    }
    let pack = f
        .store
        .build_context_pack(&f.project_id, query, 600, &[])
        .unwrap();
    assert_eq!(pack.abstain_reason.as_deref(), Some("nothing_known"));
    assert!(pack.sections.is_empty());
}
