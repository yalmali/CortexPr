//! Answers of the code brain must not hide that something is missing.

use cortex_core::code_index::format_code_block;
use cortex_core::snippet::select_snippet;
use cortex_core::{CorePaths, Store};

fn setup(files: &[(&str, &str)]) -> (tempfile::TempDir, Store, String) {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    for (path, text) in files {
        let file = ws.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let project = store.ensure_project_at(&ws).unwrap().id;
    store.index_code(&project).unwrap();
    (dir, store, project)
}

#[test]
fn a_long_file_read_without_a_range_says_that_it_goes_on() {
    let long: String = (1..=300).map(|i| format!("// line {i}\n")).collect();
    let (_d, store, p) = setup(&[("src/a.rs", &long), ("src/b.rs", "fn b() {}\n")]);
    let block = store.read_code_lines(&p, "src/a.rs", None, None).unwrap();
    let out = format_code_block(&block, 100_000);
    assert!(out.contains("start_line=121 end_line=300"), "{out}");
    let block = store.read_code_lines(&p, "src/b.rs", None, None).unwrap();
    assert!(!format_code_block(&block, 100_000).contains("start_line"));
    // A range that was asked for is complete.
    let block = store
        .read_code_lines(&p, "src/a.rs", Some(1), Some(10))
        .unwrap();
    assert!(!format_code_block(&block, 100_000).contains("start_line"));
}

#[test]
fn a_body_cut_by_two_characters_is_marked() {
    let (_d, store, p) = setup(&[("src/a.rs", "abcdefg\n")]);
    let block = store
        .read_code_lines(&p, "src/a.rs", Some(1), Some(1))
        .unwrap();
    assert!(format_code_block(&block, 5).contains("[cut;"));
}

#[test]
fn a_file_that_became_unreadable_leaves_the_index() {
    let (d, store, p) = setup(&[("src/a.rs", "pub fn old_symbol() {}\n")]);
    std::fs::write(d.path().join("ws/src/a.rs"), b"\xff\xfe\xff\xfe").unwrap();
    let report = store.index_code(&p).unwrap();
    assert_eq!(report.removed_files, 1);
    assert_eq!(report.skipped.len(), 1);
    let hits = store.search_code(&p, "old_symbol", None, None, 5).unwrap();
    assert!(hits.is_empty());
}

#[test]
fn filters_apply_before_the_limit() {
    let mut text: String = (0..70)
        .map(|i| format!("pub fn aqerrorx{i:02}() {{}}\n"))
        .collect();
    text.push_str("pub struct Zqerrorx;\n");
    let (_d, store, p) = setup(&[("src/a.rs", &text), ("lib/z.rs", "pub fn zzqerrorx() {}\n")]);
    // Part of a word: found by the substring search only.
    let hits = store
        .search_code(&p, "qerrorx", Some("struct"), None, 5)
        .unwrap();
    assert_eq!(hits.len(), 1, "kind");
    let hits = store
        .search_code(&p, "qerrorx", None, Some("lib"), 5)
        .unwrap();
    assert_eq!(hits.len(), 1, "path");
}

#[test]
fn windows_paths_find_the_same_file() {
    let (_d, store, p) = setup(&[("src/a.rs", "pub fn only_one() {}\n")]);
    let hits = store
        .search_code(&p, "only_one", None, Some(".\\src\\a.rs"), 5)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(
        store
            .code_symbols_in_file(&p, "src\\a.rs", 5)
            .unwrap()
            .len(),
        1
    );
    let outline = store.code_outline(&p, Some("src\\"), 5).unwrap();
    assert!(outline.contains("only_one"), "{outline}");
}

#[test]
fn cut_lists_say_how_much_is_missing() {
    let mut files: Vec<(String, String)> = (0..12)
        .map(|i| {
            (
                format!("src/u{i:02}.rs"),
                format!("pub fn u{i}() {{ shared_fn(); }}\n"),
            )
        })
        .collect();
    files.push(("src/s.rs".into(), "pub fn shared_fn() {}\n".into()));
    let files: Vec<(&str, &str)> = files.iter().map(|(a, b)| (&**a, &**b)).collect();
    let (_d, store, p) = setup(&files);
    let refs = store.code_references(&p, "shared_fn", 5).unwrap();
    assert!(refs.contains("… and 7 more"), "{refs}");
    let refs = store.code_references(&p, "shared_fn", 12).unwrap();
    assert!(!refs.contains(" more"), "{refs}");
    let outline = store.code_outline(&p, None, 5).unwrap();
    assert!(outline.contains("… 8 more file(s)"), "{outline}");
}

#[test]
fn files_of_the_data_directory_are_not_indexed() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let store = Store::open(&CorePaths::new(data.clone())).unwrap();
    std::fs::write(data.join("helper.py"), "def private_helper(): pass\n").unwrap();
    let p = store.ensure_project_at(&data).unwrap().id;
    store.index_code(&p).unwrap();
    let hits = store
        .search_code(&p, "private_helper", None, None, 5)
        .unwrap();
    assert!(hits.is_empty());
}

#[test]
fn turkish_words_ending_in_s_reach_english_names() {
    let (_d, store, p) = setup(&[(
        "src/a.rs",
        "pub fn logout_all() {}\npub fn login_all() {}\n",
    )]);
    for (question, name) in [
        ("çıkış nerede yapılıyor", "logout_all"),
        ("giriş nerede yapılıyor", "login_all"),
    ] {
        let hits = store.search_code(&p, question, None, None, 3).unwrap();
        assert_eq!(
            hits.first().map(|h| h.symbol.name.as_str()),
            Some(name),
            "{question}"
        );
    }
}

#[test]
fn a_snippet_of_a_windows_file_holds_the_match() {
    let mut text = String::from("```text\n");
    for i in 0..400 {
        text.push_str(&format!("{i}\n"));
    }
    text.push_str("needle_word here\n");
    for i in 0..400 {
        text.push_str(&format!("{i}\n"));
    }
    text.push_str("```\n");
    for text in [text.clone(), text.replace('\n', "\r\n")] {
        let snippet = select_snippet(&text, "needle_word", 160);
        assert!(snippet.contains("needle_word"), "{snippet}");
    }
}

#[test]
fn a_decorated_class_keeps_its_methods() {
    let (_dir, store, project) = setup(&[(
        "order.py",
        "@dataclass\nclass Order:\n    def total(self):\n        return 1\n",
    )]);
    let outline = store.code_outline(&project, Some("order.py"), 50).unwrap();
    assert!(outline.contains("total"), "{outline}");
}

#[test]
fn turkish_names_are_found_and_their_calls_too() {
    let (_dir, store, project) = setup(&[(
        "a..b.rs",
        "fn sırala_listeyi() {}\nfn ana() { sırala_listeyi(); }\n",
    )]);
    let hits = store
        .search_code(&project, "sirala", None, None, 5)
        .unwrap();
    assert!(
        hits.iter().any(|h| h.symbol.name == "sırala_listeyi"),
        "{hits:?}"
    );
    let refs = store
        .code_references(&project, "sırala_listeyi", 10)
        .unwrap();
    assert!(refs.contains("ana"), "{refs}");
}

#[test]
fn a_snippet_is_found_without_turkish_letters() {
    let text = format!(
        "{}\n\nSon paragrafta görev listesi saklanır.",
        "Uzun giriş. ".repeat(40)
    );
    let snippet = cortex_core::snippet::select_snippet(&text, "gorev", 100);
    assert!(snippet.contains("görev"), "{snippet}");
}

#[test]
fn a_class_does_not_take_over_the_calls_of_its_methods() {
    let (_d, store, p) = setup(&[(
        "w.py",
        "def helper():\n    return 1\n\n\nclass Worker:\n    def run(self):\n        return helper()\n",
    )]);
    let refs = store.code_references(&p, "helper", 20).unwrap();
    assert!(refs.contains("run"), "{refs}");
    assert!(!refs.contains("class Worker"), "{refs}");
}

#[test]
fn a_re_export_counts_as_an_import() {
    let (_d, store, p) = setup(&[
        (
            "src/lib.rs",
            "mod foo;\npub use crate::foo::Bar;\npub(crate) use crate::foo::Baz;\n",
        ),
        ("src/foo.rs", "pub struct Bar;\npub struct Baz;\n"),
    ]);
    for name in ["Bar", "Baz"] {
        let refs = store.code_references(&p, name, 20).unwrap();
        assert!(refs.contains("src/lib.rs"), "{name}: {refs}");
    }
}
