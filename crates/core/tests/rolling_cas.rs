use std::fs;
use std::sync::{Arc, Barrier};

use cortex_core::config::CorePaths;
use cortex_core::error::CortexError;
use cortex_core::mcp::call_tool;
use cortex_core::rolling::{RollAttribution, RollChunkInput, RollDecisionInput};
use cortex_core::store::Store;
use serde_json::json;

struct Fixture {
    _dir: tempfile::TempDir,
    data: std::path::PathBuf,
    store: Store,
    pid: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    fs::create_dir_all(&ws).unwrap();
    let data = dir.path().join("data");
    let store = Store::open(&CorePaths::new(&data)).unwrap();
    store.set_setting_str("rolling.enabled", "true").unwrap();
    let p = store.ensure_project_at(&ws).unwrap();
    Fixture {
        _dir: dir,
        data,
        store,
        pid: p.id,
    }
}

fn input(key: &str, text: &str, expected: Option<&str>) -> RollDecisionInput {
    RollDecisionInput {
        key: Some(key.into()),
        text: text.into(),
        supersedes: vec![],
        expected_active: expected.map(str::to_string),
    }
}

fn seed_stream(f: &Fixture, stream: &str) {
    f.store
        .roll_append(
            &f.pid,
            stream,
            &[RollChunkInput {
                kind: Some("note".into()),
                text: "stream bootstrap".into(),
            }],
        )
        .unwrap();
}

fn attribution(actor: &str, session: &str, task: Option<&str>) -> RollAttribution {
    RollAttribution {
        actor: actor.into(),
        session: session.into(),
        task: task.map(str::to_string),
    }
}

#[test]
fn expected_active_cas_eight_writers_one_wins_seven_structured_conflicts() {
    let f = fixture();
    seed_stream(&f, "cas");
    let base = f
        .store
        .roll_decide_with_attribution(
            &f.pid,
            "cas",
            &input("storage", "initial storage decision", None),
            &attribution("main", "s1", None),
        )
        .unwrap();
    assert_eq!(base.id, "d1");

    let barrier = Arc::new(Barrier::new(8));
    let mut handles = Vec::new();
    for i in 0..8 {
        let data = f.data.clone();
        let pid = f.pid.clone();
        let barrier = barrier.clone();
        handles.push(std::thread::spawn(move || {
            let store = Store::open(&CorePaths::new(&data)).unwrap();
            let attr = attribution(&format!("writer-{i}"), "shared-session", Some("cas-race"));
            let decision = RollDecisionInput {
                key: Some("storage".into()),
                text: format!("writer {i} decision"),
                supersedes: vec![],
                expected_active: Some("d1".into()),
            };
            barrier.wait();
            store.roll_decide_with_attribution(&pid, "cas", &decision, &attr)
        }));
    }
    let mut ok = 0usize;
    let mut conflicts = Vec::new();
    for h in handles {
        match h.join().expect("writer must not panic") {
            Ok(d) => {
                ok += 1;
                assert_ne!(d.id, "d1", "d1 must have been superseded");
                assert_eq!(d.status, "active");
            }
            Err(CortexError::Conflict(c)) => conflicts.push(c),
            Err(other) => panic!("unexpected error: {other:?}"),
        }
    }
    assert_eq!(ok, 1, "exactly one writer may win the CAS");
    assert_eq!(conflicts.len(), 7, "all losers get structured conflicts");
    for c in &conflicts {
        assert_eq!(c.project_id, f.pid);
        assert_eq!(c.stream, "cas");
        assert_eq!(c.key.as_deref(), Some("storage"));
        assert_eq!(c.expected_active.as_deref(), Some("d1"));
        assert!(
            c.actual_active.as_deref().is_some_and(|a| a != "d1"),
            "conflict must report the new active id: {c:?}"
        );
        assert!(c.message.contains("expected"), "{}", c.message);
    }
    let rows: Vec<(String, String, String, Option<String>)> = {
        let mut stmt = f
            .store
            .conn()
            .prepare(
                "SELECT text, status, COALESCE(CAST(superseded_by AS TEXT),''), NULL FROM roll_decisions
                 WHERE project_id=?1 AND stream='cas' ORDER BY seq",
            )
            .unwrap();
        stmt.query_map([&f.pid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
    };
    assert_eq!(
        rows.len(),
        2,
        "no silent overwrites created extra rows: {rows:?}"
    );
    assert_eq!(rows[0].1, "superseded");
    assert_eq!(rows[1].1, "active");

    // Expected-none works for a brand-new key and rejects an existing one.
    let ok_new = f
        .store
        .roll_decide_with_attribution(
            &f.pid,
            "cas",
            &input("theme", "dark", Some("none")),
            &attribution("main", "s1", None),
        )
        .unwrap();
    assert_eq!(ok_new.key.as_deref(), Some("theme"));
    let conflict_none = f
        .store
        .roll_decide_with_attribution(
            &f.pid,
            "cas",
            &input("theme", "light", Some("none")),
            &attribution("main", "s1", None),
        )
        .unwrap_err();
    match conflict_none {
        CortexError::Conflict(c) => {
            assert_eq!(c.expected_active, None);
            assert_eq!(c.actual_active.as_deref(), Some(ok_new.id.as_str()));
        }
        other => panic!("expected conflict, got {other:?}"),
    }
}

#[test]
fn mixed_writer_attribution_is_stored_and_returned() {
    let f = fixture();
    f.store.set_setting_str("rolling.enabled", "true").unwrap();
    seed_stream(&f, "attr");
    let a = f
        .store
        .roll_decide_with_attribution(
            &f.pid,
            "attr",
            &input("topic_a", "main decision", Some("none")),
            &attribution("main-agent", "session-42", Some("phase6-p1")),
        )
        .unwrap();
    assert_eq!(a.actor, "main-agent");
    assert_eq!(a.session, "session-42");
    assert_eq!(a.task.as_deref(), Some("phase6-p1"));
    let b = f
        .store
        .roll_decide_with_attribution(
            &f.pid,
            "attr",
            &input("topic_b", "subagent decision", Some("none")),
            &attribution("subagent-1", "session-42", Some("subtask")),
        )
        .unwrap();
    assert_eq!(b.actor, "subagent-1");
    assert_eq!(b.task.as_deref(), Some("subtask"));
    let stored: Vec<(String, String, Option<String>)> = {
        let mut stmt = f
            .store
            .conn()
            .prepare(
                "SELECT actor, session, task FROM roll_decisions
                 WHERE project_id=?1 AND stream='attr' ORDER BY seq",
            )
            .unwrap();
        stmt.query_map([&f.pid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    assert_eq!(
        stored,
        vec![
            (
                "main-agent".into(),
                "session-42".into(),
                Some("phase6-p1".into())
            ),
            (
                "subagent-1".into(),
                "session-42".into(),
                Some("subtask".into())
            )
        ]
    );
    // Channel-derived defaults are non-empty and never read from MCP args.
    let auto = RollAttribution::from_channel("mcp");
    assert!(!auto.actor.is_empty());
    assert!(!auto.session.is_empty());
}

#[test]
fn mcp_roll_decide_exposes_structured_conflict_and_channel_attribution() {
    let f = fixture();
    seed_stream(&f, "mcp-cas");
    let first = call_tool(
        &f.store,
        &f.pid,
        "roll",
        Some(json!({
            "action": "decide",
            "stream": "mcp-cas",
            "key": "storage",
            "text": "first decision",
            "expected_active": "none"
        })),
    );
    assert_eq!(first["isError"], false, "{first}");
    let second = call_tool(
        &f.store,
        &f.pid,
        "roll",
        Some(json!({
            "action": "decide",
            "stream": "mcp-cas",
            "key": "storage",
            "text": "second decision",
            "expected_active": "none"
        })),
    );
    assert_eq!(second["isError"], true, "{second}");
    let text = second["content"][0]["text"].as_str().unwrap();
    let parsed: serde_json::Value = serde_json::from_str(text).expect("structured conflict JSON");
    assert_eq!(parsed["error"], "conflict", "{parsed}");
    assert_eq!(parsed["conflict"]["stream"], "mcp-cas");
    assert_eq!(parsed["conflict"]["key"], "storage");
    assert!(parsed["conflict"]["expectedActive"].is_null());
    assert_eq!(parsed["conflict"]["actualActive"], "d1");
    assert!(
        parsed["conflict"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("expected no active decision"),
        "{parsed}"
    );
    // Attribution on the winning decision comes from the MCP channel, not args.
    let stored_actor: String = f
        .store
        .conn()
        .query_row(
            "SELECT actor FROM roll_decisions WHERE project_id=?1 AND stream='mcp-cas' AND seq=1",
            [&f.pid],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        stored_actor.starts_with("mcp#"),
        "expected channel-derived actor, got {stored_actor:?}"
    );
}

#[test]
fn explicit_supersede_cas_conflicts_when_target_already_changed() {
    let f = fixture();
    seed_stream(&f, "explicit-cas");
    let d1 = f
        .store
        .roll_decide_with_attribution(
            &f.pid,
            "explicit-cas",
            &input("a", "one", Some("none")),
            &attribution("w1", "s", None),
        )
        .unwrap();
    let d2_input = RollDecisionInput {
        key: None,
        text: "two".into(),
        supersedes: vec![d1.id.clone()],
        expected_active: Some(d1.id.clone()),
    };
    let d2 = f
        .store
        .roll_decide_with_attribution(
            &f.pid,
            "explicit-cas",
            &d2_input,
            &attribution("w2", "s", None),
        )
        .unwrap();
    assert_eq!(d2.supersedes, vec![d1.id.clone()]);
    let stale = f
        .store
        .roll_decide_with_attribution(
            &f.pid,
            "explicit-cas",
            &d2_input,
            &attribution("w3", "s", None),
        )
        .unwrap_err();
    match stale {
        CortexError::Conflict(c) => {
            assert_eq!(c.expected_active.as_deref(), Some(d1.id.as_str()));
            assert_eq!(c.actual_active.as_deref(), Some(d2.id.as_str()));
        }
        other => panic!("expected structured conflict, got {other:?}"),
    }
}

#[test]
fn legacy_roll_decide_without_expected_active_still_works() {
    let f = fixture();
    seed_stream(&f, "legacy");
    let d1 = f
        .store
        .roll_decide(&f.pid, "legacy", &input("k", "one", None))
        .unwrap();
    let d2_input = RollDecisionInput {
        key: Some("k".into()),
        text: "two".into(),
        supersedes: vec![],
        expected_active: None,
    };
    let d2 = f.store.roll_decide(&f.pid, "legacy", &d2_input).unwrap();
    assert_eq!(d2.supersedes, vec![d1.id]);
}
