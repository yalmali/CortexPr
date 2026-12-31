//! What a real text model adds to the search. It needs a model program, so it
//! only runs when asked:
//!
//! CORTEX_TEST_MODEL=embeddinggemma:300m-qat-q8_0 \
//!   cargo test --release -p cortex-link --test real_model -- --ignored --nocapture
//!
//! CORTEX_TEST_DATA may name a folder that keeps the vectors for the next run.
//! CORTEX_TEST_OUTSIDE may name folders (split by `:`) that hold
//! `code_questions.jsonl` and `projects/`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cortex_core::config::CorePaths;
use cortex_core::model::RememberInput;
use cortex_core::store::Store;
use serde_json::Value;

const HOUR: Duration = Duration::from_secs(3_600);
const MEMORIES: &str = include_str!("../../../evals/retrieval_hard.jsonl");
const OTHER_WORDS: &str = include_str!("../../../evals/other_words.jsonl");
const UNRELATED: &str = include_str!("../../../evals/abstention.jsonl");
const CODE: &str = include_str!("../../../evals/code_search.jsonl");

fn lines(text: &str) -> impl Iterator<Item = Value> + '_ {
    text.lines().map(|l| serde_json::from_str(l).unwrap())
}

#[derive(Default)]
struct Score {
    asked: usize,
    first: usize,
    top3: usize,
    top5: usize,
    top8: usize,
}

impl Score {
    fn add(&mut self, rank: Option<usize>) {
        self.asked += 1;
        self.first += usize::from(rank == Some(0));
        self.top3 += usize::from(rank.is_some_and(|r| r < 3));
        self.top5 += usize::from(rank.is_some_and(|r| r < 5));
        self.top8 += usize::from(rank.is_some_and(|r| r < 8));
    }
}

impl std::fmt::Display for Score {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "first {}, top3 {}, top5 {}, top8 {} of {}",
            self.first, self.top3, self.top5, self.top8, self.asked
        )
    }
}

fn connected(dir: &Path) -> Store {
    cortex_core::meaning::set_connector(cortex_link::connect);
    let data = std::env::var_os("CORTEX_TEST_DATA").map_or(dir.join("data"), PathBuf::from);
    let store = Store::open(&CorePaths::new(data)).unwrap();
    let name = std::env::var("CORTEX_TEST_MODEL").expect("CORTEX_TEST_MODEL");
    let address = std::env::var("CORTEX_TEST_ADDRESS")
        .unwrap_or_else(|_| "http://localhost:11434".to_string());
    let fit = store.connect_text_model(&address, &name).unwrap();
    println!("{name}: {fit:?}");
    store
}

fn build(store: &Store, project: &str) {
    let started = Instant::now();
    let report = store.build_meaning(project, HOUR, |_, _| {}).unwrap();
    println!("prepared in {:.1?}: {report:?}", started.elapsed());
    assert_eq!(report.left, 0);
}

#[test]
#[ignore = "needs a model program"]
fn memories_in_other_words() {
    let dir = tempfile::tempdir().unwrap();
    let store = connected(dir.path());
    let root = dir.path().join("work");
    std::fs::create_dir(&root).unwrap();
    let project = store.ensure_project_at(&root).unwrap().id;
    let mut ids = HashMap::new();
    for m in lines(MEMORIES).filter(|m| m["record"] == "memory") {
        let text = |key: &str| m[key].as_str().map(str::to_string);
        let input = RememberInput {
            kind: text("kind"),
            status: text("status"),
            title: text("title").unwrap(),
            content: text("content").unwrap(),
            file_path: text("file_path"),
            ..Default::default()
        };
        let node = store.remember(&project, input).unwrap().node;
        ids.insert(text("key").unwrap(), node.id);
    }
    build(&store, &project);

    let known = lines(MEMORIES)
        .filter(|q| q["record"] == "question")
        .chain(lines(UNRELATED))
        .filter(|q| q["expect"].is_string())
        .collect::<Vec<_>>();
    for (name, questions) in [
        ("shared words", known),
        ("other words", lines(OTHER_WORDS).collect()),
    ] {
        let (mut words, mut model) = (Score::default(), Score::default());
        let mut slowest = Duration::ZERO;
        for q in &questions {
            let query = q["query"].as_str().unwrap();
            let expected = &ids[q["expect"].as_str().unwrap()];
            let hits = store.hybrid_search(&project, query, None, 8).unwrap();
            let before = hits.iter().position(|h| &h.node.id == expected);
            let started = Instant::now();
            let found = store.find_memories(&project, query, None, 8).unwrap();
            slowest = slowest.max(started.elapsed());
            assert_eq!(found.note, None);
            let after = found.hits.iter().position(|h| &h.node.id == expected);
            words.add(before);
            model.add(after);
            println!("  {before:?} -> {after:?}  {query}");
        }
        println!("{name}: words {words}\n{name}: model {model}\nslowest {slowest:.0?}");
    }

    let (mut asked, mut words, mut model, mut shown) = (0, 0, 0, 0);
    for q in lines(UNRELATED).filter(|q| !q["expect"].is_string()) {
        let query = q["query"].as_str().unwrap();
        asked += 1;
        let before = store.hybrid_search(&project, query, None, 5).unwrap();
        words += usize::from(!before.is_empty());
        let after = store.find_memories(&project, query, None, 5).unwrap().hits;
        model += usize::from(!after.is_empty());
        shown += after.len();
    }
    println!(
        "unrelated: {words} of {asked} got a memory by words, {model} with the model ({shown} memories)"
    );
}

fn code(store: &Store, root: &Path, questions: &[Value], skip: Option<&str>) -> (Score, Score) {
    let project = store.ensure_project_at(root).unwrap().id;
    store.index_code(&project).unwrap();
    if let Some(skip) = skip {
        let db = rusqlite::Connection::open(&store.paths().db_path).unwrap();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        db.execute("DELETE FROM code_files WHERE path LIKE ?1", [skip])
            .unwrap();
    }
    build(store, &project);
    let (mut words, mut model) = (Score::default(), Score::default());
    for q in questions {
        let query = q["query"].as_str().unwrap();
        let mut right = vec![q["file"].as_str().unwrap()];
        right.extend(
            q["also"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str()),
        );
        let rank = |hits: &[cortex_core::code_index::CodeHit]| {
            hits.iter()
                .position(|h| right.contains(&h.symbol.file_path.as_str()))
        };
        let before = rank(&store.search_code(&project, query, None, None, 8).unwrap());
        let found = store.find_code(&project, query, None, None, 8).unwrap();
        let after = rank(&found.hits);
        words.add(before);
        model.add(after);
        println!(
            "  {before:?} -> {after:?}  {query} {}",
            found.note.unwrap_or_default()
        );
    }
    (words, model)
}

#[test]
#[ignore = "needs a model program"]
fn code_in_plain_words() {
    let dir = tempfile::tempdir().unwrap();
    let store = connected(dir.path());
    if let Ok(folders) = std::env::var("CORTEX_TEST_OUTSIDE") {
        let mut by_project: HashMap<String, (PathBuf, Vec<Value>)> = HashMap::new();
        for folder in folders.split(':').map(Path::new) {
            let text = std::fs::read_to_string(folder.join("code_questions.jsonl")).unwrap();
            for q in lines(&text) {
                let name = q["project"].as_str().unwrap().to_string();
                let root = folder.join("projects").join(&name);
                let entry = by_project.entry(name).or_insert((root, Vec::new()));
                entry.1.push(q);
            }
        }
        for (name, (root, questions)) in &by_project {
            let (words, model) = code(&store, root, questions, None);
            println!("{name}: words {words}\n{name}: model {model}");
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = root.canonicalize().unwrap();
    for split in ["dev", "held"] {
        let questions: Vec<Value> = lines(CODE).filter(|q| q["split"] == split).collect();
        let (words, model) = code(&store, &root, &questions, Some("crates/server/%"));
        println!(
            "this repository, {split}: words {words}\nthis repository, {split}: model {model}"
        );
    }
}
