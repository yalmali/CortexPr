use std::fs;
use std::path::PathBuf;

use cortex_core::config::CorePaths;
use cortex_core::model::RememberInput;
use cortex_core::store::Store;
use rusqlite::Connection;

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
fn golden_v1_v3_v5_v6_databases_migrate_to_v7_with_backup() {
    for version in ["v1", "v3", "v5", "v6", "v7"] {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        fs::create_dir_all(&data).unwrap();
        {
            let conn = Connection::open(data.join("cortex.db")).unwrap();
            conn.execute_batch(&fixture_sql(version)).unwrap();
        }
        let store = Store::open(&CorePaths::new(&data))
            .unwrap_or_else(|e| panic!("{version} golden DB migration failed: {e}"));
        let user_version: i64 = store
            .conn()
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(user_version, 8, "{version}");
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
        // v7 attribution columns exist and are empty for legacy rows.
        assert!(table_has_column(store.conn(), "roll_decisions", "actor"));
        assert!(table_has_column(store.conn(), "roll_decisions", "session"));
        assert!(table_has_column(store.conn(), "roll_decisions", "task"));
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
