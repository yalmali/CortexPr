use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::config::CorePaths;
use crate::model::RememberInput;

const LONG: Duration = Duration::from_secs(600);
const ADDRESS: &str = "http://localhost:1";

/// Every text that a model named `watched…` was given.
static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
static GONE: AtomicBool = AtomicBool::new(false);

/// Words that mean the same; each line is one direction of the vector.
const MEANINGS: [&[&str]; 3] = [
    &["car", "vehicle", "automobile"],
    &["invoice", "bill"],
    &["login", "authenticate"],
];

struct Fake(String);

impl TextModel for Fake {
    fn embed(&self, texts: &[String], _: Duration) -> Result<Vec<Vec<f32>>> {
        if self.0.starts_with("watched") {
            SEEN.lock().unwrap().extend(texts.iter().cloned());
        }
        if self.0 == "leaves" && GONE.load(Ordering::SeqCst) {
            return Err(CortexError::Unavailable("nothing answers".into()));
        }
        if self.0 == "picky" && texts.iter().any(|t| t.contains("unreadable")) {
            return Err(CortexError::validation("the model refused the text"));
        }
        let directions = PAIRS.len() + MEANINGS.len();
        Ok(texts
            .iter()
            .map(|text| {
                let mut v = vec![0.0; directions + 257];
                // Real models give unrelated texts a similarity above zero.
                v[directions] = 0.5;
                if self.0 == "same" {
                    return v;
                }
                let text = text.to_lowercase();
                for (i, (q, a)) in PAIRS.iter().enumerate() {
                    if text.ends_with(&q.to_lowercase()) || text.ends_with(&a.to_lowercase()) {
                        v[i] = 1.0;
                        return v;
                    }
                }
                for (i, words) in MEANINGS.iter().enumerate() {
                    if words.iter().any(|w| text.contains(w)) {
                        v[PAIRS.len() + i] = 1.0;
                        return v;
                    }
                }
                // Anything else means something of its own.
                v[directions + 1 + usize::from(blake3::hash(text.as_bytes()).as_bytes()[0])] = 1.0;
                v
            })
            .collect())
    }
}

fn fake(_: &str, name: &str) -> Result<Box<dyn TextModel>> {
    Ok(Box::new(Fake(name.to_string())))
}

struct Fixture {
    store: Store,
    project: String,
    _dir: tempfile::TempDir,
}

const CODE: &str = "\
/// Checks who somebody is.
pub fn authenticate(user: &str) -> bool { !user.is_empty() }
pub fn paint_vehicle() {}
pub fn unrelated_thing() {}
";

fn fixture() -> Fixture {
    set_connector(fake);
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("ws");
    std::fs::create_dir_all(work.join("src")).unwrap();
    std::fs::write(work.join("src/lib.rs"), CODE).unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let project = store.ensure_project_at(&work).unwrap().id;
    store.index_code(&project).unwrap();
    Fixture {
        store,
        project,
        _dir: dir,
    }
}

impl Fixture {
    fn note(&self, title: &str, tags: &[&str]) -> String {
        self.store
            .remember(
                &self.project,
                RememberInput {
                    kind: Some("note".into()),
                    title: title.into(),
                    content: format!("{title}."),
                    tags: tags.iter().map(|t| t.to_string()).collect(),
                    ..Default::default()
                },
            )
            .unwrap()
            .node
            .id
    }

    fn build(&self) -> BuildReport {
        self.store
            .build_meaning(&self.project, LONG, |_, _| {})
            .unwrap()
    }

    fn memories(&self, question: &str) -> Vec<String> {
        let found = self
            .store
            .find_memories(&self.project, question, None, 8)
            .unwrap();
        assert_eq!(found.note, None);
        found.hits.into_iter().map(|h| h.node.title).collect()
    }

    fn code(&self, question: &str, kind: Option<&str>, path: Option<&str>) -> Vec<String> {
        let found = self
            .store
            .find_code(&self.project, question, kind, path, 8)
            .unwrap();
        assert_eq!(found.note, None);
        found.hits.into_iter().map(|h| h.symbol.name).collect()
    }
}

#[test]
fn without_a_model_nothing_changes_and_no_file_is_made() {
    let f = fixture();
    f.note("The blue vehicle is parked outside", &[]);
    assert!(!f.store.has_text_model());
    assert!(f.memories("which automobile").is_empty());
    assert_eq!(f.memories("vehicle").len(), 1);
    assert!(f.store.build_meaning(&f.project, LONG, |_, _| {}).is_err());
    assert!(!Vectors::exists(&f.store));
}

#[test]
fn a_model_that_cannot_tell_texts_apart_is_not_used() {
    let f = fixture();
    let e = f.store.connect_text_model(ADDRESS, "same").unwrap_err();
    assert!(e.to_string().contains("of 16 related texts"), "{e}");
    assert!(!f.store.has_text_model());
    // Written straight into the settings it is refused before the first use.
    f.store.set_setting_str(ADDRESS_SETTING, ADDRESS).unwrap();
    f.store.set_setting_str(NAME_SETTING, "same").unwrap();
    assert!(f.store.build_meaning(&f.project, LONG, |_, _| {}).is_err());
    let found = f.store.find_memories(&f.project, "car", None, 5).unwrap();
    assert!(found.note.unwrap().contains("words only"));
}

#[test]
fn typed_settings_are_checked_before_they_are_saved() {
    let f = fixture();
    let save = |key: &str, value: &str| f.store.save_setting(key, &value.into());
    save(ADDRESS_SETTING, " http://localhost:1 ").unwrap();
    assert!(!f.store.has_text_model());
    assert!(save(NAME_SETTING, "same").is_err());
    assert!(!f.store.has_text_model());
    save(NAME_SETTING, "good").unwrap();
    assert!(f.store.has_text_model());
    assert_eq!(f.store.setting_string(ADDRESS_SETTING), ADDRESS);
    save(ADDRESS_SETTING, "").unwrap();
    assert!(!f.store.has_text_model());
    // Every other setting is saved as before.
    save("retrieval.rrf", "true").unwrap();
    assert!(f.store.setting_bool("retrieval.rrf"));
}

#[test]
fn other_words_are_found_and_unrelated_questions_stay_empty() {
    let f = fixture();
    f.note("The blue vehicle is parked outside", &[]);
    f.note("Send the bill on Friday", &[]);
    let fit = f.store.connect_text_model(ADDRESS, "good").unwrap();
    assert!(fit.usable() && fit.recognised == 16 && fit.floor > 0.0);
    f.build();
    assert_eq!(
        f.memories("which automobile"),
        ["The blue vehicle is parked outside"]
    );
    assert_eq!(f.memories("unpaid invoice"), ["Send the bill on Friday"]);
    assert!(f.memories("holiday plans").is_empty());
}

#[test]
fn code_is_found_by_meaning_within_what_was_asked_for() {
    let f = fixture();
    f.store.connect_text_model(ADDRESS, "good").unwrap();
    f.build();
    let question = "where does the login happen";
    assert_eq!(f.code(question, None, None), ["authenticate"]);
    assert_eq!(
        f.code(question, Some("function"), Some("src")),
        ["authenticate"]
    );
    assert!(f.code(question, Some("struct"), None).is_empty());
    assert!(f.code(question, None, Some("sr")).is_empty());
    // A name written out stays in front of what only means the same.
    let named = f.code("does unrelated_thing need a login", None, None);
    assert_eq!(named[0], "unrelated_thing");
    assert!(named.contains(&"authenticate".to_string()));
}

#[test]
fn hidden_and_secret_memories_are_neither_sent_nor_shown() {
    let f = fixture();
    f.note("Garage code of the vehicle is 4711", &["secret"]);
    let later = f.note("The spare vehicle is red", &[]);
    // Put together here so that no scanner takes this file for a leak.
    let key = ["sk", "ant", "REDACTED"].join("-");
    f.note(&format!("vehicle key {key}"), &[]);
    f.store.connect_text_model(ADDRESS, "watched").unwrap();
    f.build();
    let seen = SEEN.lock().unwrap().join("\n");
    assert!(seen.contains("spare vehicle"));
    assert!(!seen.contains("4711") && !seen.contains("abcdefghijklmnop"));
    assert_eq!(f.memories("automobile").len(), 2);
    // Marked as secret after it was prepared.
    f.store
        .update_node(
            &f.project,
            &later,
            None,
            None,
            None,
            None,
            Some(vec!["secret".into()]),
        )
        .unwrap();
    assert_eq!(f.memories("automobile").len(), 1);
    assert_eq!(f.build().removed, 1);
}

#[test]
fn a_model_that_went_away_leaves_the_word_search() {
    let f = fixture();
    f.note("The blue vehicle is parked outside", &[]);
    f.store.connect_text_model(ADDRESS, "leaves").unwrap();
    let before = f.store.find_memories(&f.project, "vehicle", None, 5);
    assert!(before.unwrap().note.unwrap().contains("not prepared"));
    f.build();
    GONE.store(true, Ordering::SeqCst);
    let found = f.store.find_memories(&f.project, "vehicle", None, 5);
    let found = found.unwrap();
    assert_eq!(found.hits.len(), 1);
    assert!(found.note.unwrap().contains("nothing answers"));
    let found = f
        .store
        .find_code(&f.project, "paint the vehicle", None, None, 5)
        .unwrap();
    let words = f
        .store
        .search_code(&f.project, "paint the vehicle", None, None, 5)
        .unwrap();
    let ids =
        |hits: &[CodeHit]| -> Vec<String> { hits.iter().map(|h| h.symbol.id.clone()).collect() };
    assert_eq!(ids(&found.hits), ids(&words));
    assert!(found.note.is_some());
}

#[test]
fn only_changes_are_prepared_and_a_stopped_build_continues() {
    let f = fixture();
    let first = f.note("The blue vehicle is parked outside", &[]);
    f.note("Send the bill on Friday", &[]);
    f.store.connect_text_model(ADDRESS, "good").unwrap();
    let stopped = f
        .store
        .build_meaning(&f.project, Duration::ZERO, |_, _| {})
        .unwrap();
    assert_eq!((stopped.added, stopped.left), (0, stopped.total));
    let whole = f.build();
    assert_eq!((whole.added, whole.left), (whole.total, 0));
    assert_eq!(f.build().added, 0);
    f.store
        .update_node(
            &f.project,
            &first,
            Some("Pay the bill"),
            Some("Pay."),
            None,
            None,
            None,
        )
        .unwrap();
    assert_eq!(f.build().added, 1);
    let status = f.store.text_model_status(&f.project).unwrap();
    assert_eq!((status.ready, status.total), (whole.total, whole.total));

    // Vectors of two models cannot be compared: a new one starts afresh.
    f.store.connect_text_model(ADDRESS, "good two").unwrap();
    assert_eq!(f.store.text_model_status(&f.project).unwrap().ready, 0);
    assert_eq!(f.build().added, whole.total);

    f.store.delete_node(&f.project, &first).unwrap();
    let vectors = Vectors::open(&f.store).unwrap();
    let left: i64 = vectors
        .conn
        .query_row(
            "SELECT COUNT(*) FROM vectors WHERE item_id = ?1",
            [&first],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 0);
    drop(vectors);

    f.store.disconnect_text_model().unwrap();
    assert!(!Vectors::exists(&f.store) && !f.store.has_text_model());
    assert!(f.memories("invoice").is_empty());
}

#[test]
fn a_refused_text_does_not_stop_the_others() {
    let f = fixture();
    f.note("An unreadable vehicle document", &[]);
    f.note("The blue vehicle is parked outside", &[]);
    f.store.connect_text_model(ADDRESS, "picky").unwrap();
    let report = f.build();
    assert_eq!((report.refused, report.added), (1, report.total - 1));
    // It is not tried again until it changes.
    let again = f.build();
    assert_eq!((again.refused, again.added), (0, 0));
    assert_eq!(
        f.memories("automobile"),
        ["The blue vehicle is parked outside"]
    );
}

#[test]
fn one_process_builds_at_a_time() {
    let f = fixture();
    f.store.connect_text_model(ADDRESS, "good").unwrap();
    let vectors = Vectors::open(&f.store).unwrap();
    assert!(vectors.take_lease("b_other").unwrap());
    let e = f.store.build_meaning(&f.project, LONG, |_, _| {});
    assert!(e.unwrap_err().to_string().contains("another Cortex"));
    vectors
        .set_meta("builder", &format!("b_other {}", now_ms() - 1))
        .unwrap();
    f.build();
}

#[test]
fn known_model_families_get_their_own_frame() {
    let question = |m| framed(m, Purpose::Question, "x");
    assert_eq!(
        question("embeddinggemma:300m"),
        "task: search result | query: x"
    );
    assert!(question("Qwen3-Embedding-0.6B").ends_with("\nQuery: x"));
    assert_eq!(framed("Qwen3-Embedding-0.6B", Purpose::Document, "x"), "x");
    assert_eq!(
        framed("multilingual-e5-small", Purpose::Document, "x"),
        "passage: x"
    );
    assert_eq!(question("nomic-embed-text"), "search_query: x");
    assert_eq!(question("bge-m3"), "x");
}

#[test]
fn a_slow_model_gets_small_batches_and_a_fast_one_large_ones() {
    let after = |mut size, took| {
        for _ in 0..10 {
            size = next_batch(size, Duration::from_millis(took));
        }
        size
    };
    assert_eq!(after(LARGEST_BATCH, 5_000), SMALLEST_BATCH);
    assert_eq!(after(SMALLEST_BATCH, 5), LARGEST_BATCH);
    assert_eq!(after(16, 400), 16);
}
