//! Code search on this repository: 40 questions in plain words, each with the
//! file that answers it (`evals/code_search.jsonl`).

use std::path::Path;

use cortex_core::config::CorePaths;
use cortex_core::store::Store;

const QUESTIONS: &str = include_str!("../../../evals/code_search.jsonl");

#[test]
fn questions_in_plain_words_find_the_right_file() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let paths = CorePaths::new(dir.path().join("data"));
    let store = Store::open(&paths).unwrap();
    let pid = store.ensure_project_at(&root).unwrap().id;
    store.index_code(&pid).unwrap();
    // The server, the way to it, the new window and the vendored window kit came after the
    // questions, and their own names (`secret`, `App`) are fair answers to some of them.
    // Without them the numbers follow the ranking, not the growth of the repository.
    let db = rusqlite::Connection::open(&paths.db_path).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    let left_out = db.execute(
        "DELETE FROM code_files WHERE path LIKE 'crates/server/%' OR path LIKE 'crates/app/%'
         OR path LIKE 'crates/link/%' OR path LIKE 'vendor/%'",
        [],
    );
    assert!(left_out.unwrap() > 0);
    for split in ["dev", "held"] {
        let (mut total, mut top3, mut top8) = (0, 0, 0);
        for line in QUESTIONS.lines() {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            if v["split"] != split {
                continue;
            }
            let (query, file) = (v["query"].as_str().unwrap(), v["file"].as_str().unwrap());
            assert!(root.join(file).is_file(), "{file} is gone");
            let hits = store.search_code(&pid, query, None, None, 8).unwrap();
            let rank = hits.iter().position(|h| h.symbol.file_path == file);
            total += 1;
            top3 += usize::from(rank.is_some_and(|r| r < 3));
            top8 += usize::from(rank.is_some());
            if split == "dev" && rank.is_none_or(|r| r >= 3) {
                let got: Vec<String> = hits
                    .iter()
                    .map(|h| format!("{}:{}", h.symbol.file_path, h.symbol.name))
                    .collect();
                println!("{rank:?} {query}\n    want {file}\n    got {got:?}");
            }
        }
        println!("code_search {split}: top3 {top3}/{total}, top8 {top8}/{total}");
        // Before file names, comments and spreading counted: 13 and 15 of the
        // first half, 8 and 13 of the second.
        let (min3, min8) = if split == "dev" { (16, 18) } else { (13, 15) };
        assert!(top3 >= min3 && top8 >= min8, "{split}: {top3} and {top8}");
    }
}

/// A hit that only its comment explains shows that comment, and nothing else does.
#[test]
fn a_match_in_a_comment_is_shown() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("a.rs"),
        "/// Refunds an invoice to the customer.\npub fn undo_it(id: u32) {}\n\npub fn invoice_total() {}\n",
    )
    .unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let pid = store.ensure_project_at(&ws).unwrap().id;
    store.index_code(&pid).unwrap();
    let hits = store
        .search_code(&pid, "refund an invoice to the customer", None, None, 8)
        .unwrap();
    let why = |name: &str| {
        let hit = hits.iter().find(|h| h.symbol.name == name).unwrap();
        hit.why.clone()
    };
    assert_eq!(
        why("undo_it").unwrap(),
        "Refunds an invoice to the customer."
    );
    assert_eq!(why("invoice_total"), None);
}
