//! R13 workspace tool core: ignore-aware tree/grep and guarded apply.

use std::fs;
use std::path::PathBuf;

use cortex_core::CortexError;
use cortex_core::checkpoint::RollbackStatus;
use cortex_core::config::CorePaths;
use cortex_core::ids::full_hash;
use cortex_core::store::Store;
use cortex_core::workspace::{WorkspaceGrepOptions, WorkspaceOp, WorkspaceTreeOptions};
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

fn count(paths: &CorePaths, table: &str) -> i64 {
    let conn = Connection::open(&paths.db_path).unwrap();
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

fn table_counts(paths: &CorePaths) -> Vec<(&'static str, i64)> {
    let mut out = Vec::new();
    for table in [
        "checkpoints",
        "workspace_ops",
        "code_files",
        "code_symbols",
        "nodes",
        "settings",
        "savings_events",
    ] {
        out.push((table, count(paths, table)));
    }
    out
}

fn create_op(path: &str, content: &str) -> WorkspaceOp {
    WorkspaceOp {
        action: "create".into(),
        path: path.into(),
        content: Some(content.into()),
        ..Default::default()
    }
}

fn replace_op(path: &str, old_text: &str, new_text: &str) -> WorkspaceOp {
    WorkspaceOp {
        action: "replace".into(),
        path: path.into(),
        old_text: Some(old_text.into()),
        new_text: Some(new_text.into()),
        ..Default::default()
    }
}

fn rename_op(path: &str, new_path: &str) -> WorkspaceOp {
    WorkspaceOp {
        action: "rename".into(),
        path: path.into(),
        new_path: Some(new_path.into()),
        ..Default::default()
    }
}

fn delete_op(path: &str) -> WorkspaceOp {
    WorkspaceOp {
        action: "delete".into(),
        path: path.into(),
        ..Default::default()
    }
}

#[test]
fn tree_is_ignore_aware_excludes_data_root_and_symlinks_with_subdir_and_truncation() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::create_dir_all(ws.join("node_modules/pkg")).unwrap();
    fs::write(ws.join(".gitignore"), "ignored.txt\n").unwrap();
    fs::write(ws.join("root.txt"), "root\n").unwrap();
    fs::write(ws.join("ignored.txt"), "ignored\n").unwrap();
    fs::write(ws.join("src/a.rs"), "fn a() {}\n").unwrap();
    fs::write(ws.join("src/b.rs"), "fn b() {}\n").unwrap();
    fs::write(ws.join("node_modules/pkg/index.js"), "x\n").unwrap();
    let outside = dir.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.txt"), "outside\n").unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(outside.join("secret.txt"), ws.join("link.txt")).unwrap();
        symlink(&outside, ws.join("linkdir")).unwrap();
    }

    // Data root lives inside the workspace as `.cortex`.
    let paths = CorePaths::new(ws.join(".cortex"));
    let store = Store::open(&paths).unwrap();
    let pid = store.ensure_project_at(&ws).unwrap().id;

    let rep = store
        .workspace_tree(
            &pid,
            &WorkspaceTreeOptions {
                path: None,
                max_entries: 200,
            },
        )
        .unwrap();
    let listed: Vec<&str> = rep.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        listed,
        vec![".gitignore", "root.txt", "src/a.rs", "src/b.rs"],
        "unexpected tree: {listed:?}"
    );
    assert!(!rep.truncated);
    assert_eq!(rep.total_files, 4);
    assert!(!rep.text.contains("ignored.txt"));
    assert!(!rep.text.contains("node_modules"));
    assert!(!rep.text.contains(".cortex"));
    assert!(!rep.text.contains("link"));
    assert_eq!(rep.files[1].bytes, 5);
    assert!(rep.text.contains("src/a.rs"));

    // Subdir filter.
    let sub = store
        .workspace_tree(
            &pid,
            &WorkspaceTreeOptions {
                path: Some("src".into()),
                max_entries: 200,
            },
        )
        .unwrap();
    let sub_paths: Vec<&str> = sub.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(sub_paths, vec!["src/a.rs", "src/b.rs"]);
    assert_eq!(sub.total_files, 2);

    // Truncation notice and bounded entries.
    let trunc = store
        .workspace_tree(
            &pid,
            &WorkspaceTreeOptions {
                path: None,
                max_entries: 1,
            },
        )
        .unwrap();
    assert_eq!(trunc.files.len(), 1);
    assert!(trunc.truncated);
    assert_eq!(trunc.total_files, 4);
    assert!(trunc.text.contains("truncated"), "{}", trunc.text);

    // Unsafe prefixes: traversal, data root, missing, symlink dir.
    for bad in ["../outside", ".cortex", "missing-dir"] {
        let err = store
            .workspace_tree(
                &pid,
                &WorkspaceTreeOptions {
                    path: Some(bad.into()),
                    max_entries: 200,
                },
            )
            .unwrap_err();
        assert!(
            matches!(err, CortexError::Security(_) | CortexError::NotFound(_)),
            "{bad}: {err}"
        );
    }
    #[cfg(unix)]
    {
        let err = store
            .workspace_tree(
                &pid,
                &WorkspaceTreeOptions {
                    path: Some("linkdir".into()),
                    max_entries: 200,
                },
            )
            .unwrap_err();
        assert!(matches!(err, CortexError::Security(_)), "{err}");
    }
}

#[test]
fn tree_unsafe_root_equal_to_data_root_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    fs::create_dir_all(&ws).unwrap();
    fs::write(ws.join("a.txt"), "a\n").unwrap();
    let paths = CorePaths::new(&ws);
    let store = Store::open(&paths).unwrap();
    let pid = store.ensure_project_at(&ws).unwrap().id;
    let err = store
        .workspace_tree(&pid, &WorkspaceTreeOptions::default())
        .unwrap_err();
    assert!(matches!(err, CortexError::Security(_)), "{err}");
}

#[test]
fn grep_is_literal_case_insensitive_redacted_globbed_bounded_and_read_only() {
    let f = fixture();
    fs::write(
        f.ws.join("src/lib.rs"),
        "let msg = \"Hello World\";\nlet secret = \"AKIAIOSFODNN7EXAMPLE\";\n",
    )
    .unwrap();
    fs::write(f.ws.join("notes.md"), "hello from notes\n").unwrap();
    fs::write(f.ws.join(".gitignore"), "ignored.txt\n").unwrap();
    fs::write(f.ws.join("ignored.txt"), "hello ignored\n").unwrap();
    fs::write(f.ws.join("binary.bin"), b"\x00hello binary\n").unwrap();
    let mut big = String::from("hello big\n");
    big.push_str(&"x".repeat(2000));
    fs::write(f.ws.join("big.txt"), big).unwrap();

    let before = table_counts(&f.paths);

    // Literal case-insensitive matches; binary, large (>1 KiB clamp) and
    // ignored files are skipped.
    let rep = f
        .store
        .workspace_grep(
            &f.pid,
            &WorkspaceGrepOptions {
                pattern: "HELLO".into(),
                glob: None,
                max_matches: 50,
                max_file_bytes: Some(10), // clamps to 1 KiB minimum
            },
        )
        .unwrap();
    let hits: Vec<(String, usize)> = rep
        .matches
        .iter()
        .map(|m| (m.path.clone(), m.line))
        .collect();
    assert_eq!(
        hits,
        vec![("notes.md".to_string(), 1), ("src/lib.rs".to_string(), 1)],
        "{}",
        rep.text
    );
    assert!(!rep.truncated);
    // src/lib.rs, notes.md and .gitignore were scanned (big, binary and ignored skipped).
    assert_eq!(rep.files_scanned, 3);
    assert!(
        rep.text
            .contains("src/lib.rs:1: let msg = \"Hello World\";")
    );
    assert!(!rep.text.contains("binary.bin"));
    assert!(!rep.text.contains("big.txt"));
    assert!(!rep.text.contains("ignored.txt"));

    // Glob filter narrows scanned files.
    let globbed = f
        .store
        .workspace_grep(
            &f.pid,
            &WorkspaceGrepOptions {
                pattern: "hello".into(),
                glob: Some("src/**".into()),
                max_matches: 50,
                max_file_bytes: Some(1024),
            },
        )
        .unwrap();
    assert_eq!(globbed.matches.len(), 1);
    assert_eq!(globbed.matches[0].path, "src/lib.rs");
    assert_eq!(globbed.files_scanned, 1);

    // Secret in preview is redacted.
    let secret = f
        .store
        .workspace_grep(
            &f.pid,
            &WorkspaceGrepOptions {
                pattern: "secret".into(),
                glob: None,
                max_matches: 50,
                max_file_bytes: Some(1024),
            },
        )
        .unwrap();
    assert_eq!(secret.matches.len(), 1);
    let preview = &secret.matches[0].preview;
    assert!(preview.contains("REDACTED"), "{preview}");
    assert!(!preview.contains("AKIAIOSFODNN7EXAMPLE"), "{preview}");

    // Max matches truncation with explicit notice.
    let truncated = f
        .store
        .workspace_grep(
            &f.pid,
            &WorkspaceGrepOptions {
                pattern: "l".into(),
                glob: None,
                max_matches: 1,
                max_file_bytes: Some(1024),
            },
        )
        .unwrap();
    assert_eq!(truncated.matches.len(), 1);
    assert!(truncated.truncated);
    assert!(truncated.text.contains("truncated"), "{}", truncated.text);

    // Empty patterns rejected.
    for bad in ["", "   "] {
        let err = f
            .store
            .workspace_grep(
                &f.pid,
                &WorkspaceGrepOptions {
                    pattern: bad.into(),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert!(matches!(err, CortexError::InvalidInput(_)), "{err}");
    }

    // Read-only: no table counts changed.
    assert_eq!(table_counts(&f.paths), before);
}

#[test]
fn apply_crud_creates_one_checkpoint_journals_no_content_reindexes_and_rolls_back() {
    let f = fixture();
    let lib_original = "pub fn greet() -> &'static str {\n    \"hi\"\n}\n";
    fs::write(f.ws.join("src/lib.rs"), lib_original).unwrap();
    fs::write(f.ws.join("old.txt"), "alpha\nbeta\n").unwrap();
    fs::write(f.ws.join("remove.txt"), "bye\n").unwrap();
    f.store.index_code(&f.pid).unwrap();
    let cp_before = count(&f.paths, "checkpoints");
    let ops_before = count(&f.paths, "workspace_ops");

    let ops = vec![
        create_op("src/created.txt", "new content"),
        replace_op("src/lib.rs", "fn greet", "fn farewell"),
        rename_op("old.txt", "archive/moved.txt"),
        delete_op("remove.txt"),
    ];
    let rep = f.store.workspace_apply(&f.pid, &ops, false, None).unwrap();
    assert!(!rep.preview);
    assert_eq!(rep.preview_token, None);
    assert!(rep.checkpoint_id.is_some());
    assert_eq!(rep.ops_applied, 4);
    assert_eq!(rep.ops.len(), 4);
    assert!(rep.reindexed, "{}", rep.text);
    let cp_id = rep.checkpoint_id.clone().unwrap();
    assert!(rep.text.contains(&cp_id), "{}", rep.text);
    assert!(rep.text.contains("rollback"), "{}", rep.text);

    // Filesystem effects.
    let lib_after = fs::read_to_string(f.ws.join("src/lib.rs")).unwrap();
    assert!(lib_after.contains("fn farewell"));
    assert_eq!(
        fs::read_to_string(f.ws.join("src/created.txt")).unwrap(),
        "new content"
    );
    assert!(!f.ws.join("old.txt").exists());
    assert_eq!(
        fs::read_to_string(f.ws.join("archive/moved.txt")).unwrap(),
        "alpha\nbeta\n"
    );
    assert!(!f.ws.join("remove.txt").exists());

    // Per-op result metadata.
    assert_eq!(rep.ops[0].action, "create");
    assert_eq!(rep.ops[0].path, "src/created.txt");
    assert_eq!(rep.ops[0].sha_before, None);
    assert_eq!(
        rep.ops[0].sha_after.as_deref(),
        Some(full_hash(b"new content").as_str())
    );
    assert_eq!(rep.ops[0].bytes_before, 0);
    assert_eq!(rep.ops[0].bytes_after, 11);
    assert_eq!(rep.ops[1].action, "replace");
    assert_eq!(
        rep.ops[1].sha_before.as_deref(),
        Some(full_hash(lib_original.as_bytes()).as_str())
    );
    assert_eq!(
        rep.ops[1].sha_after.as_deref(),
        Some(full_hash(lib_after.as_bytes()).as_str())
    );
    assert_eq!(rep.ops[1].bytes_after, lib_after.len());
    assert_eq!(rep.ops[2].action, "rename");
    assert_eq!(rep.ops[2].path, "archive/moved.txt");
    assert_eq!(rep.ops[2].old_path.as_deref(), Some("old.txt"));
    assert_eq!(rep.ops[2].sha_before, rep.ops[2].sha_after);
    assert_eq!(
        rep.ops[2].sha_after.as_deref(),
        Some(full_hash(b"alpha\nbeta\n").as_str())
    );
    assert_eq!(rep.ops[3].action, "delete");
    assert_eq!(rep.ops[3].path, "remove.txt");
    assert_eq!(
        rep.ops[3].sha_before.as_deref(),
        Some(full_hash(b"bye\n").as_str())
    );
    assert_eq!(rep.ops[3].sha_after, None);
    assert_eq!(rep.ops[3].bytes_before, 4);
    assert_eq!(rep.ops[3].bytes_after, 0);

    // Exactly one checkpoint for the apply.
    assert_eq!(count(&f.paths, "checkpoints"), cp_before + 1);
    assert_eq!(count(&f.paths, "workspace_ops"), ops_before + 4);

    // Journal rows: metadata hashes only, no content columns/values.
    let conn = Connection::open(&f.paths.db_path).unwrap();
    let mut stmt = conn.prepare("PRAGMA table_info(workspace_ops)").unwrap();
    let columns: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(1))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    for col in &columns {
        let lower = col.to_lowercase();
        assert!(
            !lower.contains("content")
                && !matches!(lower.as_str(), "old_text" | "new_text" | "body" | "text"),
            "unexpected content column in workspace_ops: {col}"
        );
    }

    let mut stmt = conn
        .prepare(
            "SELECT project_id, checkpoint_id, path, action, old_path, sha_before, sha_after
             FROM workspace_ops WHERE project_id = ?1 ORDER BY rowid",
        )
        .unwrap();
    type WorkspaceOpRow = (
        String,
        Option<String>,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let rows: Vec<WorkspaceOpRow> = stmt
        .query_map([&f.pid], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(rows.len(), 4);
    for row in &rows {
        assert_eq!(row.0, f.pid);
        assert_eq!(row.1.as_deref(), Some(cp_id.as_str()));
    }
    assert_eq!(rows[0].2, "src/created.txt");
    assert_eq!(rows[0].3, "create");
    assert_eq!(
        rows[0].6.as_deref(),
        Some(full_hash(b"new content").as_str())
    );
    assert_eq!(rows[2].2, "archive/moved.txt");
    assert_eq!(rows[2].3, "rename");
    assert_eq!(rows[2].4.as_deref(), Some("old.txt"));
    assert_eq!(rows[3].2, "remove.txt");
    assert_eq!(rows[3].3, "delete");

    let joined: String = conn
        .query_row(
            "SELECT group_concat(path || '|' || action || '|' || COALESCE(old_path,'') || '|' ||
                    COALESCE(sha_before,'') || '|' || COALESCE(sha_after,''), '\n')
             FROM workspace_ops WHERE project_id = ?1",
            [&f.pid],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!joined.contains("new content"), "{joined}");
    assert!(!joined.contains("fn farewell"), "{joined}");
    assert!(!joined.contains("alpha"), "{joined}");

    // Code index refreshed after the edit.
    let hits = f
        .store
        .search_code(&f.pid, "farewell", None, None, 3)
        .unwrap();
    assert!(
        hits.iter()
            .any(|h| h.symbol.name == "farewell" && h.symbol.file_path == "src/lib.rs"),
        "expected farewell symbol after reindex"
    );

    // Rollback restores all initial files including created/renamed/deleted.
    let rb = f.store.rollback_checkpoint(&f.pid, &cp_id, true).unwrap();
    assert_eq!(rb.status, RollbackStatus::Complete, "{:?}", rb);
    assert_eq!(
        fs::read_to_string(f.ws.join("src/lib.rs")).unwrap(),
        lib_original
    );
    assert!(!f.ws.join("src/created.txt").exists());
    assert!(!f.ws.join("archive/moved.txt").exists());
    assert_eq!(
        fs::read_to_string(f.ws.join("old.txt")).unwrap(),
        "alpha\nbeta\n"
    );
    assert_eq!(
        fs::read_to_string(f.ws.join("remove.txt")).unwrap(),
        "bye\n"
    );
}

#[test]
fn apply_validation_failures_leave_files_and_db_unchanged() {
    let f = fixture();
    fs::write(f.ws.join("src/unique.txt"), "one two\n").unwrap();
    fs::write(f.ws.join("src/multi.txt"), "hello\nhello\n").unwrap();
    let big_original = format!("a{}", "b".repeat(2 * 1024 * 1024 - 1));
    fs::write(f.ws.join("src/big.txt"), &big_original).unwrap();
    let before_counts = table_counts(&f.paths);
    let before_unique = fs::read_to_string(f.ws.join("src/unique.txt")).unwrap();
    let before_multi = fs::read_to_string(f.ws.join("src/multi.txt")).unwrap();

    let assert_err = |ops: &[WorkspaceOp], needle: &str| {
        let err = f
            .store
            .workspace_apply(&f.pid, ops, false, None)
            .unwrap_err();
        assert!(
            matches!(
                err,
                CortexError::Validation(_)
                    | CortexError::InvalidInput(_)
                    | CortexError::NotFound(_)
                    | CortexError::Security(_)
            ),
            "{err}"
        );
        let msg = err.to_string();
        assert!(msg.contains(needle), "expected '{needle}' in: {msg}");
        assert_eq!(table_counts(&f.paths), before_counts);
        assert_eq!(
            fs::read_to_string(f.ws.join("src/unique.txt")).unwrap(),
            before_unique
        );
        assert_eq!(
            fs::read_to_string(f.ws.join("src/multi.txt")).unwrap(),
            before_multi
        );
    };

    // Replace requires exact unique old_text with line/occurrence hints.
    assert_err(&[replace_op("src/unique.txt", "zzz", "x")], "0 occurrence");
    assert_err(
        &[replace_op("src/unique.txt", "zzz", "x")],
        "src/unique.txt",
    );
    assert_err(
        &[replace_op("src/multi.txt", "hello", "x")],
        "found 2 occurrence",
    );
    assert_err(&[replace_op("src/multi.txt", "hello", "x")], "lines 1, 2");
    assert_err(
        &[replace_op("src/unique.txt", "", "x")],
        "old_text must not be empty",
    );
    assert_err(
        &[WorkspaceOp {
            action: "replace".into(),
            path: "src/unique.txt".into(),
            old_text: Some("one".into()),
            ..Default::default()
        }],
        "new_text is required",
    );

    // Closed action/fields and existence checks.
    assert_err(&[delete_op("src/missing.txt")], "file not found");
    assert_err(
        &[rename_op("src/missing.txt", "src/other.txt")],
        "file not found",
    );
    assert_err(
        &[rename_op("src/unique.txt", "src/multi.txt")],
        "destination already exists",
    );
    assert_err(
        &[rename_op("src/unique.txt", "src/unique.txt")],
        "must differ",
    );
    assert_err(&[create_op("src/unique.txt", "x")], "already exists");
    assert_err(
        &[WorkspaceOp {
            action: "move".into(),
            path: "src/unique.txt".into(),
            ..Default::default()
        }],
        "unknown action",
    );
    assert_err(
        &[WorkspaceOp {
            action: "create".into(),
            path: "src/x.txt".into(),
            content: None,
            ..Default::default()
        }],
        "content is required",
    );
    assert_err(
        &[WorkspaceOp {
            action: "create".into(),
            path: "src/x.txt".into(),
            content: Some("x".into()),
            new_text: Some("unexpected".into()),
            ..Default::default()
        }],
        "not accepted",
    );

    // Batch-level validation: duplicates, too many ops, size limits.
    assert_err(
        &[create_op("dup.txt", "a"), delete_op("dup.txt")],
        "duplicate path",
    );
    let dup: Vec<WorkspaceOp> = (0..21)
        .map(|i| delete_op(&format!("src/{i}.txt")))
        .collect();
    assert_err(&dup, "at most 20");
    let mut empty_batch: Vec<WorkspaceOp> = Vec::new();
    let err = f
        .store
        .workspace_apply(&f.pid, &empty_batch, false, None)
        .unwrap_err();
    assert!(matches!(err, CortexError::InvalidInput(_)), "{err}");
    empty_batch.clear();
    assert_err(
        &[create_op("src/huge.txt", &"x".repeat(1024 * 1024 + 1))],
        "too large",
    );
    assert_err(
        &[replace_op("src/big.txt", "a", "cc")],
        "resulting file too large",
    );

    // Path traversal, absolute paths, NUL bytes.
    assert_err(&[create_op("../escape.txt", "x")], "..");
    assert_err(&[create_op("/tmp/escape.txt", "x")], "relative");
    assert_err(&[create_op("src/bad\0name.txt", "x")], "invalid");
    assert_err(&[delete_op("src/../unique.txt")], "..");
    assert!(!f.ws.parent().unwrap().join("escape.txt").exists());
    assert!(f.ws.join("src/unique.txt").exists());
}

#[test]
fn apply_refuses_symlinked_paths_and_data_root_targets() {
    // Symlink path checks.
    let f = fixture();
    let outside = f.ws.parent().unwrap().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("target.txt"), "outside\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(&outside, f.ws.join("linkdir")).unwrap();
        symlink(outside.join("target.txt"), f.ws.join("link.txt")).unwrap();

        let before = table_counts(&f.paths);
        for ops in [
            vec![create_op("linkdir/evil.txt", "x")],
            vec![replace_op("link.txt", "outside", "changed")],
            vec![delete_op("link.txt")],
            vec![rename_op("link.txt", "moved.txt")],
        ] {
            let err = f
                .store
                .workspace_apply(&f.pid, &ops, false, None)
                .unwrap_err();
            assert!(matches!(err, CortexError::Security(_)), "{err}");
            assert_eq!(table_counts(&f.paths), before);
            assert_eq!(
                fs::read_to_string(outside.join("target.txt")).unwrap(),
                "outside\n"
            );
            assert!(!outside.join("evil.txt").exists());
        }
    }
    #[cfg(windows)]
    {
        let junction = f.ws.join("linkdir");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&outside)
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J failed");
        let before = table_counts(&f.paths);
        for ops in [
            vec![create_op("linkdir/evil.txt", "x")],
            vec![replace_op("linkdir/target.txt", "outside", "changed")],
            vec![delete_op("linkdir/target.txt")],
            vec![rename_op("linkdir/target.txt", "moved.txt")],
        ] {
            let err = f
                .store
                .workspace_apply(&f.pid, &ops, false, None)
                .unwrap_err();
            assert!(matches!(err, CortexError::Security(_)), "{err}");
            assert_eq!(table_counts(&f.paths), before);
            assert_eq!(
                fs::read_to_string(outside.join("target.txt")).unwrap(),
                "outside\n"
            );
            assert!(!outside.join("evil.txt").exists());
        }
    }

    // Data root inside workspace: targets under it are refused, other paths work.
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    fs::create_dir_all(&ws).unwrap();
    let paths = CorePaths::new(ws.join(".cortex"));
    let store = Store::open(&paths).unwrap();
    let pid = store.ensure_project_at(&ws).unwrap().id;
    let err = store
        .workspace_apply(&pid, &[create_op(".cortex/pwned.txt", "x")], false, None)
        .unwrap_err();
    assert!(matches!(err, CortexError::Security(_)), "{err}");
    assert!(!ws.join(".cortex/pwned.txt").exists());
    assert_eq!(count(&paths, "workspace_ops"), 0);
    let ok = store
        .workspace_apply(&pid, &[create_op("safe.txt", "ok")], false, None)
        .unwrap();
    assert_eq!(ok.ops_applied, 1);
    assert!(ws.join("safe.txt").exists());
}

#[test]
fn apply_policy_write_globs_blocks_before_any_mutation() {
    let f = fixture();
    fs::write(f.ws.join("src/allowed.txt"), "a\n").unwrap();
    fs::create_dir_all(f.ws.join("docs")).unwrap();
    fs::write(f.ws.join("docs/blocked.txt"), "b\n").unwrap();
    f.store
        .set_setting_str("policy.write_globs", "src/**")
        .unwrap();
    let before = table_counts(&f.paths);

    let blocked_cases: Vec<(Vec<WorkspaceOp>, &str)> = vec![
        (vec![create_op("docs/new.txt", "x")], "docs/new.txt"),
        (
            vec![replace_op("docs/blocked.txt", "b", "c")],
            "docs/blocked.txt",
        ),
        (
            vec![rename_op("src/allowed.txt", "docs/moved.txt")],
            "docs/moved.txt",
        ),
        (
            vec![rename_op("docs/blocked.txt", "src/moved.txt")],
            "docs/blocked.txt",
        ),
        (vec![delete_op("docs/blocked.txt")], "docs/blocked.txt"),
    ];
    for (ops, path) in blocked_cases {
        let err = f
            .store
            .workspace_apply(&f.pid, &ops, false, None)
            .unwrap_err();
        assert!(matches!(err, CortexError::Validation(_)), "{err}");
        let msg = err.to_string();
        assert!(msg.contains("policy.write_globs"), "{msg}");
        assert!(msg.contains(path), "{msg}");
        assert_eq!(table_counts(&f.paths), before);
        assert_eq!(
            fs::read_to_string(f.ws.join("src/allowed.txt")).unwrap(),
            "a\n"
        );
        assert_eq!(
            fs::read_to_string(f.ws.join("docs/blocked.txt")).unwrap(),
            "b\n"
        );
        assert!(!f.ws.join("docs/new.txt").exists());
        assert!(!f.ws.join("docs/moved.txt").exists());
        assert!(!f.ws.join("src/moved.txt").exists());
    }

    // Preview enforces the same policy and writes nothing.
    let err = f
        .store
        .workspace_apply(&f.pid, &[create_op("docs/preview.txt", "x")], true, None)
        .unwrap_err();
    assert!(err.to_string().contains("policy.write_globs"), "{err}");
    assert_eq!(table_counts(&f.paths), before);
    assert!(!f.ws.join("docs/preview.txt").exists());

    // Allowed path still works.
    let rep = f
        .store
        .workspace_apply(&f.pid, &[create_op("src/new.txt", "ok")], false, None)
        .unwrap();
    assert_eq!(rep.ops_applied, 1);
    assert_eq!(fs::read_to_string(f.ws.join("src/new.txt")).unwrap(), "ok");
}

#[test]
fn preview_is_side_effect_free_deterministic_and_require_preview_gates_apply() {
    let f = fixture();
    fs::write(f.ws.join("src/lib.rs"), "hello\n").unwrap();
    let ops = vec![
        replace_op("src/lib.rs", "hello", "world"),
        create_op("extra.txt", "extra"),
    ];
    let before = table_counts(&f.paths);

    let preview = f.store.workspace_apply(&f.pid, &ops, true, None).unwrap();
    assert!(preview.preview);
    let token = preview.preview_token.clone().expect("preview token");
    assert!(!token.is_empty());
    assert_eq!(preview.checkpoint_id, None);
    assert!(!preview.reindexed);
    assert_eq!(preview.ops_applied, 0);
    assert_eq!(preview.ops.len(), 2);
    assert!(preview.text.contains("preview only"), "{}", preview.text);
    assert!(preview.text.contains(&token), "{}", preview.text);
    assert!(preview.text.contains("preview_token"), "{}", preview.text);
    assert_eq!(
        fs::read_to_string(f.ws.join("src/lib.rs")).unwrap(),
        "hello\n"
    );
    assert!(!f.ws.join("extra.txt").exists());
    assert_eq!(table_counts(&f.paths), before);

    // Deterministic token for identical ops and current file shas.
    let preview2 = f.store.workspace_apply(&f.pid, &ops, true, None).unwrap();
    assert_eq!(preview2.preview_token.as_deref(), Some(token.as_str()));

    f.store
        .set_setting_str("policy.require_preview", "true")
        .unwrap();
    // Setting write is the only DB change from here on.
    let after_setting = table_counts(&f.paths);

    // Missing/blank/wrong token rejected without writes.
    for provided in [None, Some("  ")] {
        let err = f
            .store
            .workspace_apply(&f.pid, &ops, false, provided)
            .unwrap_err();
        assert!(matches!(err, CortexError::Validation(_)), "{err}");
        assert!(err.to_string().contains("preview=true"), "{err}");
        assert_eq!(table_counts(&f.paths), after_setting);
        assert_eq!(
            fs::read_to_string(f.ws.join("src/lib.rs")).unwrap(),
            "hello\n"
        );
        assert!(!f.ws.join("extra.txt").exists());
    }
    let err = f
        .store
        .workspace_apply(&f.pid, &ops, false, Some("deadbeef"))
        .unwrap_err();
    assert!(err.to_string().contains("mismatch"), "{err}");
    assert_eq!(table_counts(&f.paths), after_setting);

    // Changed ops invalidate the token.
    let changed = vec![
        replace_op("src/lib.rs", "hello", "other"),
        create_op("extra.txt", "extra"),
    ];
    let err = f
        .store
        .workspace_apply(&f.pid, &changed, false, Some(&token))
        .unwrap_err();
    assert!(err.to_string().contains("mismatch"), "{err}");
    assert_eq!(table_counts(&f.paths), after_setting);

    // External file edit makes the old token stale.
    fs::write(f.ws.join("src/lib.rs"), "hello changed\n").unwrap();
    let err = f
        .store
        .workspace_apply(&f.pid, &ops, false, Some(&token))
        .unwrap_err();
    assert!(err.to_string().contains("mismatch"), "{err}");
    assert_eq!(
        fs::read_to_string(f.ws.join("src/lib.rs")).unwrap(),
        "hello changed\n"
    );
    assert!(!f.ws.join("extra.txt").exists());
    assert_eq!(table_counts(&f.paths), after_setting);

    // Preview remains available and returns the fresh matching token.
    let fresh = f.store.workspace_apply(&f.pid, &ops, true, None).unwrap();
    let fresh_token = fresh.preview_token.clone().unwrap();
    assert_ne!(fresh_token, token);
    assert_eq!(table_counts(&f.paths), after_setting);

    let rep = f
        .store
        .workspace_apply(&f.pid, &ops, false, Some(&fresh_token))
        .unwrap();
    assert!(!rep.preview);
    assert_eq!(rep.preview_token, None);
    assert_eq!(rep.ops_applied, 2);
    assert!(rep.checkpoint_id.is_some());
    assert_eq!(
        fs::read_to_string(f.ws.join("src/lib.rs")).unwrap(),
        "world changed\n"
    );
    assert_eq!(fs::read_to_string(f.ws.join("extra.txt")).unwrap(), "extra");
    assert_eq!(count(&f.paths, "workspace_ops"), 2);
}

#[test]
fn apply_write_failure_rolls_back_via_checkpoint_and_reports_recovery() {
    let f = fixture();
    fs::write(f.ws.join("keep.txt"), "keep\n").unwrap();
    let cp_before = count(&f.paths, "checkpoints");
    let ops_before = count(&f.paths, "workspace_ops");

    // First create succeeds (`blocked` is a file); second needs `blocked` as a
    // parent directory and fails during apply, triggering checkpoint rollback.
    let ops = vec![
        create_op("blocked", "x"),
        create_op("blocked/child.txt", "y"),
    ];
    let err = f
        .store
        .workspace_apply(&f.pid, &ops, false, None)
        .unwrap_err();
    assert!(matches!(err, CortexError::Validation(_)), "{err}");
    let msg = err.to_string();
    assert!(msg.contains("workspace apply failed"), "{msg}");
    assert!(msg.contains("checkpoint c_"), "{msg}");
    assert!(msg.contains("rollback"), "{msg}");
    assert!(msg.contains("recovery checkpoint"), "{msg}");

    // Created file was rolled back, existing file untouched, no journal rows.
    assert!(
        !f.ws.join("blocked").exists(),
        "blocked should be rolled back"
    );
    assert!(!f.ws.join("blocked/child.txt").exists());
    assert_eq!(fs::read_to_string(f.ws.join("keep.txt")).unwrap(), "keep\n");
    assert_eq!(count(&f.paths, "workspace_ops"), ops_before);
    // Apply checkpoint + recovery checkpoint from rollback.
    assert_eq!(count(&f.paths, "checkpoints"), cp_before + 2);
}

#[test]
fn workspace_operations_are_project_isolated() {
    let f = fixture();
    let ws2 = f.ws.parent().unwrap().join("ws2");
    fs::create_dir_all(&ws2).unwrap();
    fs::write(f.ws.join("a.txt"), "first\n").unwrap();
    fs::write(ws2.join("a.txt"), "second\n").unwrap();
    let pid2 = f.store.ensure_project_at(&ws2).unwrap().id;
    assert_ne!(f.pid, pid2);

    let rep = f
        .store
        .workspace_apply(
            &f.pid,
            &[replace_op("a.txt", "first", "changed")],
            false,
            None,
        )
        .unwrap();
    assert_eq!(rep.ops_applied, 1);
    assert_eq!(fs::read_to_string(f.ws.join("a.txt")).unwrap(), "changed\n");
    assert_eq!(fs::read_to_string(ws2.join("a.txt")).unwrap(), "second\n");

    let tree1 = f
        .store
        .workspace_tree(&f.pid, &WorkspaceTreeOptions::default())
        .unwrap();
    let tree2 = f
        .store
        .workspace_tree(&pid2, &WorkspaceTreeOptions::default())
        .unwrap();
    assert!(tree1.files.iter().any(|e| e.path == "a.txt"));
    assert!(tree2.files.iter().any(|e| e.path == "a.txt"));

    let grep1 = f
        .store
        .workspace_grep(
            &f.pid,
            &WorkspaceGrepOptions {
                pattern: "changed".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let grep2 = f
        .store
        .workspace_grep(
            &pid2,
            &WorkspaceGrepOptions {
                pattern: "changed".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(grep1.matches.len(), 1);
    assert!(grep2.matches.is_empty());

    let conn = Connection::open(&f.paths.db_path).unwrap();
    let n1: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM workspace_ops WHERE project_id = ?1",
            [&f.pid],
            |r| r.get(0),
        )
        .unwrap();
    let n2: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM workspace_ops WHERE project_id = ?1",
            [&pid2],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n1, 1);
    assert_eq!(n2, 0);

    let missing = f
        .store
        .workspace_tree("p_missing", &WorkspaceTreeOptions::default())
        .unwrap_err();
    assert!(matches!(missing, CortexError::NotFound(_)), "{missing}");
}

/// Apply one op, then roll back and require a truthful, complete restore.
fn apply_then_roll_back(f: &Fixture, op: WorkspaceOp) {
    let rep = f.store.workspace_apply(&f.pid, &[op], false, None).unwrap();
    let out = f
        .store
        .rollback_checkpoint(&f.pid, rep.checkpoint_id.as_deref().unwrap(), true)
        .unwrap();
    assert_eq!(out.status, RollbackStatus::Complete, "{out:?}");
}

#[test]
fn rollback_restores_gitignored_files_changed_by_apply() {
    let f = fixture();
    fs::write(f.ws.join(".gitignore"), ".env*\nbuild/\n").unwrap();
    let env = f.ws.join(".env");
    let secret = "API_KEY=local-only\n";
    for op in [
        delete_op(".env"),
        replace_op(".env", "local-only", "changed"),
        rename_op(".env", ".env.bak"),
    ] {
        fs::write(&env, secret).unwrap();
        apply_then_roll_back(&f, op);
        assert_eq!(fs::read_to_string(&env).unwrap(), secret);
        assert!(!f.ws.join(".env.bak").exists());
    }
    apply_then_roll_back(&f, create_op("build/out.txt", "generated"));
    assert!(!f.ws.join("build/out.txt").exists());
}

#[test]
fn rollback_restores_large_files_changed_by_apply_and_unbackupable_files_are_refused() {
    let f = fixture();
    let big = f.ws.join("big.bin");
    let content = vec![7u8; 4 * 1024 * 1024];
    for op in [delete_op("big.bin"), rename_op("big.bin", "moved.bin")] {
        fs::write(&big, &content).unwrap();
        apply_then_roll_back(&f, op);
        assert!(fs::read(&big).unwrap() == content);
        assert!(!f.ws.join("moved.bin").exists());
    }
    let huge = cortex_core::checkpoint::MAX_TOUCHED_FILE_BYTES + 1;
    fs::File::create(&big).unwrap().set_len(huge).unwrap();
    let err = f
        .store
        .workspace_apply(&f.pid, &[delete_op("big.bin")], false, None)
        .unwrap_err();
    assert!(err.to_string().contains("too large to back up"), "{err}");
    assert_eq!(fs::metadata(&big).unwrap().len(), huge);
}

#[test]
fn apply_refuses_version_control_internals() {
    let f = fixture();
    fs::create_dir_all(f.ws.join(".git/hooks")).unwrap();
    let config = "[core]\n\tbare = false\n";
    fs::write(f.ws.join(".git/config"), config).unwrap();
    fs::write(f.ws.join("a.txt"), "a").unwrap();
    for op in [
        replace_op(".git/config", "bare = false", "fsmonitor = evil"),
        create_op(".git/hooks/pre-commit", "#!/bin/sh\n"),
        create_op("vendor/lib/.GIT/config", "x"),
        create_op("GIT~1/config", "x"),
        create_op(".git", "gitdir: elsewhere"),
        rename_op("a.txt", ".git/hooks/post-checkout"),
        delete_op(".git/config"),
    ] {
        for preview in [true, false] {
            let err = f
                .store
                .workspace_apply(&f.pid, std::slice::from_ref(&op), preview, None)
                .unwrap_err();
            assert!(
                matches!(err, CortexError::Security(_)),
                "{}: {err}",
                op.path
            );
        }
    }
    assert_eq!(
        fs::read_to_string(f.ws.join(".git/config")).unwrap(),
        config
    );
    // Ordinary files whose names merely start the same way still work.
    f.store
        .workspace_apply(
            &f.pid,
            &[
                create_op(".gitignore", "x\n"),
                create_op(".github/a.yml", "a: 1\n"),
            ],
            false,
            None,
        )
        .unwrap();
}

#[test]
fn agent_config_needs_a_preview_token_and_a_wrong_token_is_always_refused() {
    let f = fixture();
    let ops = [create_op(".claude/settings.json", "{}")];
    let err = f
        .store
        .workspace_apply(&f.pid, &ops, false, None)
        .unwrap_err();
    assert!(err.to_string().contains("requires a preview token"));
    let token = f
        .store
        .workspace_apply(&f.pid, &ops, true, None)
        .unwrap()
        .preview_token;
    f.store
        .workspace_apply(&f.pid, &ops, false, token.as_deref())
        .unwrap();

    // policy.require_preview is off here.
    let plain = [create_op("plain.txt", "x")];
    let err = f
        .store
        .workspace_apply(&f.pid, &plain, false, token.as_deref())
        .unwrap_err();
    assert!(err.to_string().contains("preview token mismatch"), "{err}");
    assert!(!f.ws.join("plain.txt").exists());
}

#[test]
fn rollback_to_an_older_checkpoint_undoes_later_edits_of_ignored_files() {
    let f = fixture();
    fs::write(f.ws.join(".gitignore"), ".env*\nbuild/\n").unwrap();
    fs::write(f.ws.join(".env"), "A=1\n").unwrap();
    let older = f
        .store
        .create_checkpoint(&f.pid, Some("before"), "manual")
        .unwrap();
    for op in [
        replace_op(".env", "A=1", "A=2"),
        replace_op(".env", "A=2", "A=3"),
        create_op("build/out.txt", "generated"),
    ] {
        f.store.workspace_apply(&f.pid, &[op], false, None).unwrap();
    }
    let preview = f.store.preview_rollback(&f.pid, &older.id).unwrap();
    assert!(preview.would_restore.contains(&".env".to_string()));
    assert!(preview.would_remove.contains(&"build/out.txt".to_string()));
    let out = f
        .store
        .rollback_checkpoint(&f.pid, &older.id, true)
        .unwrap();
    assert_eq!(out.status, RollbackStatus::Complete, "{out:?}");
    assert_eq!(fs::read_to_string(f.ws.join(".env")).unwrap(), "A=1\n");
    assert!(!f.ws.join("build/out.txt").exists());
}

#[test]
fn rollback_of_a_truncated_snapshot_still_removes_files_cortex_created() {
    let f = fixture();
    let rep = f
        .store
        .workspace_apply(&f.pid, &[create_op("made.txt", "x")], false, None)
        .unwrap();
    let id = rep.checkpoint_id.unwrap();
    // What a workspace over the file-count limit records.
    f.store
        .conn()
        .execute(
            "UPDATE checkpoints SET meta = json_set(meta, '$.truncated', json('true')) WHERE id = ?1",
            [&id],
        )
        .unwrap();
    let out = f.store.rollback_checkpoint(&f.pid, &id, true).unwrap();
    assert!(!f.ws.join("made.txt").exists(), "{out:?}");
    assert_ne!(out.status, RollbackStatus::Complete, "{out:?}");
}
