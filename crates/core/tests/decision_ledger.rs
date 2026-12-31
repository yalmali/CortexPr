//! One ledger for decisions: a new decision can replace an old one, and the
//! rolling register moves into memories when its module is off.

use cortex_core::mcp::call_tool;
use cortex_core::model::RememberInput;
use cortex_core::rolling::{RollChunkInput, RollDecisionInput};
use cortex_core::{CorePaths, Store};
use serde_json::json;

struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    pid: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let pid = store.ensure_project_at(&ws).unwrap().id;
    Fixture { dir, store, pid }
}

impl Fixture {
    fn save(&self, kind: &str, title: &str, capture: bool) -> String {
        let input = RememberInput {
            kind: Some(kind.into()),
            title: title.into(),
            content: format!("{title}."),
            capture,
            ..Default::default()
        };
        self.store.remember(&self.pid, input).unwrap().node.id
    }

    fn supersede(&self, new: &str, old: &str) -> String {
        let args = json!({"from_id": new, "to_id": old, "relation": "supersedes"});
        let out = call_tool(&self.store, &self.pid, "link", Some(args));
        out["content"][0]["text"].as_str().unwrap().to_string()
    }

    fn status(&self, id: &str) -> String {
        self.store.get_node(id).unwrap().unwrap().status
    }

    fn found(&self, query: &str) -> Vec<String> {
        let hits = self
            .store
            .hybrid_search(&self.pid, query, None, 10)
            .unwrap();
        hits.into_iter().map(|h| h.node.id).collect()
    }
}

#[test]
fn a_replaced_decision_leaves_recall() {
    let f = fixture();
    let old = f.save("decision", "Session cookies live for thirty minutes", false);
    let new = f.save("decision", "Session cookies live for eight hours", false);
    let text = f.supersede(&new, &old);
    assert!(text.contains("superseded and leaves recall"), "{text}");
    assert_eq!(f.status(&old), "superseded");
    assert_eq!(f.status(&new), "accepted");
    assert_eq!(f.found("session cookies"), [new]);
}

#[test]
fn only_a_decision_that_holds_can_replace_another() {
    let f = fixture();
    let old = f.save("decision", "Invoices are numbered per year", false);
    let fact = f.save("fact", "Invoice numbers start at one", false);
    let pending = f.save("decision", "Invoices are numbered per customer", true);
    for id in [&fact, &pending] {
        let text = f.supersede(id, &old);
        assert!(!text.contains("leaves recall"), "{text}");
        assert_eq!(f.status(&old), "accepted");
    }
    // A person's own edit is not closed by an agent.
    f.store
        .update_node(
            &f.pid,
            &old,
            Some("Invoices are numbered per calendar year"),
            None,
            None,
            None,
            None,
        )
        .unwrap();
    let new = f.save("decision", "Invoices are numbered per branch", false);
    f.supersede(&new, &old);
    assert_eq!(f.status(&old), "accepted");
}

#[test]
fn a_loop_of_replacements_never_closes_both() {
    let f = fixture();
    let a = f.save("decision", "Logs are kept for a week", false);
    let b = f.save("decision", "Logs are kept for a month", false);
    f.supersede(&b, &a);
    f.supersede(&a, &b);
    assert_eq!(
        (f.status(&a), f.status(&b)),
        ("superseded".into(), "accepted".into())
    );
}

fn decide(store: &Store, pid: &str, key: &str, text: &str) {
    let input = RollDecisionInput {
        key: Some(key.into()),
        text: text.into(),
        ..Default::default()
    };
    let chunk = RollChunkInput {
        kind: None,
        text: "start".into(),
    };
    store.roll_append(pid, "main", &[chunk]).unwrap();
    store.roll_decide(pid, "main", &input).unwrap();
}

#[test]
fn turning_rolling_off_keeps_its_active_decisions_once() {
    let f = fixture();
    let on = |store: &Store, v: &str| store.set_setting_str("rolling.enabled", v).unwrap();
    on(&f.store, "true");
    decide(
        &f.store,
        &f.pid,
        "queue",
        "Jobs run through a table, not through Redis",
    );
    on(&f.store, "false");
    let paths = CorePaths::new(f.dir.path().join("data"));
    let pack = |store: &Store| {
        let pack = store
            .build_context_pack(&f.pid, "how do jobs run", 900, &[])
            .unwrap();
        pack.text.matches("not through Redis").count()
    };
    // The running process still shows the register.
    assert_eq!(pack(&f.store), 1);

    let store = Store::open(&paths).unwrap();
    assert_eq!(pack(&store), 1);
    let hits = store.hybrid_search(&f.pid, "jobs redis", None, 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].node.status, "accepted");

    // A deleted copy stays deleted, and a second start adds nothing.
    store.delete_node(&f.pid, &hits[0].node.id).unwrap();
    let store = Store::open(&paths).unwrap();
    assert!(
        store
            .hybrid_search(&f.pid, "jobs redis", None, 10)
            .unwrap()
            .is_empty()
    );

    // With the module on again, the register is in charge again.
    on(&store, "true");
    assert_eq!(pack(&store), 1);
}
