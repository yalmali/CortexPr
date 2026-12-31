//! Two memories become one without inventing evidence, and a person can read
//! what going back to a checkpoint would do to each file.

use std::fs;

use cortex_core::integrations::make_diff_preview;
use cortex_core::model::RememberInput;
use cortex_core::{CorePaths, Store};

struct Env {
    dir: tempfile::TempDir,
    store: Store,
    project: String,
}

fn setup() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let root = dir.path().join("proj");
    fs::create_dir_all(&root).unwrap();
    let project = store.ensure_project_at(&root).unwrap().id;
    Env {
        dir,
        store,
        project,
    }
}

impl Env {
    fn note(&self, kind: &str, title: &str, content: &str, tags: &[&str]) -> String {
        let input = RememberInput {
            kind: Some(kind.into()),
            title: title.into(),
            content: content.into(),
            tags: tags.iter().map(|t| t.to_string()).collect(),
            ..Default::default()
        };
        self.store.remember(&self.project, input).unwrap().node.id
    }

    fn link(&self, from: &str, to: &str, relation: &str) {
        let project = &self.project;
        self.store.link(project, from, to, relation, None).unwrap();
    }
}

#[test]
fn merging_moves_links_and_tags_but_no_evidence() {
    let env = setup();
    let kept = env.note(
        "fact",
        "Port of the shop",
        "The shop listens on 8080.",
        &["a"],
    );
    let gone = env.note(
        "fact",
        "Shop port number",
        "Port 8080 belongs to the shop server.",
        &["b", "secret"],
    );
    let task = env.note("task", "Move the shop", "Another machine.", &[]);
    let source = env.note("file", "shop.toml", "port = 8080", &[]);
    env.link(&gone, &task, "references");
    env.link(&kept, &task, "references");
    env.link(&source, &gone, "supports");
    env.link(&gone, &kept, "relates_to");

    let node = env.store.merge_nodes(&env.project, &kept, &gone).unwrap();
    assert_eq!(node.content, "The shop listens on 8080.");
    assert_eq!(node.tags, ["a", "b", "secret"]);
    assert!(env.store.get_node_scoped(&env.project, &gone).is_err());

    let links = env.store.node_edges(&env.project, &kept).unwrap();
    let to_task = links.iter().filter(|e| e.to_id == task).count();
    assert_eq!(to_task, 1, "the same link must not be there twice");
    assert!(links.iter().all(|e| e.from_id != e.to_id));
    let support = links.iter().find(|e| e.relation == "supports").unwrap();
    assert_eq!((&support.from_id, &support.to_id), (&source, &kept));
    assert_eq!(support.pinned_hash, None);
    let verified = env.store.update_node(
        &env.project,
        &kept,
        None,
        None,
        Some("verified"),
        None,
        None,
    );
    assert!(
        verified.is_err(),
        "evidence for the other text was taken over"
    );

    let found = env
        .store
        .find_memories(&env.project, "shop server belongs", None, 9);
    assert!(found.unwrap().hits.iter().all(|h| h.node.id != gone));
}

#[test]
fn only_two_memories_of_one_kind_can_be_merged() {
    let env = setup();
    let fact = env.note("fact", "One", "First text.", &[]);
    let task = env.note("task", "Two", "Second text.", &[]);
    assert!(env.store.merge_nodes(&env.project, &fact, &task).is_err());
    assert!(env.store.merge_nodes(&env.project, &fact, &fact).is_err());
    assert!(env.store.merge_nodes(&env.project, &fact, "n_no").is_err());
    assert!(env.store.get_node_scoped(&env.project, &fact).is_ok());
    assert!(env.store.get_node_scoped(&env.project, &task).is_ok());
}

#[test]
fn each_file_is_shown_before_going_back() {
    let env = setup();
    let root = env.dir.path().join("proj");
    fs::write(root.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    fs::write(root.join("b.bin"), [0u8, 1, 2]).unwrap();
    let point = env
        .store
        .create_checkpoint(&env.project, None, "manual")
        .unwrap();
    fs::write(root.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    fs::write(root.join("b.bin"), [0u8, 9]).unwrap();
    fs::write(root.join("new.txt"), "later\n").unwrap();

    let show = |path: &str| {
        env.store
            .preview_rollback_file(&env.project, &point.id, path)
    };
    assert_eq!(show("a.txt").unwrap().unwrap(), "- TWO\n+ two");
    assert_eq!(show("new.txt").unwrap().unwrap(), "- later");
    assert_eq!(show("b.bin").unwrap(), None);
    assert!(show("../data/cortex.db").is_err());
    fs::remove_file(root.join("a.txt")).unwrap();
    assert_eq!(show("a.txt").unwrap().unwrap(), "+ one\n+ two\n+ three");
    assert!(!root.join("a.txt").exists(), "looking changes nothing");
}

#[test]
fn two_long_different_texts_do_not_eat_the_memory() {
    let text = |word: &str| {
        (0..60_000)
            .map(|i| format!("{word}{i}\n"))
            .collect::<String>()
    };
    let shown = make_diff_preview(&text("a"), &text("b"), 5);
    assert!(shown.starts_with("- a0\n- a1\n"), "{shown}");
}
