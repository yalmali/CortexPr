//! The kind of question decides what is shown first, and answers say how sure
//! they are: ambiguous names, files changed since indexing, features that are
//! switched off, and output too long to show.

use std::fs;

use cortex_core::mcp::call_tool;
use cortex_core::model::{NodeKind, RememberInput};
use cortex_core::{CorePaths, Store};
use serde_json::{Value, json};

fn setup(files: &[(&str, &str)]) -> (tempfile::TempDir, Store, String) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let root = dir.path().join("proj");
    fs::create_dir_all(root.join("src")).unwrap();
    for (path, text) in files {
        fs::write(root.join(path), text).unwrap();
    }
    let project = store.ensure_project_at(&root).unwrap().id;
    store.index_code(&project).unwrap();
    (dir, store, project)
}

fn text(v: &Value) -> &str {
    v["content"][0]["text"].as_str().unwrap()
}

#[test]
fn a_why_question_puts_decisions_first_and_a_where_question_does_not() {
    let (_dir, store, project) = setup(&[]);
    let add = |kind: NodeKind, title: &str, content: &str| {
        store
            .remember(
                &project,
                RememberInput {
                    kind: Some(kind.as_str().into()),
                    title: title.into(),
                    content: content.into(),
                    ..Default::default()
                },
            )
            .unwrap()
            .node
            .id
    };
    let fact = add(
        NodeKind::Fact,
        "Session cache",
        "The session cache lives in the redis container",
    );
    let decision = add(
        NodeKind::Decision,
        "Redis for the session cache",
        "We use redis for the session cache because processes share it",
    );
    for i in 0..6 {
        add(
            NodeKind::Note,
            &format!("Cache note {i}"),
            &format!("The page cache for route {i} is warmed at start"),
        );
    }
    for (query, first) in [
        ("why redis session cache", &decision),
        ("session cache için neden redis", &decision),
        ("where is the redis session cache", &fact),
        ("redis session cache nerede", &fact),
    ] {
        let hits = store.hybrid_search(&project, query, None, 5).unwrap();
        assert_eq!(&hits[0].node.id, first, "{query}");
    }
}

#[test]
fn a_question_about_callers_adds_them_to_the_search() {
    let (_dir, store, project) = setup(&[
        ("src/a.rs", "pub fn load_config() -> u8 {\n    1\n}\n"),
        ("src/b.rs", "pub fn start() {\n    load_config();\n}\n"),
    ]);
    let search = |q: &str| {
        text(&call_tool(
            &store,
            &project,
            "code",
            Some(json!({"action": "search", "query": q})),
        ))
        .to_string()
    };
    for q in ["who calls load_config", "load_config nereden çağrılıyor"] {
        let out = search(q);
        assert!(out.contains("calls from function start"), "{q}: {out}");
    }
    assert!(!search("load_config").contains("calls from"));
    // A Turkish question reaches English names.
    assert!(
        search("yapılandırma yükle").contains("load_config")
            || search("ayar yükleme").contains("load_config")
    );
}

#[test]
fn references_to_a_shared_name_are_marked_ambiguous() {
    let (_dir, store, project) = setup(&[
        (
            "src/a.rs",
            "pub fn run() -> u8 {\n    1\n}\npub fn unique_one() {}\n",
        ),
        ("src/b.rs", "pub fn run() -> u8 {\n    2\n}\n"),
        (
            "src/c.rs",
            "pub fn go() {\n    run();\n    unique_one();\n}\n",
        ),
    ]);
    let refs = store.code_references(&project, "run", 10).unwrap();
    assert!(refs.contains("ambiguous: 2 definitions"), "{refs}");
    assert!(
        refs.contains("src/a.rs:1") && refs.contains("src/b.rs:1"),
        "{refs}"
    );
    let refs = store.code_references(&project, "unique_one", 10).unwrap();
    assert!(refs.contains("resolved: one definition"), "{refs}");
    let plan = store.code_change_plan(&project, "run", None, 8);
    if let Ok(plan) = plan {
        assert!(plan.contains("ambiguous"), "{plan}");
    }
}

#[test]
fn a_file_changed_since_indexing_is_marked_on_its_own() {
    let (dir, store, project) = setup(&[
        ("src/a.rs", "pub fn parse_order() {}\n"),
        ("src/b.rs", "pub fn parse_order_line() {}\n"),
    ]);
    store.set_setting_str("code.auto_index", "false").unwrap();
    fs::write(
        dir.path().join("proj/src/a.rs"),
        "// moved\n\npub fn parse_order() {}\n",
    )
    .unwrap();
    let out = call_tool(
        &store,
        &project,
        "code",
        Some(json!({"action": "search", "query": "parse_order"})),
    );
    let out = text(&out);
    let changed: Vec<&str> = out
        .lines()
        .filter(|l| l.contains("changed since indexing"))
        .collect();
    assert_eq!(changed.len(), 1, "{out}");
    assert!(changed[0].contains("src/a.rs"), "{out}");
    // Reading still works: the current lines come back, with the reason.
    let id = store
        .resolve_code_symbol_id(&project, "parse_order")
        .unwrap();
    let read = call_tool(
        &store,
        &project,
        "code",
        Some(json!({"action": "read", "id": id})),
    );
    assert_eq!(read["isError"], false, "{read}");
    assert!(text(&read).contains("src/a.rs:3-3"), "{read}");
}

#[test]
fn a_switched_off_feature_is_an_answer_but_a_bad_edit_is_an_error() {
    let (_dir, store, project) = setup(&[]);
    store.set_setting_str("code.enabled", "false").unwrap();
    let out = call_tool(
        &store,
        &project,
        "code",
        Some(json!({"action": "search", "query": "x"})),
    );
    assert_eq!(out["isError"], false, "{out}");
    assert!(text(&out).starts_with("Not available"), "{out}");
    let edit = call_tool(
        &store,
        &project,
        "code",
        Some(json!({"action": "edit", "id": "s_1", "new_text": "x"})),
    );
    assert_eq!(edit["isError"], true, "{edit}");
}

#[test]
fn a_very_long_answer_keeps_both_ends_and_the_rest_in_a_file() {
    let (dir, store, project) = setup(&[]);
    let body: String = (0..4000).map(|i| format!("line {i}\n")).collect();
    fs::write(dir.path().join("proj/src/long.txt"), &body).unwrap();
    let whole = "x".repeat(200);
    store.set_setting_str("rolling.enabled", "true").unwrap();
    store
        .roll_append(
            &project,
            "default",
            &(0..100)
                .map(|i| cortex_core::rolling::RollChunkInput {
                    kind: None,
                    text: format!("chunk {i} {}", whole.repeat(4)),
                })
                .collect::<Vec<_>>(),
        )
        .unwrap();
    call_tool(
        &store,
        &project,
        "roll",
        Some(json!({"action": "compact", "summary": "s", "keep_recent_tokens": 0})),
    );
    let out = call_tool(
        &store,
        &project,
        "roll",
        Some(json!({"action": "expand", "block_seq": 1})),
    );
    let shown = text(&out);
    assert!(shown.len() < 30_000, "{}", shown.len());
    assert!(
        shown.contains("chunk 0 ") && shown.contains("chunk 99 "),
        "both ends"
    );
    let path = shown
        .split("full text: ")
        .nth(1)
        .and_then(|s| s.split(']').next())
        .expect("path of the full text");
    let full = fs::read_to_string(path).unwrap();
    assert!((0..100).all(|i| full.contains(&format!("chunk {i} "))));
}

#[test]
fn a_question_in_words_finds_the_definition_before_its_tests() {
    let mut tests = String::new();
    for i in 0..12 {
        tests.push_str(&format!(
            "fn session_brief_case_{i}() {{\n    // session brief length cap\n    assert!(true);\n}}\n"
        ));
    }
    let (_dir, store, project) = setup(&[
        (
            "src/brief.rs",
            "/// Shortens the brief of a session to its length cap.\npub fn cap_brief(text: &str) -> &str {\n    text\n}\n",
        ),
        (
            "src/other.rs",
            "pub fn session_open() {}\npub fn length_of() {}\npub fn cap() {}\npub fn cap_all() {}\n",
        ),
        ("src/brief_test.rs", &tests),
    ]);
    let first = |q: &str| {
        let hits = store.search_code(&project, q, None, None, 5).unwrap();
        hits[0].symbol.name.clone()
    };
    assert_eq!(
        first("where is the session brief length cap applied"),
        "cap_brief"
    );
    // A name spelled out wins over longer names that contain it.
    assert_eq!(first("cap"), "cap");
}

#[test]
fn a_name_inside_a_sentence_is_found_first_and_a_path_narrows() {
    let mut noise = String::new();
    for i in 0..100 {
        noise.push_str(&format!("pub fn accept_query_dict_{i}() {{}}\n"));
    }
    let (_dir, store, project) = setup(&[
        ("src/noise.rs", &noise),
        (
            "src/url.rs",
            "pub fn url_for(endpoint: &str) -> String {\n    endpoint.into()\n}\npub fn query() {}\n",
        ),
    ]);
    let hits = store
        .search_code(&project, "Make url_for accept a query dict", None, None, 5)
        .unwrap();
    assert_eq!(hits[0].symbol.name, "url_for");
    // The filter applies before the list is cut, not after.
    let hits = store
        .search_code(&project, "accept a query dict", None, Some("src/url.rs"), 5)
        .unwrap();
    assert_eq!(hits[0].symbol.name, "query");
}

#[test]
fn the_comment_of_a_definition_decides_between_neutral_names() {
    let (_dir, store, project) = setup(&[(
        "src/a.rs",
        "/// Uploads a picture.\npub fn alpha() {}\n\n/// Tries failed uploads again after a pause.\npub fn beta() {}\n\n/// Tries once.\npub fn gamma() {}\n",
    )]);
    let hits = store
        .search_code(&project, "failed uploads tried again", None, None, 5)
        .unwrap();
    assert_eq!(hits[0].symbol.name, "beta");
}

#[test]
fn an_outline_says_what_it_left_out() {
    let body: String = (0..30).map(|i| format!("pub fn f{i}() {{}}\n")).collect();
    let (_dir, store, project) =
        setup(&[("src/a.rs", &body), ("src/b.rs", "pub fn only_b() {}\n")]);
    let ask = |args: Value| text(&call_tool(&store, &project, "code", Some(args))).to_string();
    let part = ask(json!({"action": "outline", "file": "src/a.rs", "limit": 10}));
    assert!(part.contains("20 more symbol(s)"), "{part}");
    assert!(!part.contains("only_b"), "{part}");
}
