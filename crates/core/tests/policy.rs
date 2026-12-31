//! R12 policy core: write globs, edit previews/tokens and rollback defaults.

use std::fs;
use std::path::PathBuf;

use cortex_core::CortexError;
use cortex_core::code_index::CodeEditInput;
use cortex_core::config::CorePaths;
use cortex_core::ids::full_hash;
use cortex_core::settings::glob_match;
use cortex_core::store::Store;
use rusqlite::Connection;

struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    pid: String,
    ws: PathBuf,
    paths: CorePaths,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::create_dir_all(ws.join("tests")).unwrap();
    fs::write(
        ws.join("src/lib.rs"),
        "pub fn greet(name: &str) -> String {\n    format!(\"hi {name}\")\n}\n",
    )
    .unwrap();
    fs::write(
        ws.join("tests/check.rs"),
        "pub fn check_it() -> i32 {\n    1\n}\n",
    )
    .unwrap();
    let paths = CorePaths::new(dir.path().join("data"));
    let store = Store::open(&paths).unwrap();
    let pid = store.ensure_project_at(&ws).unwrap().id;
    Fixture {
        _dir: dir,
        store,
        pid,
        ws,
        paths,
    }
}

fn line_edit(file: &str, sha: &str, start: u32, end: u32, new_text: &str) -> CodeEditInput {
    CodeEditInput {
        id: None,
        file: Some(file.to_string()),
        start_line: Some(start),
        end_line: Some(end),
        sha: Some(sha.to_string()),
        new_text: new_text.to_string(),
    }
}

fn table_counts(paths: &CorePaths) -> Vec<(&'static str, i64)> {
    let conn = Connection::open(&paths.db_path).unwrap();
    let mut out = Vec::new();
    for table in ["checkpoints", "code_files", "code_symbols", "code_edges"] {
        let n: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        out.push((table, n));
    }
    out
}

#[test]
fn glob_matcher_normalizes_and_matches_segments() {
    assert!(glob_match("*.rs", "lib.rs"));
    assert!(!glob_match("*.rs", "src/lib.rs"));
    assert!(glob_match("src/**", "src/lib.rs"));
    assert!(glob_match("src/**", "src/nested/deep/lib.rs"));
    assert!(!glob_match("src/**", "tests/lib.rs"));
    assert!(glob_match("src/**/*.rs", "src/lib.rs"));
    assert!(glob_match("src/**/*.rs", "src/nested/lib.rs"));
    assert!(!glob_match("src/**/*.rs", "src/nested/lib.py"));
    assert!(glob_match("a/**/b", "a/b"));
    assert!(glob_match("a/**/b", "a/x/y/b"));
    assert!(!glob_match("a/**/b", "a/xb"));
    assert!(glob_match("src/?.rs", "src/a.rs"));
    assert!(!glob_match("src/?.rs", "src/ab.rs"));
    assert!(!glob_match("src/?.rs", "src//.rs"));
    // Leading ./, duplicate separators and backslashes normalize on both sides.
    assert!(glob_match("./src/**", "./src/lib.rs"));
    assert!(glob_match("src\\**\\*.rs", "src\\nested\\lib.rs"));
    assert!(glob_match("src//**", "src/a.rs"));
    // Absolute and parent-escaping patterns/paths never match.
    assert!(!glob_match("/etc/**", "/etc/passwd"));
    assert!(!glob_match("src/**", "/etc/passwd"));
    assert!(!glob_match("../**", "../x.rs"));
    assert!(!glob_match("src/**", "../src/lib.rs"));
    assert!(!glob_match("src/../**", "src/lib.rs"));
}

#[test]
fn policy_settings_defaults_validation_and_persistence() {
    let dir = tempfile::tempdir().unwrap();
    let paths = CorePaths::new(dir.path().join("data"));
    let store = Store::open(&paths).unwrap();

    assert!(store.policy_write_globs().unwrap().is_empty());
    assert!(store.policy_path_allowed("anything/at/all.rs"));
    assert!(store.policy_path_allowed("./src\\lib.rs"));
    assert!(store.policy_rollback_dry_run());
    assert!(!store.policy_require_preview());

    store
        .set_setting_str("policy.write_globs", "src/**, ./docs/*.md")
        .unwrap();
    assert_eq!(
        store.policy_write_globs().unwrap(),
        vec!["src/**".to_string(), "docs/*.md".to_string()]
    );
    assert!(store.policy_path_allowed("src/lib.rs"));
    assert!(store.policy_path_allowed("src/deep/lib.rs"));
    assert!(store.policy_path_allowed("docs/readme.md"));
    assert!(!store.policy_path_allowed("tests/check.rs"));
    assert!(!store.policy_path_allowed("./../src/lib.rs"));
    assert!(!store.policy_path_allowed("/absolute/src/lib.rs"));

    assert!(
        store
            .set_setting_str("policy.write_globs", "/etc/**")
            .is_err()
    );
    assert!(
        store
            .set_setting_str("policy.write_globs", "../outside/**")
            .is_err()
    );
    assert!(
        store
            .set_setting_str("policy.write_globs", "src/../secret.rs")
            .is_err()
    );
    assert!(
        store
            .set_setting_str("policy.write_globs", &"a".repeat(513))
            .is_err()
    );
    // Failed writes leave the previous valid policy untouched.
    assert!(store.policy_path_allowed("src/lib.rs"));
    assert!(!store.policy_path_allowed("tests/check.rs"));

    store
        .set_setting_str("policy.write_globs", "src\\**\n*.py")
        .unwrap();
    assert_eq!(
        store.policy_write_globs().unwrap(),
        vec!["src/**".to_string(), "*.py".to_string()]
    );
    assert!(store.policy_path_allowed("src/lib.rs"));
    assert!(store.policy_path_allowed("tool.py"));
    assert!(!store.policy_path_allowed("tests/check.rs"));

    store
        .set_setting_str("policy.rollback_dry_run", "false")
        .unwrap();
    assert!(!store.policy_rollback_dry_run());
    store
        .set_setting_str("policy.require_preview", "true")
        .unwrap();
    assert!(store.policy_require_preview());

    drop(store);
    let store = Store::open(&paths).unwrap();
    assert_eq!(
        store.policy_write_globs().unwrap(),
        vec!["src/**".to_string(), "*.py".to_string()]
    );
    assert!(!store.policy_rollback_dry_run());
    assert!(store.policy_require_preview());
}

#[test]
fn policy_write_globs_fails_closed_on_invalid_stored_values() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    store
        .set_setting_str("policy.write_globs", "src/**")
        .unwrap();
    let raw = |value: &str| {
        store
            .conn()
            .execute(
                "UPDATE settings SET value = ?1 WHERE key = 'policy.write_globs'",
                [value],
            )
            .unwrap();
    };
    raw(r#""../escape,src/**""#);
    assert!(store.policy_write_globs().is_err());
    assert!(!store.policy_path_allowed("src/lib.rs"));
    for broken in ["{not json", "123"] {
        raw(broken);
        assert!(store.policy_write_globs().is_err(), "{broken}");
        assert!(!store.policy_path_allowed("src/lib.rs"), "{broken}");
    }
}

#[test]
fn edit_code_enforces_write_globs_before_any_mutation() {
    let f = fixture();
    f.store.index_code(&f.pid).unwrap();
    f.store
        .set_setting_str("policy.write_globs", "src/**")
        .unwrap();

    let tests_path = f.ws.join("tests/check.rs");
    let tests_src = fs::read_to_string(&tests_path).unwrap();
    let tests_sha = full_hash(tests_src.as_bytes());
    let blocked = line_edit("tests/check.rs", &tests_sha[..8], 2, 2, "    2");
    let before = table_counts(&f.paths);

    let err = f
        .store
        .edit_code_checked(&f.pid, std::slice::from_ref(&blocked), false, None)
        .unwrap_err();
    assert!(matches!(err, CortexError::Validation(_)), "{err}");
    let msg = err.to_string();
    assert!(msg.contains("policy.write_globs"), "{msg}");
    assert!(msg.contains("tests/check.rs"), "{msg}");
    assert_eq!(fs::read_to_string(&tests_path).unwrap(), tests_src);
    assert_eq!(table_counts(&f.paths), before);

    // Preview enforces the same policy and also writes nothing.
    let err = f
        .store
        .edit_code_checked(&f.pid, &[blocked], true, None)
        .unwrap_err();
    assert!(matches!(err, CortexError::Validation(_)), "{err}");
    assert_eq!(fs::read_to_string(&tests_path).unwrap(), tests_src);
    assert_eq!(table_counts(&f.paths), before);

    // Allowed path with normalized spelling works.
    let src_path = f.ws.join("src/lib.rs");
    let src = fs::read_to_string(&src_path).unwrap();
    let src_sha = full_hash(src.as_bytes());
    let allowed = line_edit(
        "./src\\lib.rs",
        &src_sha[..8],
        2,
        2,
        "    format!(\"hello {name}\")",
    );
    let rep = f.store.edit_code(&f.pid, &[allowed]).unwrap();
    assert!(!rep.preview);
    assert_eq!(rep.edited_files.len(), 1);
    assert!(
        fs::read_to_string(&src_path)
            .unwrap()
            .contains("hello {name}")
    );

    // Symbol-id edits resolve to a file and are checked against the globs too.
    let hit = f
        .store
        .search_code(&f.pid, "check_it", None, None, 3)
        .unwrap()
        .remove(0);
    let by_id = CodeEditInput {
        id: Some(hit.symbol.id),
        file: None,
        start_line: None,
        end_line: None,
        sha: None,
        new_text: "pub fn check_it() -> i32 {\n    3\n}".into(),
    };
    let err = f.store.edit_code(&f.pid, &[by_id]).unwrap_err();
    assert!(err.to_string().contains("policy.write_globs"), "{err}");
    assert_eq!(fs::read_to_string(&tests_path).unwrap(), tests_src);

    // Empty globs allow all paths again.
    f.store.set_setting_str("policy.write_globs", "").unwrap();
    assert!(f.store.policy_path_allowed("tests/check.rs"));
    let allowed_again = line_edit("tests/check.rs", &tests_sha[..8], 2, 2, "    2");
    f.store.edit_code(&f.pid, &[allowed_again]).unwrap();
    assert!(fs::read_to_string(&tests_path).unwrap().contains("    2"));
}

#[test]
fn preview_is_side_effect_free_and_require_preview_checks_token() {
    let f = fixture();
    f.store.index_code(&f.pid).unwrap();
    let src_path = f.ws.join("src/lib.rs");
    let original = fs::read_to_string(&src_path).unwrap();
    let sha = full_hash(original.as_bytes());
    let edit = line_edit("src/lib.rs", &sha[..8], 2, 2, "    format!(\"hey {name}\")");
    let before = table_counts(&f.paths);

    let preview = f
        .store
        .edit_code_checked(&f.pid, std::slice::from_ref(&edit), true, None)
        .unwrap();
    assert!(preview.preview);
    assert!(preview.edited_files.is_empty());
    assert_eq!(preview.checkpoint_id, None);
    assert!(!preview.reindexed);
    let token = preview.preview_token.clone().expect("preview token");
    assert!(!token.is_empty());
    assert_eq!(preview.changes.len(), 1);
    let change = &preview.changes[0];
    assert_eq!(change.path, "src/lib.rs");
    assert_eq!(change.start_line, 2);
    assert_eq!(change.end_line, 2);
    assert!(change.chars_added > 0);
    assert!(change.chars_removed > 0);
    assert_eq!(fs::read_to_string(&src_path).unwrap(), original);
    assert_eq!(table_counts(&f.paths), before);

    // Deterministic token for identical edits and current file shas.
    let preview2 = f
        .store
        .edit_code_checked(&f.pid, std::slice::from_ref(&edit), true, None)
        .unwrap();
    assert_eq!(preview2.preview_token.as_deref(), Some(token.as_str()));

    // Require-preview policy rejects missing, blank and wrong tokens without writes.
    f.store
        .set_setting_str("policy.require_preview", "true")
        .unwrap();
    let err = f
        .store
        .edit_code(&f.pid, std::slice::from_ref(&edit))
        .unwrap_err();
    assert!(matches!(err, CortexError::Validation(_)), "{err}");
    assert!(err.to_string().contains("preview=true"), "{err}");
    assert_eq!(fs::read_to_string(&src_path).unwrap(), original);
    assert_eq!(table_counts(&f.paths), before);

    let err = f
        .store
        .edit_code_checked(&f.pid, std::slice::from_ref(&edit), false, Some("  "))
        .unwrap_err();
    assert!(err.to_string().contains("preview=true"), "{err}");

    let err = f
        .store
        .edit_code_checked(&f.pid, std::slice::from_ref(&edit), false, Some("deadbeef"))
        .unwrap_err();
    assert!(matches!(err, CortexError::Validation(_)), "{err}");
    assert!(err.to_string().contains("mismatch"), "{err}");
    assert_eq!(fs::read_to_string(&src_path).unwrap(), original);
    assert_eq!(table_counts(&f.paths), before);

    // Changed edit invalidates the old token.
    let mut changed = edit.clone();
    changed.new_text = "    format!(\"changed {name}\")".into();
    let err = f
        .store
        .edit_code_checked(&f.pid, &[changed], false, Some(&token))
        .unwrap_err();
    assert!(err.to_string().contains("mismatch"), "{err}");
    assert_eq!(fs::read_to_string(&src_path).unwrap(), original);
    assert_eq!(table_counts(&f.paths), before);

    // Preview remains available without a token while the policy is on.
    let preview3 = f
        .store
        .edit_code_checked(&f.pid, std::slice::from_ref(&edit), true, None)
        .unwrap();
    assert_eq!(preview3.preview_token.as_deref(), Some(token.as_str()));

    // Matching token applies the edit normally.
    let rep = f
        .store
        .edit_code_checked(&f.pid, &[edit], false, Some(&token))
        .unwrap();
    assert!(!rep.preview);
    assert_eq!(rep.preview_token, None);
    assert_eq!(rep.edited_files.len(), 1);
    assert!(rep.checkpoint_id.is_some());
    assert!(rep.reindexed);
    assert!(
        fs::read_to_string(&src_path)
            .unwrap()
            .contains("hey {name}")
    );
}

#[test]
fn preview_token_invalidates_when_file_changes_and_optional_when_policy_off() {
    let f = fixture();
    f.store.index_code(&f.pid).unwrap();
    let src_path = f.ws.join("src/lib.rs");
    let original = fs::read_to_string(&src_path).unwrap();
    let hit = f
        .store
        .search_code(&f.pid, "greet", None, None, 3)
        .unwrap()
        .remove(0);
    let by_id = CodeEditInput {
        id: Some(hit.symbol.id),
        file: None,
        start_line: None,
        end_line: None,
        sha: None,
        new_text: "pub fn greet(name: &str) -> String {\n    format!(\"ok {name}\")\n}".into(),
    };
    let token1 = f
        .store
        .edit_code_checked(&f.pid, std::slice::from_ref(&by_id), true, None)
        .unwrap()
        .preview_token
        .unwrap();

    // External file change (re-indexed) yields a different token.
    fs::write(&src_path, format!("{original}// external change\n")).unwrap();
    f.store.index_code(&f.pid).unwrap();
    let hit2 = f
        .store
        .search_code(&f.pid, "greet", None, None, 3)
        .unwrap()
        .remove(0);
    let mut by_id2 = by_id;
    by_id2.id = Some(hit2.symbol.id);
    let token2 = f
        .store
        .edit_code_checked(&f.pid, std::slice::from_ref(&by_id2), true, None)
        .unwrap()
        .preview_token
        .unwrap();
    assert_ne!(token1, token2);

    // With require_preview off a token is optional, but a wrong one is
    // refused: the caller believed it was applying what it previewed.
    let changed = fs::read_to_string(&src_path).unwrap();
    let err = f
        .store
        .edit_code_checked(&f.pid, std::slice::from_ref(&by_id2), false, Some(&token1))
        .unwrap_err();
    assert!(err.to_string().contains("preview token mismatch"), "{err}");
    assert_eq!(fs::read_to_string(&src_path).unwrap(), changed);
    f.store
        .edit_code_checked(&f.pid, &[by_id2], false, None)
        .unwrap();
    assert!(fs::read_to_string(&src_path).unwrap().contains("ok {name}"));
    assert_ne!(fs::read_to_string(&src_path).unwrap(), changed);
}
