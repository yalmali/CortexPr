use std::fs;
use std::path::PathBuf;

use cortex_core::config::CorePaths;
use cortex_core::model::RememberInput;
use cortex_core::store::Store;
use rusqlite::Connection;

#[test]
fn v13_rolling_archive_survives_migration_and_rebase() {
    use cortex_core::rolling::{RollChunkInput, RollExpandOptions};

    let dir = tempfile::tempdir().unwrap();
    let paths = CorePaths::new(dir.path().join("data"));
    let workspace = dir.path().join("work");
    fs::create_dir(&workspace).unwrap();
    let store = Store::open(&paths).unwrap();
    store.set_setting_str("rolling.enabled", "true").unwrap();
    let project = store.ensure_project_at(&workspace).unwrap().id;
    for text in ["first archived task", "second archived task"] {
        store
            .roll_append(
                &project,
                "legacy",
                &[RollChunkInput {
                    kind: None,
                    text: format!("{text} {}", "more captured detail ".repeat(20)),
                }],
            )
            .unwrap();
        store
            .roll_compact(&project, "legacy", Some(text), None, &[])
            .unwrap();
    }
    let legacy = store.roll_render(&project, "legacy").unwrap().text;
    store
        .conn()
        .execute_batch("DROP TABLE roll_retired_ranges; PRAGMA user_version = 13;")
        .unwrap();
    drop(store);

    let store = Store::open(&paths).unwrap();
    assert_eq!(store.roll_render(&project, "legacy").unwrap().text, legacy);
    let generation = store
        .roll_render_with_budget(&project, "legacy", Some(1000))
        .unwrap()
        .archive_generation
        .unwrap();
    let options = RollExpandOptions {
        generation: Some(&generation),
        ..Default::default()
    };
    let before = store
        .roll_expand_with(&project, "legacy", Some(1), &options)
        .unwrap();
    store
        .roll_rebase(&project, "legacy", Some("tasks"))
        .unwrap();
    let after = store
        .roll_expand_with(&project, "legacy", Some(1), &options)
        .unwrap();
    assert_eq!(before.chunks[0].text, after.chunks[0].text);
    assert_eq!(before.chunks[0].seq, after.chunks[0].seq);
    assert_eq!(after.chunks.len(), 1);
}

#[test]
fn v14_database_upgrades_to_v15_with_content_pins_and_workspace_ops() {
    let dir = tempfile::tempdir().unwrap();
    let paths = CorePaths::new(dir.path().join("data"));
    let workspace = dir.path().join("work");
    fs::create_dir(&workspace).unwrap();
    let store = Store::open(&paths).unwrap();
    let project = store.ensure_project_at(&workspace).unwrap().id;
    // Simulate a schema v14 database: no workspace_ops table, and review_items
    // / edges missing the v15 pin columns.
    store
        .conn()
        .execute_batch(
            "DROP TABLE workspace_ops;
             DROP TABLE review_items;
             CREATE TABLE review_items (
                 node_id TEXT PRIMARY KEY REFERENCES nodes(id) ON DELETE CASCADE,
                 project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                 state TEXT NOT NULL CHECK(state IN ('pending', 'approved', 'rejected')),
                 reason TEXT NOT NULL DEFAULT '',
                 evidence_kind TEXT NOT NULL DEFAULT '',
                 evidence_ref TEXT NOT NULL DEFAULT '',
                 created_at INTEGER NOT NULL,
                 reviewed_at INTEGER
             );
             CREATE INDEX IF NOT EXISTS idx_review_items_project_state
                 ON review_items(project_id, state);
             DROP TABLE edges;
             CREATE TABLE edges (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                 from_id TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
                 to_id TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
                 relation TEXT NOT NULL,
                 weight REAL NOT NULL DEFAULT 1.0,
                 note TEXT,
                 created_at INTEGER NOT NULL,
                 UNIQUE(from_id, to_id, relation)
             );
             PRAGMA user_version = 14;",
        )
        .unwrap();
    assert!(!table_has_column(
        store.conn(),
        "review_items",
        "content_hash"
    ));
    assert!(!table_has_column(store.conn(), "edges", "pinned_hash"));
    drop(store);

    let store = Store::open(&paths).expect("v14 database must migrate cleanly");
    let user_version: i64 = store
        .conn()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(user_version, 16);
    assert!(table_has_column(
        store.conn(),
        "review_items",
        "content_hash"
    ));
    assert!(table_has_column(store.conn(), "edges", "pinned_hash"));
    let workspace_ops_table: i64 = store
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'workspace_ops'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(workspace_ops_table, 1);
    let workspace_ops_index: i64 = store
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_workspace_ops_project'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(workspace_ops_index, 1);
    store
        .conn()
        .execute(
            "INSERT INTO workspace_ops(id, project_id, path, action, created_at)
             VALUES ('wop_1', ?1, 'src/lib.rs', 'create', 1)",
            [&project],
        )
        .unwrap();

    // A brand-new database starts directly at schema v16.
    let fresh_dir = tempfile::tempdir().unwrap();
    let fresh = Store::open(&CorePaths::new(fresh_dir.path().join("data"))).unwrap();
    let fresh_version: i64 = fresh
        .conn()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(fresh_version, 16);
    assert!(table_has_column(
        fresh.conn(),
        "review_items",
        "content_hash"
    ));
    assert!(table_has_column(fresh.conn(), "edges", "pinned_hash"));
    let fresh_ops: i64 = fresh
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'workspace_ops'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fresh_ops, 1);
}

#[test]
fn v15_database_upgrades_to_v16_with_trigram_backfill() {
    let dir = tempfile::tempdir().unwrap();
    let paths = CorePaths::new(dir.path().join("data"));
    let workspace = dir.path().join("work");
    fs::create_dir(&workspace).unwrap();
    {
        let store = Store::open(&paths).unwrap();
        let project = store.ensure_project_at(&workspace).unwrap().id;
        store
            .remember(
                &project,
                RememberInput {
                    kind: Some("fact".into()),
                    title: "WAL busy_timeout".into(),
                    content: "SQLite WAL never busy_timout the checkpoint".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        // Simulate a schema v15 database: no trigram table, old user_version.
        store
            .conn()
            .execute_batch("DROP TABLE node_fts_tri; PRAGMA user_version = 15;")
            .unwrap();
    }
    let store = Store::open(&paths).expect("v15 database must migrate cleanly");
    let user_version: i64 = store
        .conn()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(user_version, 16);
    let tri_rows: i64 = store
        .conn()
        .query_row("SELECT COUNT(*) FROM node_fts_tri", [], |r| r.get(0))
        .unwrap();
    assert_eq!(tri_rows, 1, "trigram index must be backfilled on migration");
    let pid = store.list_projects().unwrap()[0].id.clone();
    let hits = store.trigram_candidates(&pid, "busy_timout", 5).unwrap();
    assert_eq!(hits.len(), 1, "backfilled trigram must match typo");
}

fn fixture_sql(version: &str) -> String {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/db/{version}.sql"));
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn table_has_column(conn: &Connection, table: &str, col: &str) -> bool {
    conn.query_row(
        &format!("SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name = ?1"),
        [col],
        |r| r.get::<_, i64>(0),
    )
    .unwrap_or(0)
        > 0
}

#[test]
fn golden_v1_v3_v5_v6_v7_databases_migrate_with_backup() {
    for version in ["v1", "v3", "v5", "v6", "v7"] {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        fs::create_dir_all(&data).unwrap();
        {
            let conn = Connection::open(data.join("cortex.db")).unwrap();
            conn.execute_batch(&fixture_sql(version)).unwrap();
            // Seed one active and one terminal-status legacy node so v9 backfill
            // is non-vacuous on every golden fixture.
            conn.execute_batch(
                "INSERT INTO nodes(id, project_id, kind, title, content, status, content_hash, tags, meta, importance, access_count, created_at, updated_at)
                 VALUES
                   ('n_00000000000000a1', 'p_0000000000000001', 'decision', 'Active legacy node', 'active legacy content', 'accepted', 'hash-active', '[]', '{}', 0.5, 0, 1700000000000, 1700000000000),
                   ('n_00000000000000b2', 'p_0000000000000001', 'decision', 'Terminal legacy node', 'superseded legacy content', 'superseded', 'hash-terminal', '[]', '{}', 0.5, 0, 1700000000000, 1700000005000);",
            )
            .unwrap();
        }
        let store = Store::open(&CorePaths::new(&data))
            .unwrap_or_else(|e| panic!("{version} golden DB migration failed: {e}"));
        let user_version: i64 = store
            .conn()
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(user_version, 16, "{version}");
        let integrity: String = store
            .conn()
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(integrity, "ok", "{version}");
        // Seeded project survives every migration.
        let projects = store.list_projects().unwrap();
        assert!(
            projects
                .iter()
                .any(|p| p.id == "p_0000000000000001" && p.name == format!("golden-{version}")),
            "{version}: projects={projects:?}"
        );
        // Pre-migration backup was created before the schema bump.
        let backups = fs::read_dir(data.join("backups")).unwrap();
        let names: Vec<String> = backups
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(
            names.iter().any(|n| n.starts_with("pre-migration-v")),
            "{version}: missing pre-migration backup: {names:?}"
        );
        // v12 diagnostics + v13 review queue tables exist (empty on a fresh migration).
        for table in [
            "diag_counters",
            "diag_meta",
            "review_items",
            "review_events",
            "roll_retired_ranges",
        ] {
            let n: i64 = store
                .conn()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "{version}: missing {table}");
        }
        // v7 attribution columns exist and are empty for legacy rows.
        assert!(table_has_column(store.conn(), "roll_decisions", "actor"));
        assert!(table_has_column(store.conn(), "roll_decisions", "session"));
        assert!(table_has_column(store.conn(), "roll_decisions", "task"));
        // v9 provenance/freshness and bitemporal columns exist and are backfilled.
        for col in ["provenance", "file_fingerprint", "valid_from", "valid_to"] {
            assert!(
                table_has_column(store.conn(), "nodes", col),
                "{version}: missing nodes.{col}"
            );
        }
        let bad_valid_from: i64 = store
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM nodes WHERE valid_from = 0 OR valid_from IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            bad_valid_from, 0,
            "{version}: valid_from must be backfilled"
        );
        let active_window: (i64, Option<i64>) = store
            .conn()
            .query_row(
                "SELECT valid_from, valid_to FROM nodes WHERE id = 'n_00000000000000a1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            active_window,
            (1700000000000, None),
            "{version}: active window"
        );
        let terminal_window: (i64, Option<i64>) = store
            .conn()
            .query_row(
                "SELECT valid_from, valid_to FROM nodes WHERE id = 'n_00000000000000b2'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            terminal_window,
            (1700000000000, Some(1700000005000)),
            "{version}: terminal status must close valid_to at updated_at"
        );
        // Retired legacy node is excluded from retrieval but still readable by id.
        let hits = store
            .hybrid_search("p_0000000000000001", "legacy content", None, 10)
            .unwrap();
        assert!(
            hits.iter().all(|h| h.node.id != "n_00000000000000b2"),
            "{version}: terminal node leaked into search"
        );
        assert!(store.get_node("n_00000000000000b2").unwrap().is_some());
        if version == "v6" {
            let (actor, session, task, text): (String, String, Option<String>, String) = store
                .conn()
                .query_row(
                    "SELECT actor, session, task, text FROM roll_decisions
                     WHERE project_id='p_0000000000000001' AND stream='legacy' AND seq=1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .unwrap();
            assert_eq!(actor, "");
            assert_eq!(session, "");
            assert!(task.is_none());
            assert_eq!(text, "legacy v6 decision");
        }
        // Post-migration writes/FTS still work.
        store
            .remember(
                "p_0000000000000001",
                RememberInput {
                    kind: Some("fact".into()),
                    title: format!("post migration {version}"),
                    content: "Migration keeps writes working.".into(),
                    ..Default::default()
                },
            )
            .unwrap();
    }
}
