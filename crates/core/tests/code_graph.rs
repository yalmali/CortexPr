//! Brain Map code layer: indexed files become graph nodes and symbol-level
//! edges roll up into deterministic file-to-file links.

use cortex_core::api::{
    CODE_GRAPH_MAX_FILES, GRAPH_MAX_NODES, GRAPH_PAYLOAD_BUDGET_BYTES, code_graph_data, graph_data,
    graph_data_with_code,
};
use cortex_core::config::CorePaths;
use cortex_core::store::Store;

fn store_with_project() -> (tempfile::TempDir, Store, String, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let paths = CorePaths::new(dir.path().join("data"));
    let store = Store::open(&paths).unwrap();
    let ws = dir.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    let project = store.ensure_project_at(&ws).unwrap();
    (dir, store, project.id, ws)
}

#[test]
fn code_graph_lists_all_files_and_aggregates_imports_and_calls() {
    let (_dir, store, pid, ws) = store_with_project();
    std::fs::write(
        ws.join("src/util.ts"),
        "export function helper() { return 1; }\n",
    )
    .unwrap();
    std::fs::write(
        ws.join("src/b.ts"),
        "import { helper } from './util';\nexport function useIt() { return helper(); }\n",
    )
    .unwrap();
    std::fs::write(
        ws.join("src/c.ts"),
        "import { useIt } from './b';\nimport React from 'react';\nexport function run() { return useIt(); }\n",
    )
    .unwrap();
    std::fs::write(
        ws.join("src/util.rs"),
        "pub fn rust_helper() -> i32 { 1 }\n",
    )
    .unwrap();
    std::fs::write(
        ws.join("src/lib.rs"),
        "use crate::util::rust_helper;\npub fn rust_run() -> i32 { rust_helper() }\n",
    )
    .unwrap();

    let report = store.index_code(&pid).unwrap();
    assert_eq!(report.indexed_files, 5, "{report:?}");

    let graph = graph_data(&store, &pid).unwrap();
    assert_eq!(graph.nodes.len(), 0, "memory layer stays empty");
    assert_eq!(graph.code.total_files, 5);
    assert_eq!(graph.code.shown_files, 5);
    assert_eq!(graph.code.files.len(), 5);
    assert!(graph.code.total_symbols >= 5);
    assert!(graph.code.raw_edges > 0);
    for file in &graph.code.files {
        assert!(file.id.starts_with("code:"), "{}", file.id);
        assert_eq!(file.id, format!("code:{}", file.path));
        assert!(file.pos.iter().all(|v| v.is_finite()));
    }
    let edge = |src: &str, dst: &str| {
        graph
            .code
            .edges
            .iter()
            .find(|e| e.source == format!("code:{src}") && e.target == format!("code:{dst}"))
            .unwrap_or_else(|| panic!("missing edge {src} -> {dst}: {:?}", graph.code.edges))
    };
    assert!(edge("src/b.ts", "src/util.ts").calls >= 1);
    assert!(edge("src/b.ts", "src/util.ts").imports >= 1);
    assert!(edge("src/c.ts", "src/b.ts").calls >= 1);
    assert!(edge("src/c.ts", "src/b.ts").imports >= 1);
    assert!(edge("src/lib.rs", "src/util.rs").calls >= 1);
    assert!(edge("src/lib.rs", "src/util.rs").imports >= 1);
    assert!(
        graph.code.edges.iter().all(|e| e.source != e.target),
        "self edges are dropped"
    );
    for e in &graph.code.edges {
        assert!(e.weight >= 0.2 && e.weight <= 1.0, "weight {}", e.weight);
    }
    // The unknown package import ('react') must not invent a target file.
    assert!(graph.code.edges.iter().all(|e| !e.target.contains("react")));

    // Deterministic positions/edges on repeated reads (no random layout).
    let again = graph_data(&store, &pid).unwrap();
    assert_eq!(
        serde_json::to_string(&graph.code).unwrap(),
        serde_json::to_string(&again.code).unwrap()
    );

    // Memory-only callers can opt out of the code layer entirely.
    let memory_only = graph_data_with_code(&store, &pid, false).unwrap();
    assert!(memory_only.code.files.is_empty());
    assert!(memory_only.code.edges.is_empty());
    assert_eq!(memory_only.code.total_files, 0);
}

#[test]
fn code_graph_is_project_scoped() {
    let (dir, store, pid_a, ws_a) = store_with_project();
    let ws_b = dir.path().join("ws-b");
    std::fs::create_dir_all(ws_b.join("src")).unwrap();
    let pb = store.ensure_project_at(&ws_b).unwrap();
    std::fs::write(ws_a.join("src/a.ts"), "export const a = 1;\n").unwrap();
    std::fs::write(ws_b.join("src/secret-b.ts"), "export const b = 2;\n").unwrap();
    store.index_code(&pid_a).unwrap();
    store.index_code(&pb.id).unwrap();

    let ga = code_graph_data(&store, &pid_a).unwrap();
    let gb = code_graph_data(&store, &pb.id).unwrap();
    assert!(ga.files.iter().any(|f| f.path == "src/a.ts"));
    assert!(ga.files.iter().all(|f| !f.path.contains("secret-b")));
    assert!(gb.files.iter().any(|f| f.path == "src/secret-b.ts"));
    assert!(gb.files.iter().all(|f| f.path != "src/a.ts"));
}

#[test]
fn code_graph_caps_files_and_reports_shown_and_total() {
    let (_dir, store, pid, _ws) = store_with_project();
    let conn = store.conn();
    let now = 1_700_000_000_000i64;
    {
        let mut stmt = conn
            .prepare(
                "INSERT INTO code_files(project_id, path, lang, size, lines, tokens, sha, mtime, indexed_at, symbols_count)
                 VALUES (?1, ?2, 'rust', 10, ?3, 2, 'sha', 0, ?4, 1)",
            )
            .unwrap();
        for i in 0..(CODE_GRAPH_MAX_FILES + 7) {
            stmt.execute(rusqlite::params![
                pid,
                format!("src/file_{i:04}.rs"),
                (i + 1) as i64,
                now
            ])
            .unwrap();
        }
        // Edge between two files outside the visible cap still counts in
        // total_edges, while shown_edges stays zero.
        conn.execute(
            "INSERT INTO code_edges(project_id, file_path, from_symbol, to_name, to_symbol, relation, created_at)
             VALUES (?1, 'src/file_0000.rs', '', 'crate::file_0001::thing', '', 'imports', ?2)",
            rusqlite::params![pid, now],
        )
        .unwrap();
    }
    let _ = conn;

    let code = code_graph_data(&store, &pid).unwrap();
    assert_eq!(code.total_files, CODE_GRAPH_MAX_FILES + 7);
    assert_eq!(code.shown_files, CODE_GRAPH_MAX_FILES);
    assert_eq!(code.files.len(), CODE_GRAPH_MAX_FILES);
    assert_eq!(code.total_edges, 1);
    assert_eq!(code.shown_edges, 0);
    assert!(code.edges.is_empty());
    assert!(code_graph_data(&store, "p_missing").is_err());
}

#[test]
fn code_graph_resolves_repeated_super_imports() {
    let (_dir, store, pid, ws) = store_with_project();
    std::fs::create_dir_all(ws.join("src/a/b")).unwrap();
    std::fs::write(ws.join("src/a/util.rs"), "pub fn helper() -> i32 { 1 }\n").unwrap();
    std::fs::write(
        ws.join("src/a/b/leaf.rs"),
        "use super::super::util::helper;\npub fn run() -> i32 { helper() }\n",
    )
    .unwrap();
    let report = store.index_code(&pid).unwrap();
    assert_eq!(report.indexed_files, 2, "{report:?}");
    let code = code_graph_data(&store, &pid).unwrap();
    assert!(
        code.edges
            .iter()
            .any(|e| { e.source == "code:src/a/b/leaf.rs" && e.target == "code:src/a/util.rs" }),
        "{:?}",
        code.edges
    );
}

#[test]
fn code_graph_plus_memory_graph_fits_payload_budget() {
    let (_dir, store, pid, _ws) = store_with_project();
    let conn = store.conn();
    let now = 1_700_000_000_000i64;
    // Memory layer at its cap with long summaries (same shape as perf_graph).
    let seq0: i64 = conn
        .query_row("SELECT COALESCE(MAX(seq), 0) FROM nodes", [], |r| r.get(0))
        .unwrap();
    let tx = conn.unchecked_transaction().unwrap();
    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO nodes (id, seq, project_id, kind, title, content, summary, status,
                                    confidence, file_path, content_hash, tags, meta, importance,
                                    access_count, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 'note', ?4, ?5, NULL, 'active', 0.5, ?6, ?7, '[]', '{}', 0.5, 0, ?8, ?8)",
            )
            .unwrap();
        let content = "lorem ipsum dolor sit amet ".repeat(8);
        for i in 0..GRAPH_MAX_NODES {
            stmt.execute(rusqlite::params![
                format!("budget_{i:07}"),
                seq0 + i as i64 + 1,
                pid,
                format!("node {i}"),
                content,
                format!("src/file{i}.rs"),
                format!("h{i:07}"),
                now + i as i64
            ])
            .unwrap();
        }
    }
    tx.commit().unwrap();
    // Code layer at its caps: 2,000 files and 4,000 aggregated import edges.
    {
        let mut files = conn
            .prepare(
                "INSERT INTO code_files(project_id, path, lang, size, lines, tokens, sha, mtime, indexed_at, symbols_count)
                 VALUES (?1, ?2, 'typescript', 100, ?3, 20, 'sha', 0, ?4, 1)",
            )
            .unwrap();
        for i in 0..CODE_GRAPH_MAX_FILES {
            files
                .execute(rusqlite::params![
                    pid,
                    format!("src/some/deeply/nested/module/file_{i:04}.ts"),
                    (i + 1) as i64,
                    now
                ])
                .unwrap();
        }
        let mut edges = conn
            .prepare(
                "INSERT INTO code_edges(project_id, file_path, from_symbol, to_name, to_symbol, relation, created_at)
                 VALUES (?1, ?2, '', ?3, '', 'imports', ?4)",
            )
            .unwrap();
        for i in 0..CODE_GRAPH_MAX_FILES {
            let src = format!("src/some/deeply/nested/module/file_{i:04}.ts");
            for step in [1, 2] {
                let dst = (i + step) % CODE_GRAPH_MAX_FILES;
                edges
                    .execute(rusqlite::params![pid, src, format!("./file_{dst:04}"), now])
                    .unwrap();
            }
        }
    }
    let _ = conn;
    let graph = graph_data(&store, &pid).unwrap();
    let bytes = serde_json::to_vec(&graph).unwrap();
    assert!(
        bytes.len() <= GRAPH_PAYLOAD_BUDGET_BYTES,
        "combined graph payload {} exceeds {}",
        bytes.len(),
        GRAPH_PAYLOAD_BUDGET_BYTES
    );
    assert_eq!(graph.code.total_files, CODE_GRAPH_MAX_FILES);
    assert_eq!(graph.code.total_edges, CODE_GRAPH_MAX_FILES * 2);
    assert_eq!(graph.code.files.len(), graph.code.shown_files);
    assert_eq!(graph.code.edges.len(), graph.code.shown_edges);
    assert!(graph.code.shown_files < graph.code.total_files);
    let shown: std::collections::HashSet<&str> =
        graph.code.files.iter().map(|f| f.id.as_str()).collect();
    assert!(
        graph
            .code
            .edges
            .iter()
            .all(|e| shown.contains(e.source.as_str()) && shown.contains(e.target.as_str()))
    );
    let mut degrees: std::collections::HashMap<&str, u32> = std::collections::HashMap::new();
    for e in &graph.code.edges {
        *degrees.entry(e.source.as_str()).or_insert(0) += 1;
        *degrees.entry(e.target.as_str()).or_insert(0) += 1;
    }
    for file in &graph.code.files {
        assert_eq!(
            file.degree,
            degrees.get(file.id.as_str()).copied().unwrap_or(0),
            "degree must be recomputed from the final trimmed edge set"
        );
    }
}

fn call_links(store: &Store, pid: &str) -> Vec<(String, String)> {
    code_graph_data(store, pid)
        .unwrap()
        .edges
        .iter()
        .filter(|e| e.calls > 0)
        .map(|e| {
            (
                e.source.trim_start_matches("code:").to_string(),
                e.target.trim_start_matches("code:").to_string(),
            )
        })
        .collect()
}

#[test]
fn calls_never_link_files_of_different_languages() {
    let (_dir, store, pid, ws) = store_with_project();
    std::fs::write(
        ws.join("src/helpers.ts"),
        "export function clampValue(n) { return n; }\n",
    )
    .unwrap();
    std::fs::write(
        ws.join("src/lib.rs"),
        "pub fn go() -> i32 { clampValue(1) }\n",
    )
    .unwrap();
    store.index_code(&pid).unwrap();
    assert_eq!(call_links(&store, &pid), vec![]);
}

#[test]
fn ambiguous_and_common_names_do_not_invent_links() {
    let (_dir, store, pid, ws) = store_with_project();
    // `setup` exists in both files and `get` is also a standard method name.
    std::fs::write(
        ws.join("src/a.rs"),
        "pub fn setup() {}\npub fn get() {}\npub fn only_in_a() {}\n",
    )
    .unwrap();
    std::fs::write(ws.join("src/b.rs"), "pub fn setup() {}\n").unwrap();
    std::fs::write(
        ws.join("src/caller.rs"),
        "pub fn run_it(map: M) { setup(); map.get(); }\n",
    )
    .unwrap();
    std::fs::write(
        ws.join("src/clear.rs"),
        "pub fn use_it() { only_in_a(); }\n",
    )
    .unwrap();
    // An import settles which `setup` is meant.
    std::fs::write(
        ws.join("src/imports.rs"),
        "use crate::b::setup;\npub fn boot() { setup(); }\n",
    )
    .unwrap();
    store.index_code(&pid).unwrap();
    assert_eq!(
        call_links(&store, &pid),
        vec![
            ("src/imports.rs".to_string(), "src/b.rs".to_string()),
            ("src/clear.rs".to_string(), "src/a.rs".to_string()),
        ]
    );
}

#[test]
fn a_files_own_function_wins_over_the_same_name_elsewhere() {
    let (_dir, store, pid, ws) = store_with_project();
    std::fs::create_dir_all(ws.join("tests")).unwrap();
    std::fs::write(ws.join("tests/one.rs"), "fn fixture() {}\n").unwrap();
    std::fs::write(
        ws.join("tests/two.rs"),
        "fn fixture() {}\nfn case() { fixture(); }\n",
    )
    .unwrap();
    std::fs::write(ws.join("src/lib.rs"), "pub fn live() { fixture(); }\n").unwrap();
    store.index_code(&pid).unwrap();
    assert_eq!(call_links(&store, &pid), vec![]);
}

#[test]
fn python_stubs_and_test_paths_follow_the_same_resolution_rules() {
    let (_dir, store, pid, ws) = store_with_project();
    std::fs::write(ws.join("src/stub.pyi"), "def pick_name() -> str: ...\n").unwrap();
    std::fs::write(
        ws.join("src/main.py"),
        "def run():\n    return pick_name()\n",
    )
    .unwrap();
    std::fs::write(ws.join("src/foo_test.rs"), "pub fn only_in_test_fn() {}\n").unwrap();
    std::fs::write(
        ws.join("src/caller.rs"),
        "pub fn go() { only_in_test_fn(); }\n",
    )
    .unwrap();
    store.index_code(&pid).unwrap();
    assert_eq!(
        call_links(&store, &pid),
        vec![("src/main.py".to_string(), "src/stub.pyi".to_string())]
    );
}

#[test]
fn links_survive_an_edit_that_moves_the_target_symbol() {
    let (_dir, store, pid, ws) = store_with_project();
    std::fs::write(ws.join("src/target.rs"), "pub fn rare_name() {}\n").unwrap();
    std::fs::write(
        ws.join("src/caller.rs"),
        "pub fn caller() { rare_name(); }\n",
    )
    .unwrap();
    store.index_code(&pid).unwrap();
    let before = call_links(&store, &pid);
    assert_eq!(before.len(), 1);
    std::fs::write(
        ws.join("src/target.rs"),
        "// a new first line moves the symbol\npub fn rare_name() {}\n",
    )
    .unwrap();
    let report = store.index_code(&pid).unwrap();
    assert_eq!(report.indexed_files, 1);
    assert_eq!(call_links(&store, &pid), before);
}

#[test]
fn rust_imports_from_another_workspace_crate_link_to_its_files() {
    let (_dir, store, pid, ws) = store_with_project();
    for (path, text) in [
        (
            "crates/core/Cargo.toml",
            "[package]\nname = \"demo-core\" # shared\nversion = \"0.1.0\"\n",
        ),
        ("crates/core/src/lib.rs", "pub mod store;\n"),
        ("crates/core/src/store.rs", "pub fn open_store() {}\n"),
        (
            "crates/gui/Cargo.toml",
            "[package]\nname = \"demo-gui\"\n\n[lib]\nname = \"gui_lib\"\n",
        ),
        ("crates/gui/src/lib.rs", "pub fn show_window() {}\n"),
        (
            "crates/cli/src/main.rs",
            "use demo_core::store::open_store;\nuse gui_lib::show_window;\nuse serde::Serialize;\nfn main() { open_store(); show_window(); }\n",
        ),
        (
            "crates/core/tests/flow.rs",
            "use demo_core::store::open_store;\nfn flow() { open_store(); }\n",
        ),
    ] {
        let file = ws.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    store.index_code(&pid).unwrap();
    let graph = code_graph_data(&store, &pid).unwrap();
    let imports: Vec<(&str, &str)> = graph
        .edges
        .iter()
        .filter(|e| e.imports > 0)
        .map(|e| (&e.source[5..], &e.target[5..]))
        .collect();
    for expected in [
        ("crates/cli/src/main.rs", "crates/core/src/store.rs"),
        ("crates/cli/src/main.rs", "crates/gui/src/lib.rs"),
        ("crates/core/tests/flow.rs", "crates/core/src/store.rs"),
    ] {
        assert!(imports.contains(&expected), "{expected:?} in {imports:?}");
    }
    assert_eq!(imports.len(), 3, "no invented links: {imports:?}");
}

#[test]
fn unresolved_crate_modules_do_not_invent_lib_rs_links() {
    let (_dir, store, pid, ws) = store_with_project();
    for (path, text) in [
        (
            "crates/core/Cargo.toml",
            "[package]\nname = \"demo-core\"\n",
        ),
        ("crates/core/src/lib.rs", "pub mod store;\n"),
        ("crates/core/src/store.rs", "pub fn open_store() {}\n"),
        ("crates/gui/Cargo.toml", "[package]\nname = \"demo-gui\"\n"),
        ("crates/gui/src/lib.rs", "pub enum Panel { Left }\n"),
        (
            "crates/cli/src/main.rs",
            "use demo_core::missing_module::Thing;\nuse demo_core::store::open_store;\nuse demo_gui::Panel::Left;\nfn main() {}\n",
        ),
    ] {
        let file = ws.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    store.index_code(&pid).unwrap();
    let graph = code_graph_data(&store, &pid).unwrap();
    let imports: Vec<(&str, &str)> = graph
        .edges
        .iter()
        .filter(|e| e.imports > 0)
        .map(|e| (&e.source[5..], &e.target[5..]))
        .collect();
    assert_eq!(
        imports,
        vec![
            ("crates/cli/src/main.rs", "crates/core/src/store.rs"),
            ("crates/cli/src/main.rs", "crates/gui/src/lib.rs"),
        ],
        "no invented root-module link"
    );
}

#[test]
fn a_link_names_the_functions_it_comes_from() {
    let (_dir, store, pid, ws) = store_with_project();
    std::fs::write(
        ws.join("src/tools.ts"),
        "export function zip() { return 1; }\nexport function cut() { return 1; }\n\
         export function dye() { return 1; }\nexport function fold() { return 1; }\n",
    )
    .unwrap();
    std::fs::write(
        ws.join("src/shop.ts"),
        "import { zip, cut, dye, fold } from './tools';\n\
         export function a() { return zip() + cut(); }\nexport function b() { return zip() + dye(); }\n\
         export function c() { return zip() + fold(); }\n",
    )
    .unwrap();
    store.index_code(&pid).unwrap();
    let code = code_graph_data(&store, &pid).unwrap();
    assert_eq!(code.edges.len(), 1);
    // The one called most comes first, the rest by name.
    assert_eq!(code.edges[0].names, ["zip", "cut", "dye"]);
    assert_eq!(code.edges[0].name_count, 4);
}

#[test]
fn python_imports_lead_to_their_files() {
    let (_dir, store, pid, ws) = store_with_project();
    let write = |path: &str, text: &str| {
        let path = ws.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("src/shop/__init__.py", "NAME = 1\n");
    write("src/shop/money.py", "def tax():\n    return 1\n");
    // Has the name of a module of Python's own library.
    write("src/shop/api/json.py", "def dump():\n    return 1\n");
    // Empty, as it often is: not in the index, but the folder is a package.
    write("src/shop/api/__init__.py", "");
    write(
        "src/shop/api/view.py",
        "import json\nfrom ..money import tax  # price\nfrom . import form\nfrom .... import far\n",
    );
    write("src/shop/api/form.py", "import shop.money as m\n");
    write("tests/test_shop.py", "from shop import (money, other)\n");
    store.index_code(&pid).unwrap();
    let code = code_graph_data(&store, &pid).unwrap();
    let mut links: Vec<(&str, &str)> = code
        .edges
        .iter()
        .filter(|e| e.imports > 0)
        .map(|e| (&e.source["code:".len()..], &e.target["code:".len()..]))
        .collect();
    links.sort();
    assert_eq!(
        links,
        [
            ("src/shop/api/form.py", "src/shop/money.py"),
            ("src/shop/api/view.py", "src/shop/api/form.py"),
            ("src/shop/api/view.py", "src/shop/money.py"),
            ("tests/test_shop.py", "src/shop/__init__.py"),
            ("tests/test_shop.py", "src/shop/money.py"),
        ]
    );
}
