use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::Value;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[cfg(unix)]
use crate::config::restrict_file;
use crate::config::{CorePaths, canonicalize_path, resolve_workspace};
use crate::embed::{
    EMBEDDING_DIM, EMBEDDING_MODEL, cosine_query_blob, decode_vec, embed_text, encode_vec_quantized,
};
use crate::error::{CortexError, Result};
use crate::ids::{full_hash, new_id, short_hash};
use crate::model::{
    Edge, Node, NodeKind, Project, ProjectStats, RememberInput, RememberOutcome, SearchHit,
    SimilarNode, default_confidence, status_is_invalid, validate_relation, validate_status,
};
use crate::redact::redact_secrets;
use crate::util::{collapse_ws, estimate_tokens, now_ms, short_title, truncate_chars};

pub const MAX_TITLE_CHARS: usize = 300;
pub const MAX_CONTENT_CHARS: usize = 32_000;
pub const MAX_SUMMARY_CHARS: usize = 1_000;
pub const MAX_QUERY_CHARS: usize = 800;
pub const MAX_SEARCH_LIMIT: usize = 25;
const SEMANTIC_EDGE_THRESHOLD: f32 = 0.34;
/// Minimum cosine for a semantic-only candidate (no lexical FTS hit) to enter
/// search results or a context pack. Signed feature-hash embeddings produce a
/// noise tail on unrelated short texts (measured <=0.16 on frozen fixtures,
/// with genuine morphological matches >=0.30), so semantic-only hits must
/// clear a noise floor instead of being admitted at the first positive value.
pub(crate) const SEMANTIC_ONLY_MIN: f32 = 0.25;
/// Relative BM25 floor for OR-ed FTS queries: a candidate matching only one
/// common word (e.g. "shared") must not ride into results/packs alongside a
/// strong multi-term match. Measured frozen fixtures: genuine related matches
/// are >=28% of the best BM25 magnitude, weak common-word leaks are 7–11%.
const LEXICAL_BM25_RELATIVE_FLOOR: f64 = 0.25;
/// In tiny corpora FTS5 BM25 IDF collapses to ~0 for terms present in most
/// documents (numerical degeneracy, not weak evidence). Skip relative pruning
/// when even the second-best match is below this magnitude so literal token
/// matches in small projects still surface.
const LEXICAL_BM25_DEGENERATE_BELOW: f64 = 1e-3;
const SEMANTIC_MAX_EDGES: usize = 6;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS projects (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    root_path TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS nodes (
    id TEXT PRIMARY KEY,
    seq INTEGER,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    title TEXT NOT NULL,
    content TEXT NOT NULL,
    summary TEXT,
    status TEXT NOT NULL,
    confidence REAL,
    source_url TEXT,
    file_path TEXT,
    content_hash TEXT NOT NULL,
    tags TEXT NOT NULL DEFAULT '[]',
    meta TEXT NOT NULL DEFAULT '{}',
    importance REAL NOT NULL DEFAULT 0.5,
    access_count INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    provenance TEXT,
    file_fingerprint TEXT,
    valid_from INTEGER NOT NULL DEFAULT 0,
    valid_to INTEGER
);
CREATE INDEX IF NOT EXISTS idx_nodes_project_kind ON nodes(project_id, kind);
CREATE INDEX IF NOT EXISTS idx_nodes_hash ON nodes(project_id, content_hash);
CREATE INDEX IF NOT EXISTS idx_nodes_file ON nodes(project_id, file_path);
CREATE VIRTUAL TABLE IF NOT EXISTS node_fts USING fts5(
    title, content, summary, content='', contentless_delete=1, tokenize='unicode61 remove_diacritics 2'
);
CREATE VIRTUAL TABLE IF NOT EXISTS node_fts_tri USING fts5(
    title, content, summary, content='', contentless_delete=1, tokenize='trigram'
);
CREATE TABLE IF NOT EXISTS checkpoint_skipped_files (
    checkpoint_id TEXT NOT NULL REFERENCES checkpoints(id) ON DELETE CASCADE,
    rel_path TEXT NOT NULL,
    PRIMARY KEY(checkpoint_id, rel_path)
);
CREATE TABLE IF NOT EXISTS embeddings (
    node_id TEXT PRIMARY KEY REFERENCES nodes(id) ON DELETE CASCADE,
    model TEXT NOT NULL,
    dim INTEGER NOT NULL,
    vector BLOB NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS edges (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    from_id TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    to_id TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    relation TEXT NOT NULL,
    weight REAL NOT NULL DEFAULT 1.0,
    note TEXT,
    created_at INTEGER NOT NULL,
    pinned_hash TEXT,
    UNIQUE(from_id, to_id, relation)
);
CREATE INDEX IF NOT EXISTS idx_edges_from ON edges(from_id);
CREATE INDEX IF NOT EXISTS idx_edges_to ON edges(to_id);
CREATE INDEX IF NOT EXISTS idx_edges_project ON edges(project_id);
CREATE TABLE IF NOT EXISTS checkpoints (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    label TEXT NOT NULL,
    kind TEXT NOT NULL DEFAULT 'manual',
    created_at INTEGER NOT NULL,
    file_count INTEGER NOT NULL,
    byte_count INTEGER NOT NULL,
    meta TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS checkpoint_files (
    checkpoint_id TEXT NOT NULL REFERENCES checkpoints(id) ON DELETE CASCADE,
    rel_path TEXT NOT NULL,
    blob_hash TEXT NOT NULL,
    size INTEGER NOT NULL,
    mode INTEGER,
    PRIMARY KEY(checkpoint_id, rel_path)
);
CREATE TABLE IF NOT EXISTS verifications (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    checkpoint_id TEXT,
    name TEXT NOT NULL,
    command TEXT,
    result TEXT NOT NULL CHECK(result IN ('pass','fail','error')),
    notes TEXT,
    auto_reverted INTEGER NOT NULL DEFAULT 0,
    rollback_summary TEXT,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS context_packs (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    task TEXT NOT NULL,
    budget_tokens INTEGER NOT NULL,
    tokens_est INTEGER NOT NULL,
    naive_tokens_est INTEGER NOT NULL,
    items_count INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS pack_items (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    pack_id TEXT NOT NULL REFERENCES context_packs(id) ON DELETE CASCADE,
    node_id TEXT,
    section TEXT NOT NULL,
    tokens_est INTEGER NOT NULL,
    score REAL NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_pack_items_pack ON pack_items(pack_id);
CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS savings_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT,
    category TEXT NOT NULL,
    label TEXT NOT NULL DEFAULT 'estimated',
    counterfactual TEXT NOT NULL DEFAULT '',
    baseline_tokens INTEGER NOT NULL DEFAULT 0,
    used_tokens INTEGER NOT NULL DEFAULT 0,
    saved_tokens INTEGER NOT NULL DEFAULT 0,
    overhead_tokens INTEGER NOT NULL DEFAULT 0,
    net_saved_tokens INTEGER NOT NULL DEFAULT 0,
    value_delivered INTEGER NOT NULL DEFAULT 1,
    detail TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_savings_project ON savings_events(project_id, created_at);
CREATE TABLE IF NOT EXISTS extension_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    extension_id TEXT NOT NULL,
    action TEXT NOT NULL,
    outcome TEXT NOT NULL,
    detail TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_extension_events ON extension_events(extension_id, created_at);
CREATE TABLE IF NOT EXISTS extensions (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    kind TEXT NOT NULL DEFAULT 'mcp',
    source_url TEXT NOT NULL DEFAULT '',
    binary TEXT NOT NULL DEFAULT '',
    install_hint TEXT NOT NULL DEFAULT '',
    builtin INTEGER NOT NULL DEFAULT 0,
    mcp_entry TEXT NOT NULL DEFAULT '',
    enabled INTEGER NOT NULL DEFAULT 1,
    installed INTEGER NOT NULL DEFAULT 0,
    integrated INTEGER NOT NULL DEFAULT 0,
    owned INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'not_installed',
    detail TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS skills (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    category_path TEXT NOT NULL,
    tags TEXT NOT NULL DEFAULT '',
    source_path TEXT NOT NULL UNIQUE,
    source_kind TEXT NOT NULL DEFAULT 'host',
    scope TEXT NOT NULL DEFAULT 'global',
    managed INTEGER NOT NULL DEFAULT 0,
    enabled INTEGER NOT NULL DEFAULT 1,
    category_manual INTEGER NOT NULL DEFAULT 0,
    content_hash TEXT NOT NULL,
    body_chars INTEGER NOT NULL DEFAULT 0,
    body_tokens INTEGER NOT NULL DEFAULT 0,
    origin_path TEXT,
    use_count INTEGER NOT NULL DEFAULT 0,
    last_used_at INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    embedding BLOB,
    embedding_model TEXT,
    source_mtime INTEGER NOT NULL DEFAULT 0,
    source_size INTEGER NOT NULL DEFAULT 0,
    source_ctime INTEGER NOT NULL DEFAULT 0,
    source_ino INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_skills_category ON skills(category_path);
CREATE TABLE IF NOT EXISTS skill_route_terms (
    skill_id TEXT PRIMARY KEY REFERENCES skills(id) ON DELETE CASCADE,
    content_hash TEXT NOT NULL,
    terms TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS skill_learned_terms (
    skill_name TEXT PRIMARY KEY,
    terms TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS roll_streams (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    stream TEXT NOT NULL,
    nonce TEXT NOT NULL DEFAULT '',
    next_chunk_seq INTEGER NOT NULL DEFAULT 1,
    next_block_seq INTEGER NOT NULL DEFAULT 1,
    next_decision_seq INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY(project_id, stream)
);
CREATE TABLE IF NOT EXISTS roll_chunks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL,
    stream TEXT NOT NULL,
    seq INTEGER NOT NULL,
    kind TEXT NOT NULL DEFAULT 'text',
    text TEXT NOT NULL,
    tokens INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    UNIQUE(project_id, stream, seq),
    FOREIGN KEY(project_id, stream) REFERENCES roll_streams(project_id, stream) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS roll_blocks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL,
    stream TEXT NOT NULL,
    seq INTEGER NOT NULL,
    prev_hash TEXT NOT NULL DEFAULT '',
    hash TEXT NOT NULL,
    text TEXT NOT NULL,
    tokens INTEGER NOT NULL,
    covers_from INTEGER NOT NULL,
    covers_to INTEGER NOT NULL,
    source_tokens INTEGER NOT NULL DEFAULT 0,
    mode TEXT NOT NULL DEFAULT 'extractive',
    created_at INTEGER NOT NULL,
    UNIQUE(project_id, stream, seq),
    FOREIGN KEY(project_id, stream) REFERENCES roll_streams(project_id, stream) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS roll_archive (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    stream TEXT NOT NULL,
    chunk_seq INTEGER NOT NULL,
    kind TEXT NOT NULL DEFAULT 'text',
    text TEXT NOT NULL,
    tokens INTEGER NOT NULL,
    archived_at INTEGER NOT NULL,
    PRIMARY KEY(project_id, stream, chunk_seq)
);
CREATE TABLE IF NOT EXISTS roll_retired_ranges (
    project_id TEXT NOT NULL,
    stream TEXT NOT NULL,
    seq INTEGER NOT NULL,
    covers_from INTEGER NOT NULL,
    covers_to INTEGER NOT NULL,
    PRIMARY KEY(project_id, stream, seq),
    FOREIGN KEY(project_id, stream) REFERENCES roll_streams(project_id, stream) ON DELETE CASCADE
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS roll_decisions (
    project_id TEXT NOT NULL,
    stream TEXT NOT NULL,
    seq INTEGER NOT NULL,
    key TEXT,
    text TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'active' CHECK(status IN ('active','superseded')),
    supersedes TEXT NOT NULL DEFAULT '[]',
    superseded_by INTEGER,
    actor TEXT NOT NULL DEFAULT '',
    session TEXT NOT NULL DEFAULT '',
    task TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY(project_id, stream, seq),
    FOREIGN KEY(project_id, stream) REFERENCES roll_streams(project_id, stream) ON DELETE CASCADE
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_roll_decisions_active_key
    ON roll_decisions(project_id, stream, key)
    WHERE status = 'active' AND key IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_skills_name ON skills(name);
CREATE TABLE IF NOT EXISTS code_files (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    lang TEXT NOT NULL,
    size INTEGER NOT NULL,
    lines INTEGER NOT NULL,
    tokens INTEGER NOT NULL,
    sha TEXT NOT NULL,
    mtime INTEGER NOT NULL,
    indexed_at INTEGER NOT NULL,
    symbols_count INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(project_id, path)
);
CREATE TABLE IF NOT EXISTS code_symbols (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL,
    file_path TEXT NOT NULL,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    parent TEXT,
    start_line INTEGER NOT NULL,
    end_line INTEGER NOT NULL,
    start_col INTEGER NOT NULL,
    end_col INTEGER NOT NULL,
    signature TEXT NOT NULL,
    preview TEXT NOT NULL DEFAULT '',
    snippet_hash TEXT NOT NULL,
    tokens INTEGER NOT NULL,
    FOREIGN KEY(project_id, file_path) REFERENCES code_files(project_id, path) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_code_symbols_file ON code_symbols(project_id, file_path);
CREATE INDEX IF NOT EXISTS idx_code_symbols_name ON code_symbols(project_id, name);
CREATE VIRTUAL TABLE IF NOT EXISTS code_fts USING fts5(
    symbol_id UNINDEXED, name, signature, preview, file_path,
    tokenize='unicode61 remove_diacritics 2'
);
CREATE TRIGGER IF NOT EXISTS code_symbols_fts_delete AFTER DELETE ON code_symbols BEGIN
    DELETE FROM code_fts WHERE rowid = old.rowid;
END;
CREATE TABLE IF NOT EXISTS code_edges (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    file_path TEXT NOT NULL,
    from_symbol TEXT NOT NULL DEFAULT '',
    to_name TEXT NOT NULL,
    to_symbol TEXT,
    relation TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY(project_id, file_path, from_symbol, to_name, relation)
);
CREATE INDEX IF NOT EXISTS idx_code_edges_target ON code_edges(project_id, to_name);
-- v12: local, content-free product diagnostics (aggregated daily counters).
CREATE TABLE IF NOT EXISTS diag_counters (
    day TEXT NOT NULL,
    surface TEXT NOT NULL,
    name TEXT NOT NULL,
    action TEXT NOT NULL DEFAULT '',
    outcome TEXT NOT NULL,
    error_kind TEXT NOT NULL DEFAULT '',
    count INTEGER NOT NULL DEFAULT 0,
    total_ms INTEGER NOT NULL DEFAULT 0,
    max_ms INTEGER NOT NULL DEFAULT 0,
    lt10 INTEGER NOT NULL DEFAULT 0,
    lt50 INTEGER NOT NULL DEFAULT 0,
    lt250 INTEGER NOT NULL DEFAULT 0,
    lt1000 INTEGER NOT NULL DEFAULT 0,
    lt5000 INTEGER NOT NULL DEFAULT 0,
    ge5000 INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (day, surface, name, action, outcome, error_kind)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS diag_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
-- v13: capture != belief review queue. No row for a node means approved.
CREATE TABLE IF NOT EXISTS review_items (
    node_id TEXT PRIMARY KEY REFERENCES nodes(id) ON DELETE CASCADE,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    state TEXT NOT NULL CHECK(state IN ('pending', 'approved', 'rejected')),
    reason TEXT NOT NULL DEFAULT '',
    evidence_kind TEXT NOT NULL DEFAULT '',
    evidence_ref TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    reviewed_at INTEGER,
    content_hash TEXT
);
CREATE INDEX IF NOT EXISTS idx_review_items_project_state ON review_items(project_id, state);
-- v15: content digest pins (review_items.content_hash, edges.pinned_hash) and
-- planned workspace operation audit log (no content columns).
CREATE TABLE IF NOT EXISTS workspace_ops (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    checkpoint_id TEXT,
    path TEXT NOT NULL,
    action TEXT NOT NULL CHECK(action IN ('create','replace','rename','delete')),
    old_path TEXT,
    sha_before TEXT,
    sha_after TEXT,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_workspace_ops_project ON workspace_ops(project_id, created_at);
CREATE TABLE IF NOT EXISTS review_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    node_id TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    project_id TEXT NOT NULL,
    decision TEXT NOT NULL CHECK(decision IN ('captured', 'approved', 'rejected')),
    reason TEXT NOT NULL DEFAULT '',
    evidence_kind TEXT NOT NULL DEFAULT '',
    evidence_ref TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_review_events_node ON review_events(node_id, created_at);
"#;

pub(crate) fn is_busy_db_error(e: &rusqlite::Error) -> bool {
    matches!(
        e,
        rusqlite::Error::SqliteFailure(ae, _)
            if matches!(
                ae.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            )
    )
}

fn sleep_db_backoff(attempt: u32) {
    std::thread::sleep(Duration::from_millis(15 + (attempt.min(20) as u64) * 10));
}

fn table_has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
    for name in rows {
        if name? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

pub struct Store {
    pub(crate) conn: Connection,
    pub(crate) paths: CorePaths,
    /// Per-process throttle for implicit code re-indexing (path -> last scan).
    pub(crate) auto_refresh: Mutex<HashMap<String, Instant>>,
    /// Set while a linked git worktree uses the memory of its main checkout:
    /// (main project id, worktree root that its file paths resolve against).
    memory_root: std::cell::RefCell<Option<(String, String)>>,
}

/// Marks a memory whose text or status a person changed by hand.
const HUMAN_EDITED: &str = "human_edited";
const ROLL_ADOPTED_MARKER: &str = "__cortex.roll_decisions_adopted";

impl Store {
    /// Open (or create) the database under `paths`, applying pragmas + schema.
    pub fn open(paths: &CorePaths) -> Result<Self> {
        paths.ensure_dirs()?;
        // Refuse symlinked database / WAL / SHM files inside the data dir.
        for name in ["cortex.db", "cortex.db-wal", "cortex.db-shm"] {
            let p = paths.root.join(name);
            if let Ok(meta) = std::fs::symlink_metadata(&p)
                && meta.file_type().is_symlink()
            {
                return Err(CortexError::security(format!(
                    "refusing to open symlinked database file: {}",
                    p.display()
                )));
            }
        }
        let conn = Connection::open(&paths.db_path)?;
        conn.busy_timeout(Duration::from_millis(5_000))?;
        // Concurrent first-open (desktop GUI + agent MCP process) can race on
        // journal_mode/pragma setup; retry those transient busy/locked errors.
        let pragma_sql = "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -4000;
             PRAGMA journal_size_limit = 67108864;";
        let mut pragma_ok = false;
        let mut last_err: Option<rusqlite::Error> = None;
        for attempt in 0..40u32 {
            match conn.execute_batch(pragma_sql) {
                Ok(()) => {
                    pragma_ok = true;
                    break;
                }
                Err(e) if is_busy_db_error(&e) => {
                    last_err = Some(e);
                    sleep_db_backoff(attempt);
                }
                Err(e) => return Err(e.into()),
            }
        }
        if !pragma_ok {
            return Err(last_err.map(CortexError::from).unwrap_or_else(|| {
                CortexError::Config("could not configure SQLite pragmas".into())
            }));
        }
        let store = Self {
            conn,
            paths: paths.clone(),
            auto_refresh: Mutex::new(HashMap::new()),
            memory_root: Default::default(),
        };
        store.migrate()?;
        store.run_internal_maintenance()?;
        // Until the copy works the pack keeps showing the register itself.
        let _ = store.adopt_roll_decisions();
        #[cfg(unix)]
        {
            for name in ["cortex.db", "cortex.db-wal", "cortex.db-shm"] {
                let p = paths.root.join(name);
                if p.exists() {
                    let _ = restrict_file(&p);
                }
            }
        }
        Ok(store)
    }

    pub fn paths(&self) -> &CorePaths {
        &self.paths
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    fn read_user_version(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .optional()?
            .unwrap_or(0))
    }

    fn migrate(&self) -> Result<()> {
        const SCHEMA_VERSION: i64 = 16;
        let initial = self.read_user_version()?;
        if initial > SCHEMA_VERSION {
            return Err(CortexError::Config(format!(
                "database schema version {initial} is newer than this Cortex build supports ({SCHEMA_VERSION}); upgrade Cortex"
            )));
        }
        // Fast path: already current. No write lock / schema batch on every open.
        if initial == SCHEMA_VERSION {
            return Ok(());
        }
        // Best-effort consistent pre-migration backup for existing databases.
        if initial > 0 && initial < SCHEMA_VERSION {
            let backups = self.paths.root.join("backups");
            if std::fs::create_dir_all(&backups).is_ok()
                && let Ok(backups) = canonicalize_path(&backups)
            {
                let dest = backups.join(format!("pre-migration-v{}-{}.db", initial, now_ms()));
                if let Ok((_directory, staged, verified)) = self.stage_database_backup(&backups) {
                    let version =
                        verified.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0));
                    drop(verified);
                    if version.is_ok_and(|version| version == initial) {
                        let _ = staged.persist_noclobber(&dest);
                    }
                }
            }
        }
        // Serialize migrations across processes with BEGIN IMMEDIATE + retry.
        let mut acquired = false;
        for attempt in 0..60u32 {
            match self.conn.execute_batch("BEGIN IMMEDIATE;") {
                Ok(()) => {
                    acquired = true;
                    break;
                }
                Err(e) if is_busy_db_error(&e) => sleep_db_backoff(attempt),
                Err(e) => return Err(e.into()),
            }
        }
        if !acquired {
            return Err(CortexError::Config(
                "timed out waiting for the database migration lock; another Cortex process may be upgrading it"
                    .into(),
            ));
        }
        let result = self.migrate_locked();
        match result {
            Ok(old_version) => {
                if let Err(e) = self.conn.execute_batch("COMMIT;") {
                    let _ = self.conn.execute_batch("ROLLBACK;");
                    return Err(e.into());
                }
                if old_version > 0 && old_version < 3 {
                    // VACUUM cannot run inside a transaction; best-effort after commit.
                    let _ = self
                        .conn
                        .execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);");
                }
                Ok(())
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK;");
                Err(e)
            }
        }
    }

    /// Runs inside an open IMMEDIATE transaction; returns the pre-migration version.
    fn migrate_locked(&self) -> Result<i64> {
        const SCHEMA_VERSION: i64 = 16;
        let version = self.read_user_version()?;
        if version > SCHEMA_VERSION {
            return Err(CortexError::Config(format!(
                "database schema version {version} is newer than this Cortex build supports ({SCHEMA_VERSION}); upgrade Cortex"
            )));
        }
        if version == SCHEMA_VERSION {
            return Ok(version);
        }
        // All statements are CREATE ... IF NOT EXISTS, safe on existing DBs.
        self.conn.execute_batch(SCHEMA)?;
        if version < 2 {
            let has_mode = table_has_column(&self.conn, "checkpoint_files", "mode")?;
            if !has_mode {
                self.conn
                    .execute_batch("ALTER TABLE checkpoint_files ADD COLUMN mode INTEGER;")?;
            }
        }
        // Phase 3: one-time requantization of legacy f32 embeddings.
        // Already inside the migration transaction, so do not open a nested one.
        if version > 0 && version < 3 {
            self.requantize_embeddings_rows()?;
        }
        // Dev builds of the unreleased v3 schema may predate `owned`.
        if !table_has_column(&self.conn, "extensions", "owned")? {
            self.conn.execute_batch(
                "ALTER TABLE extensions ADD COLUMN owned INTEGER NOT NULL DEFAULT 0;",
            )?;
        }
        // v4/v5 skill cache columns.
        for (col, ddl) in [
            ("embedding", "ALTER TABLE skills ADD COLUMN embedding BLOB;"),
            (
                "embedding_model",
                "ALTER TABLE skills ADD COLUMN embedding_model TEXT;",
            ),
            (
                "source_mtime",
                "ALTER TABLE skills ADD COLUMN source_mtime INTEGER NOT NULL DEFAULT 0;",
            ),
            (
                "source_size",
                "ALTER TABLE skills ADD COLUMN source_size INTEGER NOT NULL DEFAULT 0;",
            ),
            (
                "source_ctime",
                "ALTER TABLE skills ADD COLUMN source_ctime INTEGER NOT NULL DEFAULT 0;",
            ),
            (
                "source_ino",
                "ALTER TABLE skills ADD COLUMN source_ino INTEGER NOT NULL DEFAULT 0;",
            ),
        ] {
            if !table_has_column(&self.conn, "skills", col)? {
                self.conn.execute_batch(ddl)?;
            }
        }
        if version < 5 {
            // Drop duplicate indexes superseded by UNIQUE(project_id, stream, seq).
            self.conn.execute_batch(
                "DROP INDEX IF EXISTS idx_roll_chunks_stream;
                 DROP INDEX IF EXISTS idx_roll_blocks_stream;",
            )?;
            if !table_has_column(&self.conn, "roll_streams", "nonce")? {
                self.conn.execute_batch(
                    "ALTER TABLE roll_streams ADD COLUMN nonce TEXT NOT NULL DEFAULT '';",
                )?;
            }
            // Give every existing stream a stable per-stream envelope nonce.
            let missing: Vec<(String, String)> = {
                let mut stmt = self.conn.prepare(
                    "SELECT project_id, stream FROM roll_streams WHERE nonce IS NULL OR nonce = ''",
                )?;
                let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
                let mut v = Vec::new();
                for r in rows {
                    v.push(r?);
                }
                v
            };
            for (pid, stream) in missing {
                let nonce = new_id("ns")?;
                self.conn.execute(
                    "UPDATE roll_streams SET nonce = ?1 WHERE project_id = ?2 AND stream = ?3",
                    params![nonce, pid, stream],
                )?;
            }
            // Rebuild code_fts once so rowids always align with code_symbols
            // and any orphans left by earlier FK cascades disappear.
            self.rebuild_code_fts()?;
        }
        if version > 0 && version < 5 {
            self.backfill_skill_embeddings()?;
        }
        // v6: rolling decision register.
        if !table_has_column(&self.conn, "roll_streams", "next_decision_seq")? {
            self.conn.execute_batch(
                "ALTER TABLE roll_streams ADD COLUMN next_decision_seq INTEGER NOT NULL DEFAULT 1;",
            )?;
        }
        // v7: roll decision attribution (actor/session/task derived from channel).
        for (col, ddl) in [
            (
                "actor",
                "ALTER TABLE roll_decisions ADD COLUMN actor TEXT NOT NULL DEFAULT '';",
            ),
            (
                "session",
                "ALTER TABLE roll_decisions ADD COLUMN session TEXT NOT NULL DEFAULT '';",
            ),
            ("task", "ALTER TABLE roll_decisions ADD COLUMN task TEXT;"),
        ] {
            if !table_has_column(&self.conn, "roll_decisions", col)? {
                self.conn.execute_batch(ddl)?;
            }
        }
        // v8: stable node seq + contentless FTS5 (no duplicated text columns).
        if !table_has_column(&self.conn, "nodes", "seq")? {
            self.conn
                .execute_batch("ALTER TABLE nodes ADD COLUMN seq INTEGER;")?;
        }
        self.conn.execute_batch(
            "UPDATE nodes SET seq = rowid WHERE seq IS NULL;
             CREATE UNIQUE INDEX IF NOT EXISTS idx_nodes_seq ON nodes(seq);",
        )?;
        if version < 8 {
            self.conn.execute_batch(
                "DROP TABLE IF EXISTS node_fts;
                 CREATE VIRTUAL TABLE node_fts USING fts5(
                     title, content, summary, content='', contentless_delete=1,
                     tokenize='unicode61 remove_diacritics 2'
                 );",
            )?;
            self.rebuild_node_fts_folded()?;
        }
        // v16: contentless trigram index; backfill from existing nodes after
        // the v8 seq/FTS rebuild so legacy rows have stable rowids.
        if version < 16 {
            let node_count: i64 = self
                .conn
                .query_row("SELECT COUNT(*) FROM nodes", [], |r| r.get(0))?;
            if node_count > 0 {
                self.rebuild_node_fts_folded()?;
            }
        }
        // v9: provenance/freshness and bitemporal validity windows.
        for (col, ddl) in [
            (
                "provenance",
                "ALTER TABLE nodes ADD COLUMN provenance TEXT;",
            ),
            (
                "file_fingerprint",
                "ALTER TABLE nodes ADD COLUMN file_fingerprint TEXT;",
            ),
            (
                "valid_from",
                "ALTER TABLE nodes ADD COLUMN valid_from INTEGER NOT NULL DEFAULT 0;",
            ),
            ("valid_to", "ALTER TABLE nodes ADD COLUMN valid_to INTEGER;"),
        ] {
            if !table_has_column(&self.conn, "nodes", col)? {
                self.conn.execute_batch(ddl)?;
            }
        }
        if version < 9 {
            self.conn.execute_batch(
                "UPDATE nodes SET valid_from = created_at WHERE valid_from = 0;
                 UPDATE nodes SET valid_to = updated_at
                  WHERE valid_to IS NULL
                    AND status IN ('superseded', 'refuted', 'rejected', 'missing');",
            )?;
        }
        // v15: content digest pins for captured review items and evidence edges.
        if !table_has_column(&self.conn, "review_items", "content_hash")? {
            self.conn
                .execute_batch("ALTER TABLE review_items ADD COLUMN content_hash TEXT;")?;
        }
        if !table_has_column(&self.conn, "edges", "pinned_hash")? {
            self.conn
                .execute_batch("ALTER TABLE edges ADD COLUMN pinned_hash TEXT;")?;
        }
        // v12 diagnostics, v13 review queue, v14 retired rolling ranges, and
        // v15 workspace_ops are created by SCHEMA (CREATE TABLE IF NOT EXISTS).
        self.conn
            .execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
        Ok(version)
    }

    /// One-time, marker-guarded maintenance that needs no schema change:
    /// rebuild `node_fts` with Turkish i-folding, normalize the legacy savings
    /// ledger, and refresh embeddings after a model upgrade. Runs inside the
    /// same BEGIN IMMEDIATE retry discipline as migrations so concurrent
    /// first-opens converge.
    fn run_internal_maintenance(&self) -> Result<()> {
        // v2: re-run once after the P1 upgrade so legacy rows written by
        // older running processes after the P0 maintenance pass are also
        // normalized/rebuilt.
        self.run_marker_maintenance("__cortex.maintenance_v2", |store| {
            let node_count: i64 = store
                .conn
                .query_row("SELECT COUNT(*) FROM nodes", [], |r| r.get(0))?;
            if node_count > 0 {
                store.rebuild_node_fts_folded()?;
            }
            store.normalize_savings_ledger_v2()?;
            Ok(())
        })?;
        // v3: embeddings are now cortex-hash-v2 (Turkish diacritic folding and
        // scale-invariant cosine). Refresh stale node rows and skill caches
        // once so existing databases keep full semantic recall. Work commits in
        // short transactions before the marker so old databases never hold one
        // write lock for the whole backfill.
        if !self.maintenance_marker_set("__cortex.maintenance_v3")? {
            self.reembed_stale_node_embeddings()?;
            self.backfill_skill_embeddings()?;
            self.run_marker_maintenance("__cortex.maintenance_v3", |_| Ok(()))?;
        }
        // v4: a definition is indexed with its comment and its whole parameter
        // list. Unchanged files would keep the old entries otherwise.
        self.run_marker_maintenance("__cortex.maintenance_v4", |store| {
            store.conn.execute("UPDATE code_files SET size = -1", [])?;
            Ok(())
        })?;
        // v5: methods of decorated classes, calls and names with Turkish letters.
        self.run_marker_maintenance("__cortex.maintenance_v5", |store| {
            store.conn.execute("UPDATE code_files SET size = -1", [])?;
            Ok(())
        })?;
        // v6: content hashes fold Turkish i variants so "İSTANBUL" and
        // "istanbul" share one digest; translate pins that matched the old one.
        self.run_marker_maintenance("__cortex.maintenance_v6", |store| {
            store.rehash_node_content_hashes()
        })?;
        // v7: the opening comment of a file is searched with its first definition.
        self.run_marker_maintenance("__cortex.maintenance_v7", |store| {
            store.conn.execute("UPDATE code_files SET size = -1", [])?;
            Ok(())
        })
    }

    /// Active rolling decisions up to this time already exist as memories.
    /// 0 while the rolling module is on: the register is in charge then.
    pub(crate) fn roll_decisions_adopted_until(&self) -> i64 {
        if self.setting_bool("rolling.enabled") {
            return 0;
        }
        self.conn
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM settings WHERE key = ?1",
                [ROLL_ADOPTED_MARKER],
                |r| r.get(0),
            )
            .unwrap_or(0)
    }

    /// With the rolling module off its decisions could be neither corrected
    /// nor replaced, so each active one is copied once into a decision memory.
    /// The register itself stays as it is.
    fn adopt_roll_decisions(&self) -> Result<usize> {
        if self.setting_bool("rolling.enabled") {
            return Ok(0);
        }
        let done = self.roll_decisions_adopted_until();
        let rows: Vec<(String, Option<String>, String, i64)> = self
            .conn
            .prepare(
                "SELECT project_id, key, text, updated_at FROM roll_decisions
                 WHERE status = 'active' AND updated_at > ?1 ORDER BY updated_at",
            )?
            .query_map([done], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let Some(newest) = rows.last().map(|r| r.3) else {
            return Ok(0);
        };
        for (project_id, key, text, updated_at) in &rows {
            // A tag holds 40 characters, a key up to 48.
            let key = key.as_deref().filter(|k| k.len() <= 40);
            let tags = ["roll"].into_iter().chain(key).map(String::from);
            let saved = self.remember(
                project_id,
                RememberInput {
                    kind: Some("decision".into()),
                    title: short_title(text, 80),
                    content: text.clone(),
                    tags: tags.collect(),
                    by_agent: true,
                    ..Default::default()
                },
            )?;
            if !saved.deduped {
                self.conn.execute(
                    "UPDATE nodes SET created_at = ?1, updated_at = ?1 WHERE id = ?2",
                    params![updated_at, saved.node.id],
                )?;
            }
        }
        self.conn.execute(
            "INSERT INTO settings(key, value, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            params![ROLL_ADOPTED_MARKER, newest.to_string(), now_ms()],
        )?;
        Ok(rows.len())
    }

    fn maintenance_marker_set(&self, marker: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM settings WHERE key = ?1",
                params![marker],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    fn run_marker_maintenance(
        &self,
        marker: &str,
        run: impl FnOnce(&Store) -> Result<()>,
    ) -> Result<()> {
        if self.maintenance_marker_set(marker)? {
            return Ok(());
        }
        let mut acquired = false;
        for attempt in 0..60u32 {
            match self.conn.execute_batch("BEGIN IMMEDIATE;") {
                Ok(()) => {
                    acquired = true;
                    break;
                }
                Err(e) if is_busy_db_error(&e) => sleep_db_backoff(attempt),
                Err(e) => return Err(e.into()),
            }
        }
        if !acquired {
            return Err(CortexError::Config(
                "timed out waiting for internal maintenance lock".into(),
            ));
        }
        let result = (|| -> Result<()> {
            if self.maintenance_marker_set(marker)? {
                return Ok(());
            }
            run(self)?;
            self.conn.execute(
                "INSERT INTO settings(key, value, updated_at) VALUES (?1, '1', ?2)
                 ON CONFLICT(key) DO UPDATE SET value = '1', updated_at = excluded.updated_at",
                params![marker, now_ms()],
            )?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                if let Err(e) = self.conn.execute_batch("COMMIT;") {
                    let _ = self.conn.execute_batch("ROLLBACK;");
                    return Err(e.into());
                }
                Ok(())
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK;");
                Err(e)
            }
        }
    }

    /// Recompute embeddings for nodes with missing or stale model rows. Old
    /// vectors stay readable (legacy decode), but mixing embedding spaces
    /// would silently degrade ranking, so model/dim mismatch invalidates them.
    /// Batches commit in short Immediate transactions so one old database
    /// never holds the write lock while embedding many rows.
    fn reembed_stale_node_embeddings(&self) -> Result<usize> {
        const BATCH: usize = 64;
        let mut total = 0usize;
        loop {
            let rows: Vec<(String, String, String, String, String)> = {
                let mut stmt = self.conn.prepare(
                    "SELECT n.id, n.title, COALESCE(n.summary, ''), COALESCE(n.content, ''),
                            COALESCE(n.tags, '[]')
                     FROM nodes n LEFT JOIN embeddings e ON e.node_id = n.id
                     WHERE e.node_id IS NULL
                        OR e.model IS NULL OR e.model != ?1
                        OR e.dim IS NULL OR e.dim != ?2
                     ORDER BY n.id
                     LIMIT ?3",
                )?;
                let iter = stmt.query_map(
                    params![EMBEDDING_MODEL, EMBEDDING_DIM as i64, BATCH as i64],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?,
                        ))
                    },
                )?;
                let mut out = Vec::new();
                for r in iter {
                    out.push(r?);
                }
                out
            };
            if rows.is_empty() {
                break;
            }
            let now = now_ms();
            let updates: Vec<(String, Vec<u8>)> = rows
                .iter()
                .map(|(id, title, summary, content, tags_json)| {
                    let tags: Vec<String> = serde_json::from_str(tags_json).unwrap_or_default();
                    let embed_input = format!("{title}\n{summary}\n{content}\n{}", tags.join(" "));
                    let embed_input: String = embed_input.chars().take(12_000).collect();
                    let vector = embed_text(&embed_input);
                    (id.clone(), encode_vec_quantized(&vector))
                })
                .collect();
            let mut acquired = false;
            for attempt in 0..60u32 {
                match self.conn.execute_batch("BEGIN IMMEDIATE;") {
                    Ok(()) => {
                        acquired = true;
                        break;
                    }
                    Err(e) if is_busy_db_error(&e) => sleep_db_backoff(attempt),
                    Err(e) => return Err(e.into()),
                }
            }
            if !acquired {
                return Err(CortexError::Config(
                    "timed out waiting for embedding maintenance lock".into(),
                ));
            }
            let write = (|| -> Result<()> {
                for (id, blob) in &updates {
                    self.conn.execute(
                        "INSERT INTO embeddings(node_id, model, dim, vector, created_at) VALUES (?1, ?2, ?3, ?4, ?5)
                         ON CONFLICT(node_id) DO UPDATE SET model = excluded.model, dim = excluded.dim, vector = excluded.vector, created_at = excluded.created_at",
                        params![
                            id,
                            EMBEDDING_MODEL,
                            EMBEDDING_DIM as i64,
                            blob,
                            now
                        ],
                    )?;
                }
                Ok(())
            })();
            match write {
                Ok(()) => {
                    if let Err(e) = self.conn.execute_batch("COMMIT;") {
                        let _ = self.conn.execute_batch("ROLLBACK;");
                        return Err(e.into());
                    }
                }
                Err(e) => {
                    let _ = self.conn.execute_batch("ROLLBACK;");
                    return Err(e);
                }
            }
            total += updates.len();
        }
        Ok(total)
    }

    /// Rewrite stored digests made by the old lowercase formula so they match
    /// the folded formula, moving matching review/evidence pins with them.
    fn rehash_node_content_hashes(&self) -> Result<()> {
        let rows: Vec<(String, String, String, String, String)> = {
            let mut stmt = self
                .conn
                .prepare("SELECT id, kind, title, content, content_hash FROM nodes")?;
            let iter = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })?;
            let mut out = Vec::new();
            for r in iter {
                out.push(r?);
            }
            out
        };
        for (id, kind, title, content, stored) in rows {
            if stored != legacy_node_content_hash(&kind, &title, &content) {
                continue;
            }
            let folded = node_content_hash(&kind, &title, &content);
            if folded == stored {
                continue;
            }
            self.conn.execute(
                "UPDATE review_items SET content_hash = ?1 WHERE node_id = ?2 AND content_hash = ?3",
                params![folded, id, stored],
            )?;
            self.conn.execute(
                "UPDATE edges SET pinned_hash = ?1 WHERE from_id = ?2 AND pinned_hash = ?3",
                params![folded, id, stored],
            )?;
            self.conn.execute(
                "UPDATE nodes SET content_hash = ?1 WHERE id = ?2",
                params![folded, id],
            )?;
        }
        Ok(())
    }

    fn rebuild_node_fts_folded(&self) -> Result<()> {
        let mut rows: Vec<(i64, String, String, String)> = Vec::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT seq, title, content, COALESCE(summary, '') FROM nodes
                 WHERE seq IS NOT NULL ORDER BY seq",
            )?;
            let iter = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?;
            for r in iter {
                rows.push(r?);
            }
        }
        self.conn.execute("DELETE FROM node_fts", [])?;
        let _ = self.conn.execute("DELETE FROM node_fts_tri", []);
        let mut ins = self.conn.prepare(
            "INSERT INTO node_fts(rowid, title, content, summary) VALUES (?1, ?2, ?3, ?4)",
        )?;
        let mut ins_tri = self.conn.prepare(
            "INSERT INTO node_fts_tri(rowid, title, content, summary) VALUES (?1, ?2, ?3, ?4)",
        )?;
        for (seq, title, content, summary) in rows {
            let title = fold_turkish(&title);
            let content = fold_turkish(&content);
            let summary = fold_turkish(&summary);
            ins.execute(params![seq, &title, &content, &summary])?;
            ins_tri.execute(params![seq, &title, &content, &summary])?;
        }
        Ok(())
    }

    /// One-time legacy ledger normalization (P0-4): relabel into the three
    /// buckets, recompute legacy context_pack baselines from selected pack
    /// items, align `context_packs.naive_tokens_est`, and stamp the estimator
    /// id into every detail string. Signed/negative values are preserved.
    fn normalize_savings_ledger_v2(&self) -> Result<()> {
        use crate::savings::{
            ESTIMATOR_ID, LABEL_MEASURED, LABEL_OBSERVED, LABEL_POTENTIAL, savings_bucket,
        };
        struct PackRow {
            id: String,
            created_at: i64,
            tokens_est: i64,
        }
        let packs: Vec<PackRow> = {
            let mut stmt = self.conn.prepare(
                "SELECT id, created_at, tokens_est FROM context_packs ORDER BY created_at, id",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(PackRow {
                    id: r.get(0)?,
                    created_at: r.get(1)?,
                    tokens_est: r.get(2)?,
                })
            })?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            out
        };
        let selected_tokens: HashMap<String, i64> = {
            let mut stmt = self.conn.prepare(
                "SELECT i.pack_id, n.title, n.content
                 FROM pack_items i JOIN nodes n ON n.id = i.node_id",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            let mut totals: HashMap<String, i64> = HashMap::new();
            for r in rows {
                let (pack_id, title, content) = r?;
                let tokens = (estimate_tokens(&title) + estimate_tokens(&content)) as i64;
                *totals.entry(pack_id).or_insert(0) += tokens;
            }
            totals
        };
        let selected_tokens_for =
            |pack_id: &str| -> i64 { selected_tokens.get(pack_id).copied().unwrap_or(0) };
        type LegacyEventRow = (i64, String, String, i64, i64, i64, String, i64);
        let events: Vec<LegacyEventRow> = {
            let mut stmt = self.conn.prepare(
                "SELECT id, category, label, baseline_tokens, used_tokens, overhead_tokens, detail, created_at
                 FROM savings_events ORDER BY id",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            })?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            out
        };
        let mut pack_used = vec![false; packs.len()];
        for (id, category, raw_label, mut baseline, used, overhead, mut detail, created_at) in
            events
        {
            let legacy = !matches!(
                raw_label.as_str(),
                LABEL_MEASURED | LABEL_POTENTIAL | LABEL_OBSERVED
            );
            let label: &'static str;
            if category == "context_pack" && legacy {
                let mut best: Option<(usize, i64)> = None;
                for (i, p) in packs.iter().enumerate() {
                    if pack_used[i] {
                        continue;
                    }
                    let dt = (p.created_at - created_at).abs();
                    if dt <= 5_000
                        && p.tokens_est == used
                        && best.map(|(_, bd)| dt < bd).unwrap_or(true)
                    {
                        best = Some((i, dt));
                    }
                }
                if let Some((pi, _)) = best {
                    let selected = selected_tokens_for(&packs[pi].id);
                    pack_used[pi] = true;
                    baseline = selected;
                    self.conn.execute(
                        "UPDATE context_packs SET naive_tokens_est = ?1 WHERE id = ?2",
                        params![baseline, packs[pi].id],
                    )?;
                    detail = format!(
                        "recomputed: pack ~{used} tok vs full content of selected items ~{baseline} tok (truncation only)"
                    );
                    label = LABEL_MEASURED;
                } else {
                    detail = format!(
                        "legacy context_pack event without matching pack row (excluded from measured): {detail}"
                    );
                    label = LABEL_POTENTIAL;
                }
            } else if legacy {
                label = match category.as_str() {
                    "context_pack" => LABEL_MEASURED,
                    _ => savings_bucket(&category, &raw_label),
                };
            } else {
                label = savings_bucket(&category, &raw_label);
            }
            let saved = baseline - used;
            let net = saved - overhead;
            let delivered = i64::from(label != LABEL_POTENTIAL && net > 0);
            let detail = if detail.starts_with("[est:") {
                detail
            } else {
                format!("[est:{ESTIMATOR_ID}] {detail}")
            };
            let detail = truncate_chars(&detail, 240);
            self.conn.execute(
                "UPDATE savings_events SET label=?1, baseline_tokens=?2, used_tokens=?3, saved_tokens=?4, overhead_tokens=?5, net_saved_tokens=?6, value_delivered=?7, counterfactual=CASE WHEN category='context_pack' AND ?8='measured-in-process' AND counterfactual='naive_all_memory_plus_used_files' THEN 'selected_items_full_content' ELSE counterfactual END, detail=?9 WHERE id=?10",
                params![
                    label,
                    baseline,
                    used,
                    saved,
                    overhead,
                    net,
                    delivered,
                    label,
                    detail,
                    id
                ],
            )?;
        }
        // Align every remaining legacy pack row with selected-items tokens.
        for (i, p) in packs.iter().enumerate() {
            if pack_used[i] {
                continue;
            }
            let selected = selected_tokens_for(&p.id);
            self.conn.execute(
                "UPDATE context_packs SET naive_tokens_est = ?1 WHERE id = ?2",
                params![selected, p.id],
            )?;
        }
        Ok(())
    }

    fn rebuild_code_fts(&self) -> Result<()> {
        self.conn.execute_batch(
            "DELETE FROM code_fts;
             INSERT INTO code_fts(rowid, symbol_id, name, signature, preview, file_path)
             SELECT rowid, id, replace(name, 'ı', 'i'), replace(signature, 'ı', 'i'),
                    replace(preview, 'ı', 'i'), file_path FROM code_symbols;",
        )?;
        Ok(())
    }

    // ---------------------------------------------------------------------
    // Projects
    // ---------------------------------------------------------------------

    pub fn ensure_project_at(&self, path: &Path) -> Result<Project> {
        let root = resolve_workspace(path)?;
        let root_str = root.to_string_lossy().to_string();
        let id = format!("p_{}", short_hash(&[root_str.as_bytes()]));
        // Earlier Windows builds used the verbatim canonical path in the ID.
        // Retain that ID and every foreign key across repeated opens.
        #[cfg(windows)]
        let id = {
            let verbatim = std::fs::canonicalize(&root)?.to_string_lossy().into_owned();
            let legacy = format!("p_{}", short_hash(&[verbatim.as_bytes()]));
            if legacy != id
                && self.project_by_id(&id)?.is_none()
                && self.project_by_id(&legacy)?.is_some_and(|p| {
                    p.root_path
                        .as_deref()
                        .is_some_and(|s| s == verbatim || s == root_str)
                })
            {
                legacy
            } else {
                id
            }
        };
        let name = root
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "project".to_string());
        let now = now_ms();
        if let Some(existing) = self.project_by_id(&id)? {
            if existing.root_path.as_deref() == Some(root_str.as_str()) {
                return Ok(existing);
            }
            self.conn.execute(
                "UPDATE projects SET root_path = ?1, updated_at = ?2 WHERE id = ?3",
                params![root_str, now, id],
            )?;
            return Ok(Project {
                root_path: Some(root_str),
                updated_at: now,
                ..existing
            });
        }
        self.conn.execute(
            "INSERT INTO projects(id, name, root_path, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)
             ON CONFLICT(id) DO NOTHING",
            params![id, name, root_str, now],
        )?;
        self.project_by_id(&id)?
            .ok_or_else(|| CortexError::NotFound(format!("project {id}")))
    }

    pub fn project_by_id(&self, id: &str) -> Result<Option<Project>> {
        self.conn
            .query_row(
                "SELECT id, name, root_path, created_at, updated_at FROM projects WHERE id = ?1",
                params![id],
                row_to_project,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn require_project(&self, id: &str) -> Result<Project> {
        let mut project = self
            .project_by_id(id)?
            .ok_or_else(|| CortexError::NotFound(format!("project {id}")))?;
        if let Some((main, root)) = self.memory_root.borrow().as_ref()
            && main == id
        {
            project.root_path = Some(root.clone());
        }
        Ok(project)
    }

    /// The main checkout's project when `project_id` is a linked git worktree
    /// of it. A worktree that already has memories of its own keeps them.
    pub(crate) fn shared_memory_project(&self, project_id: &str) -> Result<Option<Project>> {
        let Some(root) = self.project_by_id(project_id)?.and_then(|p| p.root_path) else {
            return Ok(None);
        };
        let Some(main) = main_checkout(Path::new(&root)) else {
            return Ok(None);
        };
        let own: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM nodes WHERE project_id = ?1)
                 OR EXISTS(SELECT 1 FROM roll_streams WHERE project_id = ?1)",
            params![project_id],
            |r| r.get(0),
        )?;
        if own {
            return Ok(None);
        }
        self.ensure_project_at(&main).map(Some)
    }

    /// Project whose memory `project_id` reads and writes from now on: for a
    /// linked git worktree the main checkout, with file paths still resolving
    /// in the worktree.
    pub fn bind_shared_memory(&self, project_id: &str) -> Result<Project> {
        let Some(main) = self.shared_memory_project(project_id)? else {
            return self.require_project(project_id);
        };
        let root = self.require_project(project_id)?.root_path;
        self.memory_root
            .replace(root.map(|root| (main.id.clone(), root)));
        self.require_project(&main.id)
    }

    /// Run one memory operation with [`Store::bind_shared_memory`] in effect.
    pub fn with_shared_memory<T>(
        &self,
        project_id: &str,
        op: impl FnOnce(&str) -> Result<T>,
    ) -> Result<T> {
        let previous = self.memory_root.borrow().clone();
        let out = self
            .bind_shared_memory(project_id)
            .and_then(|project| op(&project.id));
        self.memory_root.replace(previous);
        out
    }

    pub fn list_projects(&self) -> Result<Vec<Project>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, root_path, created_at, updated_at FROM projects ORDER BY updated_at DESC",
        )?;
        let rows = stmt.query_map([], row_to_project)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Projects with neither a memory nor a file in the code index, such as a
    /// folder in which an agent only once ran a command.
    pub fn empty_projects(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT id FROM projects p
             WHERE NOT EXISTS (SELECT 1 FROM nodes WHERE project_id = p.id)
               AND NOT EXISTS (SELECT 1 FROM code_files WHERE project_id = p.id)",
        )?;
        let ids = stmt.query_map([], |r| r.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    pub fn touch_project(&self, id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE projects SET updated_at = ?1 WHERE id = ?2",
            params![now_ms(), id],
        )?;
        Ok(())
    }

    // ---------------------------------------------------------------------
    // Nodes
    // ---------------------------------------------------------------------

    pub(crate) fn row_to_node(row: &Row<'_>) -> rusqlite::Result<Node> {
        let kind_str: String = row.get(2)?;
        let kind = NodeKind::parse(&kind_str).unwrap_or(NodeKind::Note);
        let tags_json: String = row.get(11)?;
        let meta_json: String = row.get(12)?;
        let provenance_json: Option<String> = row.get(17)?;
        let valid_from: i64 = row.get(19)?;
        Ok(Node {
            id: row.get(0)?,
            project_id: row.get(1)?,
            kind,
            title: row.get(3)?,
            content: row.get(4)?,
            summary: row.get(5)?,
            status: row.get(6)?,
            confidence: row.get(7)?,
            source_url: row.get(8)?,
            file_path: row.get(9)?,
            content_hash: row.get(10)?,
            tags: serde_json::from_str(&tags_json).unwrap_or_default(),
            meta: serde_json::from_str(&meta_json).unwrap_or(Value::Null),
            importance: row.get(13)?,
            access_count: row.get(14)?,
            created_at: row.get(15)?,
            updated_at: row.get(16)?,
            provenance: provenance_json
                .as_deref()
                .and_then(|j| serde_json::from_str(j).ok()),
            file_fingerprint: row.get(18)?,
            valid_from: (valid_from > 0).then_some(valid_from),
            valid_to: row.get(20)?,
        })
    }

    pub(crate) const NODE_COLS: &'static str = "id, project_id, kind, title, content, summary, status, confidence, source_url, file_path, content_hash, tags, meta, importance, access_count, created_at, updated_at, provenance, file_fingerprint, valid_from, valid_to";

    pub fn get_node(&self, id: &str) -> Result<Option<Node>> {
        self.conn
            .query_row(
                &format!("SELECT {} FROM nodes WHERE id = ?1", Self::NODE_COLS),
                params![id],
                Self::row_to_node,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn get_node_scoped(&self, project_id: &str, id: &str) -> Result<Node> {
        let node = self
            .get_node(id)?
            .ok_or_else(|| CortexError::NotFound(format!("node {id}")))?;
        if node.project_id != project_id {
            return Err(CortexError::NotFound(format!("node {id}")));
        }
        Ok(node)
    }

    /// True when the node has a stored file fingerprint for `file_path` and the
    /// workspace file no longer matches it (or can no longer be fingerprinted).
    pub fn node_file_stale(&self, project_id: &str, node: &Node) -> bool {
        let root = self
            .require_project(project_id)
            .ok()
            .and_then(|p| p.root_path);
        self.node_file_stale_with_root(root.as_deref(), node)
    }

    pub fn node_file_stale_with_root(&self, root: Option<&str>, node: &Node) -> bool {
        let (Some(file_path), Some(stored)) =
            (node.file_path.as_deref(), node.file_fingerprint.as_deref())
        else {
            return false;
        };
        self.linked_file_changed(root, file_path, stored)
    }

    pub fn all_nodes(&self, project_id: &str) -> Result<Vec<Node>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {} FROM nodes WHERE project_id = ?1 ORDER BY updated_at DESC",
            Self::NODE_COLS
        ))?;
        let rows = stmt.query_map(params![project_id], Self::row_to_node)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn recent_nodes(&self, project_id: &str, limit: usize) -> Result<Vec<Node>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {} FROM nodes WHERE project_id = ?1
             AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = nodes.id AND ri.state <> 'approved')
             ORDER BY updated_at DESC, seq DESC LIMIT ?2",
            Self::NODE_COLS
        ))?;
        let rows = stmt.query_map(params![project_id, limit as i64], Self::row_to_node)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Newest current dead ends, decisions and open tasks, at most 60 of each
    /// kind: many fresh notes must not push them out of a session brief.
    pub(crate) fn brief_nodes(&self, project_id: &str) -> Result<Vec<Node>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {} FROM nodes WHERE project_id = ?1 AND kind = ?2 AND valid_to IS NULL
             AND status NOT IN ('done', 'closed', 'completed')
             AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = nodes.id AND ri.state <> 'approved')
             ORDER BY updated_at DESC, seq DESC LIMIT 60",
            Self::NODE_COLS
        ))?;
        let mut out = Vec::new();
        for kind in [NodeKind::DeadEnd, NodeKind::Decision, NodeKind::Task] {
            let rows = stmt.query_map(params![project_id, kind.as_str()], Self::row_to_node)?;
            for row in rows {
                out.push(row?);
            }
        }
        Ok(out)
    }

    /// Store a node with validation, secret redaction, deduplication, evidence
    /// links, embedding and automatic semantic ("similar_to") edges.
    pub fn remember(&self, project_id: &str, input: RememberInput) -> Result<RememberOutcome> {
        let original = input.clone();
        let project = self.require_project(project_id)?;
        let kind = match input.kind.as_deref() {
            Some(k) => NodeKind::parse(k)?,
            None => {
                return Err(CortexError::invalid(
                    "kind is required (fact, decision, dead_end, file, symbol, source, claim, idea, task, note)",
                ));
            }
        };

        // A title is one line; it is shown in lists.
        let mut title = collapse_ws(&input.title);
        let mut content = input.content.trim().to_string();
        if title.is_empty() && content.is_empty() {
            return Err(CortexError::invalid("title or content is required"));
        }
        if content.is_empty() {
            content = title.clone();
        }
        if title.is_empty() {
            title = short_title(&content, 80);
        }
        if title.chars().count() > MAX_TITLE_CHARS {
            return Err(CortexError::validation(format!(
                "title too long ({} chars, max {MAX_TITLE_CHARS}); keep titles short and put detail in content",
                title.chars().count()
            )));
        }
        if content.chars().count() > MAX_CONTENT_CHARS {
            return Err(CortexError::validation(format!(
                "content too long ({} chars, max {MAX_CONTENT_CHARS}); split into smaller focused nodes",
                content.chars().count()
            )));
        }

        let status = input
            .status
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| kind.default_status().to_string());
        validate_status(kind, &status)?;

        let source_url = match input
            .source_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(u) => Some(validate_source_url(u)?),
            None => None,
        };

        let mut evidence_ids: Vec<String> = input
            .evidence_ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        evidence_ids.sort();
        evidence_ids.dedup();
        let mut contradicts_ids: Vec<String> = input
            .contradicts_ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        contradicts_ids.sort();
        contradicts_ids.dedup();

        if NodeKind::status_requires_evidence(&status)
            && source_url.is_none()
            && evidence_ids.is_empty()
        {
            return Err(CortexError::validation(format!(
                "status '{status}' requires evidence: provide source_url (http/https) or evidence_ids pointing to existing nodes; otherwise use a non-verified status such as 'hypothesis' or 'unverified'"
            )));
        }

        for eid in evidence_ids.iter().chain(contradicts_ids.iter()) {
            self.get_node_scoped(project_id, eid).map_err(|_| {
                CortexError::validation(format!(
                    "referenced node '{eid}' does not exist in this project; create evidence nodes first"
                ))
            })?;
        }
        // Review state is enforced for every evidence link, regardless of the
        // target status: a pending/rejected capture can never act as support.
        for eid in &evidence_ids {
            let ev = self.get_node_scoped(project_id, eid)?;
            if !crate::review::is_approved(&self.conn, &ev.id)? {
                return Err(CortexError::validation(format!(
                    "evidence node '{}' is pending review or rejected and cannot support a '{status}' node; approve it first",
                    ev.id
                )));
            }
        }
        if NodeKind::status_requires_evidence(&status) {
            for eid in &evidence_ids {
                let ev = self.get_node_scoped(project_id, eid)?;
                if !status_is_trusted_evidence(&ev.status) {
                    return Err(CortexError::validation(format!(
                        "evidence node '{}' has status '{}' and cannot support a '{status}' node; verify the evidence first (source_url or stronger evidence) or use a non-verified status",
                        ev.id, ev.status
                    )));
                }
            }
        }

        let file_path = match input
            .file_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(p) => Some(normalize_file_path(p, project.root_path.as_deref())?),
            None => None,
        };

        let confidence = match input.confidence {
            Some(c) if (0.0..=1.0).contains(&c) && c.is_finite() => c,
            Some(_) => {
                return Err(CortexError::validation(
                    "confidence must be a number between 0 and 1",
                ));
            }
            None => default_confidence(kind, &status),
        };

        let mut tags: Vec<String> = input
            .tags
            .iter()
            .map(|t| t.trim().to_lowercase())
            // Only a person lets a memory out of its project.
            .filter(|t| !t.is_empty() && t != crate::everywhere::EVERYWHERE)
            .collect();
        tags.sort();
        tags.dedup();
        if tags.len() > 16 || tags.iter().any(|t| t.chars().count() > 40) {
            return Err(CortexError::validation(
                "at most 16 tags, each up to 40 characters",
            ));
        }

        let summary = input
            .summary
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .or_else(|| Some(short_title(&content, 180)));
        if let Some(s) = &summary
            && s.chars().count() > MAX_SUMMARY_CHARS
        {
            return Err(CortexError::validation(format!(
                "summary too long (max {MAX_SUMMARY_CHARS} chars)"
            )));
        }

        // Redact secrets from every free-text field before persisting.
        let mut redacted = false;
        let (title, r) = redact_secrets(&title);
        redacted |= r;
        let (content, r) = redact_secrets(&content);
        redacted |= r;
        let summary = match summary {
            Some(s) => {
                let (s2, r) = redact_secrets(&s);
                redacted |= r;
                Some(s2)
            }
            None => None,
        };
        let source_url = match source_url {
            Some(u) => {
                let (u2, r) = redact_secrets(&u);
                redacted |= r;
                Some(u2)
            }
            None => None,
        };
        if title.chars().count() > MAX_TITLE_CHARS {
            return Err(CortexError::validation(format!(
                "title too long ({} chars, max {MAX_TITLE_CHARS}); keep titles short and put detail in content",
                title.chars().count()
            )));
        }
        if content.chars().count() > MAX_CONTENT_CHARS {
            return Err(CortexError::validation(format!(
                "content too long ({} chars, max {MAX_CONTENT_CHARS}); split into smaller focused nodes",
                content.chars().count()
            )));
        }
        if let Some(s) = &summary
            && s.chars().count() > MAX_SUMMARY_CHARS
        {
            return Err(CortexError::validation(format!(
                "summary too long (max {MAX_SUMMARY_CHARS} chars)"
            )));
        }
        let tags: Vec<String> = tags
            .into_iter()
            .map(|t| {
                let (t2, r) = redact_secrets(&t);
                redacted |= r;
                t2
            })
            .collect();
        if tags.len() > 16 || tags.iter().any(|t| t.chars().count() > 40) {
            return Err(CortexError::validation(
                "at most 16 tags, each up to 40 characters",
            ));
        }
        let mut meta = input.meta.unwrap_or(Value::Object(Default::default()));
        if !meta.is_object() {
            return Err(CortexError::validation("meta must be a JSON object"));
        }
        redact_json(&mut meta, &mut redacted);
        if let Some(meta) = meta.as_object_mut() {
            meta.remove(HUMAN_EDITED); // set by `update_node` only
        }
        let meta_size = serde_json::to_vec(&meta)?.len();
        if meta_size > 16_000 {
            return Err(CortexError::validation("meta too large (max 16 KB)"));
        }

        let content_hash = node_content_hash(kind.as_str(), &title, &content);
        let legacy_hash = legacy_node_content_hash(kind.as_str(), &title, &content);

        // Deduplicate identical knowledge within the project.
        let existing: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM nodes WHERE project_id = ?1 AND content_hash IN (?2, ?3) LIMIT 1",
                params![project_id, content_hash, legacy_hash],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(existing_id) = existing {
            let existing_node = self.get_node_scoped(project_id, &existing_id)?;
            let existing_review = crate::review::review_state_for(&self.conn, &existing_id)?;
            // A capture (or any interaction with a pending/rejected capture)
            // must not mutate the existing row, add evidence edges or promote
            // its status: review is the only way out of the queue.
            if input.capture || existing_review != "approved" {
                return Ok(RememberOutcome {
                    node: existing_node,
                    deduped: true,
                    redacted,
                    edges_added: 0,
                    similar: Vec::new(),
                    review_state: existing_review,
                    locked: false,
                });
            }
            // A deduplicated re-remember is how an existing hypothesis/claim gets
            // promoted once evidence arrives. Only change lifecycle fields when the
            // caller explicitly supplied them, so re-saving without a status never
            // silently downgrades a verified node.
            let explicit_status = input
                .status
                .as_deref()
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty());
            let status_changed = explicit_status
                .as_deref()
                .map(|s| s != existing_node.status)
                .unwrap_or(false);
            let new_status = explicit_status.unwrap_or_else(|| existing_node.status.clone());
            let new_confidence = match input.confidence {
                Some(c) => c,
                None if status_changed => default_confidence(kind, &new_status),
                None => existing_node.confidence.unwrap_or(0.5),
            };
            let new_source = source_url.clone().or(existing_node.source_url.clone());
            let mut new_tags = existing_node.tags.clone();
            for t in &tags {
                if !new_tags.contains(t) && new_tags.len() < 16 {
                    new_tags.push(t.clone());
                }
            }
            new_tags.sort();
            new_tags.dedup();
            let same = new_status == existing_node.status
                && new_source == existing_node.source_url
                && input
                    .confidence
                    .is_none_or(|c| Some(c) == existing_node.confidence)
                && new_tags.len() == existing_node.tags.len();
            if input.by_agent && existing_node.meta[HUMAN_EDITED] == true {
                if !same {
                    self.remember(
                        project_id,
                        RememberInput {
                            kind: Some("note".into()),
                            title: short_title(&format!("Proposed change: {}", existing_node.title), 200),
                            content: format!(
                                "An agent proposes for [{existing_id}], which a person edited: status {} -> {new_status}, confidence {new_confidence:.2}, source {}, tags {}",
                                existing_node.status,
                                new_source.as_deref().unwrap_or("none"),
                                new_tags.join(" ")
                            ),
                            capture: true,
                            by_agent: true,
                            ..Default::default()
                        },
                    )?;
                }
                return Ok(RememberOutcome {
                    node: existing_node,
                    deduped: true,
                    redacted,
                    edges_added: 0,
                    similar: Vec::new(),
                    review_state: existing_review,
                    locked: !same,
                });
            }
            let tx = rusqlite::Transaction::new_unchecked(
                &self.conn,
                rusqlite::TransactionBehavior::Immediate,
            )?;
            let mut edges_added = 0usize;
            for eid in &evidence_ids {
                if self.insert_edge(project_id, eid, &existing_id, "supports", 1.0, None)? {
                    edges_added += 1;
                }
            }
            for cid in &contradicts_ids {
                if self.insert_edge(
                    project_id,
                    &existing_id,
                    cid,
                    "contradicts",
                    1.0,
                    Some("marked by remember"),
                )? {
                    edges_added += 1;
                }
            }
            let now = now_ms();
            if new_tags != existing_node.tags {
                let embed_input = format!(
                    "{}\n{}\n{}\n{}",
                    existing_node.title,
                    existing_node.summary.clone().unwrap_or_default(),
                    existing_node.content,
                    new_tags.join(" ")
                );
                let embed_input: String = embed_input.chars().take(12_000).collect();
                let vector = embed_text(&embed_input);
                self.conn.execute(
                    "INSERT INTO embeddings(node_id, model, dim, vector, created_at) VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(node_id) DO UPDATE SET model = excluded.model, dim = excluded.dim, vector = excluded.vector, created_at = excluded.created_at",
                    params![&existing_id, EMBEDDING_MODEL, EMBEDDING_DIM as i64, encode_vec_quantized(&vector), now],
                )?;
            }
            let closed_valid_to =
                status_is_invalid(&new_status).then(|| existing_node.valid_to.unwrap_or(now));
            let file_path_effective = existing_node.file_path.clone().or(file_path.clone());
            let provenance_json = crate::provenance::compute_provenance(
                project.root_path.as_deref(),
                &format!("{}\n{}", existing_node.title, existing_node.content),
                file_path_effective.as_deref(),
            )
            .map(|p| serde_json::to_string(&p))
            .transpose()?;
            // Whoever names the file again speaks about it as it is now. The same
            // words without it must not make a stale memory look fresh.
            let file_fingerprint = file_path_effective
                .as_deref()
                .filter(|_| file_path.is_some() || existing_node.file_fingerprint.is_none())
                .and_then(|fp| {
                    crate::provenance::memory_fingerprint(
                        project.root_path.as_deref(),
                        fp,
                        &format!("{}\n{}", existing_node.title, existing_node.content),
                    )
                })
                .or_else(|| {
                    (existing_node.file_path == file_path_effective)
                        .then(|| existing_node.file_fingerprint.clone())
                        .flatten()
                });
            self.conn.execute(
                "UPDATE nodes SET status = ?1, confidence = ?2, source_url = ?3, tags = ?4, updated_at = ?5, valid_to = ?6, provenance = ?7, file_fingerprint = ?8, file_path = COALESCE(file_path, ?9), access_count = access_count + 1 WHERE id = ?10",
                params![
                    new_status,
                    new_confidence,
                    new_source,
                    serde_json::to_string(&new_tags)?,
                    now,
                    closed_valid_to,
                    provenance_json,
                    file_fingerprint,
                    file_path_effective,
                    existing_id
                ],
            )?;
            self.touch_project(project_id)?;
            tx.commit()?;
            let node = self
                .get_node(&existing_id)?
                .ok_or_else(|| CortexError::NotFound(existing_id.clone()))?;
            return Ok(RememberOutcome {
                node,
                deduped: true,
                redacted,
                edges_added,
                similar: Vec::new(),
                review_state: existing_review,
                locked: false,
            });
        }

        let id = new_id("n")?;
        let now = now_ms();
        let importance = default_importance(kind, &status);
        let tags_json = serde_json::to_string(&tags)?;
        let meta_json = serde_json::to_string(&meta)?;
        let provenance_json = crate::provenance::compute_provenance(
            project.root_path.as_deref(),
            &format!("{title}\n{content}"),
            file_path.as_deref(),
        )
        .map(|p| serde_json::to_string(&p))
        .transpose()?;
        let file_fingerprint = file_path.as_deref().and_then(|fp| {
            crate::provenance::memory_fingerprint(
                project.root_path.as_deref(),
                fp,
                &format!("{title}\n{content}"),
            )
        });
        let initial_valid_to = status_is_invalid(&status).then_some(now);
        let embed_input = format!(
            "{title}\n{}\n{}\n{}",
            summary.clone().unwrap_or_default(),
            content,
            tags.join(" ")
        );
        let embed_input: String = embed_input.chars().take(12_000).collect();
        let vector = embed_text(&embed_input);

        // Find nearest neighbours before inserting so we can add semantic edges.
        // Stream embeddings as raw quantized blobs and keep a bounded top-k
        // heap; avoids decoding every project embedding into a Vec<f32>.
        let mut top: Vec<(String, f32)> = Vec::with_capacity(SEMANTIC_MAX_EDGES + 1);
        {
            let mut stmt = self.conn.prepare(
                "SELECT e.node_id, e.dim, e.vector, n.tags FROM embeddings e
                 JOIN nodes n ON n.id = e.node_id
                 WHERE n.project_id = ?1 AND e.model = ?2 AND e.dim = ?3
                   AND (n.valid_to IS NULL OR n.valid_to > ?4)
                   AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = n.id AND ri.state <> 'approved')",
            )?;
            let rows = stmt.query_map(
                params![project_id, EMBEDDING_MODEL, EMBEDDING_DIM as i64, now],
                |row| {
                    let nid: String = row.get(0)?;
                    let dim: i64 = row.get(1)?;
                    let bytes: Vec<u8> = row.get(2)?;
                    Ok((nid, dim, bytes, row.get::<_, String>(3)?))
                },
            )?;
            for r in rows {
                let Ok((nid, dim, bytes, node_tags)) = r else {
                    continue;
                };
                let Ok(dim) = usize::try_from(dim) else {
                    continue;
                };
                let Some(score) = cosine_query_blob(&vector, &bytes, dim) else {
                    continue;
                };
                if score < SEMANTIC_EDGE_THRESHOLD {
                    continue;
                }
                // The answer names its neighbours; a secret one is never shown unasked.
                let node_tags: Vec<String> = serde_json::from_str(&node_tags).unwrap_or_default();
                if crate::model::tags_mark_secret(&node_tags) {
                    continue;
                }
                if top.len() < SEMANTIC_MAX_EDGES {
                    top.push((nid, score));
                    if top.len() == SEMANTIC_MAX_EDGES {
                        top.sort_by(|a, b| {
                            a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal)
                        });
                    }
                    continue;
                }
                // top is sorted ascending: top[0] is the current worst.
                if score > top[0].1 {
                    top[0] = (nid, score);
                    // Re-bubble the new value up to restore ascending order.
                    let mut i = 0;
                    while i + 1 < top.len() && top[i].1 > top[i + 1].1 {
                        top.swap(i, i + 1);
                        i += 1;
                    }
                }
            }
        }
        // Sort descending by score for deterministic edge insertion.
        top.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let scored = top;
        let mut similar = Vec::new();
        for (nid, score) in &scored {
            if let Some(node) = self.get_node(nid)? {
                similar.push(SimilarNode {
                    id: node.id,
                    title: node.title,
                    kind: node.kind.as_str().to_string(),
                    score: *score,
                });
            }
        }

        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        // Another process may have saved the same text since the check above.
        let twin: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM nodes WHERE project_id = ?1 AND content_hash IN (?2, ?3))",
            params![project_id, content_hash, legacy_hash],
            |r| r.get(0),
        )?;
        if twin {
            // Now it is an ordinary duplicate; its evidence and status count.
            drop(tx);
            return self.remember(project_id, original);
        }
        let seq: i64 = tx.query_row(
            "INSERT INTO nodes(id, seq, project_id, kind, title, content, summary, status, confidence, source_url, file_path, content_hash, tags, meta, importance, access_count, created_at, updated_at, provenance, file_fingerprint, valid_from, valid_to)
             VALUES (?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM nodes), ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 0, ?15, ?15, ?16, ?17, ?15, ?18)
             RETURNING seq",
            params![
                id, project_id, kind.as_str(), title, content, summary, status, confidence,
                source_url, file_path, content_hash, tags_json, meta_json, importance, now,
                provenance_json, file_fingerprint, initial_valid_to
            ],
            |r| r.get(0),
        )?;
        let fts_title = fold_turkish(&title);
        let fts_content = fold_turkish(&content);
        let fts_summary = fold_turkish(summary.as_deref().unwrap_or(""));
        tx.execute(
            "INSERT INTO node_fts(rowid, title, content, summary) VALUES (?1, ?2, ?3, ?4)",
            params![seq, &fts_title, &fts_content, &fts_summary],
        )?;
        tx.execute(
            "INSERT INTO node_fts_tri(rowid, title, content, summary) VALUES (?1, ?2, ?3, ?4)",
            params![seq, &fts_title, &fts_content, &fts_summary],
        )?;
        tx.execute(
            "INSERT INTO embeddings(node_id, model, dim, vector, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, EMBEDDING_MODEL, EMBEDDING_DIM as i64, encode_vec_quantized(&vector), now],
        )?;
        // Node, FTS row, embedding and all evidence/contradiction/similarity edges
        // commit atomically: a verified node can never exist without its support edges.
        let edge_sql = "INSERT INTO edges(project_id, from_id, to_id, relation, weight, note, created_at, pinned_hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(from_id, to_id, relation) DO UPDATE SET weight = excluded.weight, note = COALESCE(excluded.note, edges.note), pinned_hash = excluded.pinned_hash";
        let mut edges_added = 0usize;
        for eid in &evidence_ids {
            let pinned_hash: Option<String> = tx
                .query_row(
                    "SELECT content_hash FROM nodes WHERE id = ?1 AND project_id = ?2",
                    params![eid, project_id],
                    |r| r.get(0),
                )
                .optional()?;
            edges_added += tx.execute(
                edge_sql,
                params![
                    project_id,
                    eid,
                    &id,
                    "supports",
                    1.0,
                    Option::<String>::None,
                    now,
                    pinned_hash
                ],
            )?;
        }
        for cid in &contradicts_ids {
            let pinned_hash = Some(content_hash.clone());
            edges_added += tx.execute(
                edge_sql,
                params![
                    project_id,
                    &id,
                    cid,
                    "contradicts",
                    1.0,
                    Some("marked by remember"),
                    now,
                    pinned_hash
                ],
            )?;
        }
        for (nid, score) in &scored {
            let (a, b) = if &id < nid {
                (id.as_str(), nid.as_str())
            } else {
                (nid.as_str(), id.as_str())
            };
            edges_added += tx.execute(
                edge_sql,
                params![
                    project_id,
                    a,
                    b,
                    "similar_to",
                    *score as f64,
                    Option::<String>::None,
                    now,
                    Option::<String>::None
                ],
            )?;
        }
        if input.capture {
            crate::review::record_capture(&tx, project_id, &id, now)?;
        }
        tx.execute(
            "UPDATE projects SET updated_at = ?1 WHERE id = ?2",
            params![now, project_id],
        )?;
        tx.commit()?;

        let node = self
            .get_node(&id)?
            .ok_or_else(|| CortexError::NotFound(id.clone()))?;
        let review_state = if input.capture {
            "pending".to_string()
        } else {
            "approved".to_string()
        };
        Ok(RememberOutcome {
            node,
            deduped: false,
            redacted,
            edges_added,
            similar,
            review_state,
            locked: false,
        })
    }

    pub fn insert_edge(
        &self,
        project_id: &str,
        from_id: &str,
        to_id: &str,
        relation: &str,
        weight: f64,
        note: Option<&str>,
    ) -> Result<bool> {
        validate_relation(relation)?;
        if !weight.is_finite() {
            return Err(CortexError::validation(
                "edge weight must be a finite number between 0 and 1",
            ));
        }
        let relation = relation.trim().to_ascii_lowercase();
        if from_id == to_id {
            return Err(CortexError::invalid("cannot link a node to itself"));
        }
        let from_node = self.get_node_scoped(project_id, from_id)?;
        self.get_node_scoped(project_id, to_id)?;
        if relation == "supports" {
            let state = crate::review::review_state_for(&self.conn, from_id)?;
            if state != "approved" {
                return Err(CortexError::validation(format!(
                    "node '{from_id}' is {state} in the review queue and cannot support another node; approve the capture first"
                )));
            }
        }
        // Pin evidence/counter node content so changed evidence is detected.
        let pinned_hash = matches!(relation.as_str(), "supports" | "contradicts")
            .then(|| from_node.content_hash.clone());
        let note_clean = note.map(|n| {
            let (s, _) = redact_secrets(n.trim());
            truncate_chars(&s, 500)
        });
        let now = now_ms();
        let known: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM edges WHERE from_id = ?1 AND to_id = ?2 AND relation = ?3)",
            params![from_id, to_id, relation],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO edges(project_id, from_id, to_id, relation, weight, note, created_at, pinned_hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(from_id, to_id, relation) DO UPDATE SET weight = excluded.weight, note = COALESCE(excluded.note, edges.note), pinned_hash = excluded.pinned_hash",
            params![project_id, from_id, to_id, relation, weight.clamp(0.0, 1.0), note_clean, now, pinned_hash],
        )?;
        Ok(!known)
    }

    pub fn link(
        &self,
        project_id: &str,
        from_id: &str,
        to_id: &str,
        relation: &str,
        note: Option<&str>,
    ) -> Result<Edge> {
        validate_relation(relation)?;
        let relation = relation.trim().to_ascii_lowercase();
        self.insert_edge(project_id, from_id, to_id, &relation, 1.0, note)?;
        let edge = self.conn.query_row(
            "SELECT id, project_id, from_id, to_id, relation, weight, note, created_at, pinned_hash FROM edges
             WHERE from_id = ?1 AND to_id = ?2 AND relation = ?3",
            params![from_id, to_id, relation],
            row_to_edge,
        )?;
        self.touch_project(project_id)?;
        Ok(edge)
    }

    /// `new_id` replaces `old_id`: both are decisions, the new one holds, and
    /// the old one was not edited by a person. Returns whether the old one
    /// was closed; it stays readable but leaves recall.
    pub fn supersede_decision(&self, project_id: &str, new_id: &str, old_id: &str) -> Result<bool> {
        let new = self.get_node_scoped(project_id, new_id)?;
        let old = self.get_node_scoped(project_id, old_id)?;
        if new.id == old.id
            || new.kind != NodeKind::Decision
            || old.kind != NodeKind::Decision
            || new.status != "accepted"
            || status_is_invalid(&old.status)
            || old.meta[HUMAN_EDITED] == true
            || !crate::review::is_approved(&self.conn, &new.id)?
            || !crate::review::is_approved(&self.conn, &old.id)?
        {
            return Ok(false);
        }
        let now = now_ms();
        let changed = self.conn.execute(
            "UPDATE nodes SET status = 'superseded', valid_to = ?1, updated_at = ?1
             WHERE id = ?2 AND project_id = ?3 AND status = ?4",
            params![now, old.id, project_id, old.status],
        )?;
        Ok(changed == 1)
    }

    pub fn node_edges(&self, project_id: &str, node_id: &str) -> Result<Vec<Edge>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, project_id, from_id, to_id, relation, weight, note, created_at, pinned_hash
             FROM edges WHERE project_id = ?1 AND (from_id = ?2 OR to_id = ?2) ORDER BY id",
        )?;
        let rows = stmt.query_map(params![project_id, node_id], row_to_edge)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// True when the node has at least one `supports` edge from a trusted
    /// evidence node (verified/derived/accepted/confirmed/retrieved/current).
    pub fn node_has_trusted_support(&self, project_id: &str, node_id: &str) -> Result<bool> {
        let mut stmt = self.conn.prepare(
            "SELECT n.status FROM edges e JOIN nodes n ON n.id = e.from_id
             WHERE e.project_id = ?1 AND e.to_id = ?2 AND e.relation = 'supports'
               AND e.pinned_hash = n.content_hash
               AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = n.id AND ri.state <> 'approved')",
        )?;
        let rows = stmt.query_map(params![project_id, node_id], |r| r.get::<_, String>(0))?;
        for r in rows {
            if status_is_trusted_evidence(&r?) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Delete a node and its edges/FTS row/pack references. Snapshot blobs and
    /// checkpoints stay.
    pub fn delete_node(&self, project_id: &str, node_id: &str) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        self.get_node_scoped(project_id, node_id)?;
        self.delete_node_in(&tx, project_id, node_id)?;
        self.touch_project(project_id)?;
        tx.commit()?;
        self.forget_meaning(project_id, node_id)
    }

    /// The rows of one node, inside the caller's transaction.
    pub(crate) fn delete_node_in(
        &self,
        tx: &rusqlite::Transaction<'_>,
        project_id: &str,
        node_id: &str,
    ) -> Result<()> {
        let seq: i64 = tx.query_row(
            "SELECT seq FROM nodes WHERE id = ?1 AND project_id = ?2",
            params![node_id, project_id],
            |r| r.get(0),
        )?;
        tx.execute("DELETE FROM node_fts WHERE rowid = ?1", params![seq])?;
        tx.execute("DELETE FROM node_fts_tri WHERE rowid = ?1", params![seq])?;
        tx.execute(
            "DELETE FROM pack_items WHERE node_id = ?1",
            params![node_id],
        )?;
        tx.execute(
            "DELETE FROM nodes WHERE id = ?1 AND project_id = ?2",
            params![node_id, project_id],
        )?;
        Ok(())
    }

    /// Update a node's mutable curatorial fields (GUI inspector). Whether it
    /// holds in every project stays as it is: only `set_everywhere` changes it.
    #[allow(clippy::too_many_arguments)]
    pub fn update_node(
        &self,
        project_id: &str,
        node_id: &str,
        title: Option<&str>,
        content: Option<&str>,
        status: Option<&str>,
        confidence: Option<f64>,
        tags: Option<Vec<String>>,
    ) -> Result<Node> {
        self.update_node_marked(
            project_id, node_id, title, content, status, confidence, tags, None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn update_node_marked(
        &self,
        project_id: &str,
        node_id: &str,
        title: Option<&str>,
        content: Option<&str>,
        status: Option<&str>,
        confidence: Option<f64>,
        tags: Option<Vec<String>>,
        everywhere: Option<bool>,
    ) -> Result<Node> {
        // The whole row is written back, so nobody may change it in between.
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let node = self.get_node_scoped(project_id, node_id)?;
        let title = title.map(collapse_ws).filter(|s| !s.is_empty());
        let content = content
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let status = status
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        let status_final = status.clone().unwrap_or_else(|| node.status.clone());
        validate_status(node.kind, &status_final)?;
        let mut has_trusted_support = false;
        for edge in self.node_edges(project_id, node_id)? {
            if edge.to_id == node_id && edge.relation == "supports" {
                let from = self.get_node_scoped(project_id, &edge.from_id)?;
                if edge.pinned_hash.as_deref() == Some(from.content_hash.as_str())
                    && status_is_trusted_evidence(&from.status)
                    && crate::review::is_approved(&self.conn, &from.id)?
                {
                    has_trusted_support = true;
                    break;
                }
            }
        }
        let has_evidence = node.source_url.is_some() || has_trusted_support;
        if NodeKind::status_requires_evidence(&status_final) && !has_evidence {
            return Err(CortexError::validation(format!(
                "status '{status_final}' requires trusted evidence; add a source or link a verified/retrieved/current node first"
            )));
        }
        if let Some(c) = confidence
            && (!(0.0..=1.0).contains(&c) || !c.is_finite())
        {
            return Err(CortexError::validation(
                "confidence must be between 0 and 1",
            ));
        }
        let title_final = match title {
            Some(t) => {
                if t.chars().count() > MAX_TITLE_CHARS {
                    return Err(CortexError::validation("title too long"));
                }
                let (clean, _) = redact_secrets(&t);
                if clean.chars().count() > MAX_TITLE_CHARS {
                    return Err(CortexError::validation("title too long"));
                }
                clean
            }
            None => node.title.clone(),
        };
        let content_final = match content {
            Some(c) => {
                if c.chars().count() > MAX_CONTENT_CHARS {
                    return Err(CortexError::validation("content too long"));
                }
                let (clean, _) = redact_secrets(&c);
                if clean.chars().count() > MAX_CONTENT_CHARS {
                    return Err(CortexError::validation("content too long"));
                }
                clean
            }
            None => node.content.clone(),
        };
        let mark = crate::everywhere::EVERYWHERE;
        let is_marked = everywhere.unwrap_or(crate::everywhere::is_everywhere(&node));
        let tags_final: Vec<String> = match tags {
            Some(t) => {
                let mut tags: Vec<String> = t
                    .iter()
                    .map(|s| redact_secrets(s.trim()).0.to_lowercase())
                    .filter(|s| !s.is_empty() && s != mark)
                    .collect();
                tags.extend(is_marked.then(|| mark.to_string()));
                if tags.len() > 16 || tags.iter().any(|t| t.chars().count() > 40) {
                    return Err(CortexError::validation(
                        "at most 16 tags of up to 40 characters",
                    ));
                }
                tags
            }
            None => node.tags.clone(),
        };
        let text_changed = title_final != node.title || content_final != node.content;
        if text_changed && NodeKind::status_requires_evidence(&status_final) {
            return Err(CortexError::validation(format!(
                "changing title/content of a '{status_final}' node is not allowed in place with old evidence: first change status to a non-verified value (e.g. 'hypothesis' or 'unverified'), edit, then re-verify with fresh evidence — or record a new node with the new evidence"
            )));
        }
        // A summary somebody wrote stays true as long as the text does.
        let summary_text = match &node.summary {
            Some(summary) if content_final == node.content && !summary.trim().is_empty() => {
                summary.clone()
            }
            _ => short_title(&content_final, 180),
        };
        let content_hash = if title_final == node.title && content_final == node.content {
            node.content_hash.clone()
        } else {
            node_content_hash(node.kind.as_str(), &title_final, &content_final)
        };
        let now = now_ms();
        let project = self.require_project(project_id)?;
        let provenance_json = crate::provenance::compute_provenance(
            project.root_path.as_deref(),
            &format!("{title_final}\n{content_final}"),
            node.file_path.as_deref(),
        )
        .map(|p| serde_json::to_string(&p))
        .transpose()?;
        let valid_to = if status_is_invalid(&status_final) {
            node.valid_to.or(Some(now))
        } else {
            None
        };
        // New content speaks about the file as it is now. A new title alone
        // must not make a stale memory look fresh.
        let rebind = content_final != node.content
            || text_changed && !self.node_file_stale_with_root(project.root_path.as_deref(), &node);
        let file_fingerprint = node
            .file_path
            .as_deref()
            .filter(|_| rebind || node.file_fingerprint.is_none())
            .and_then(|path| {
                crate::provenance::memory_fingerprint(
                    project.root_path.as_deref(),
                    path,
                    &format!("{title_final}\n{content_final}"),
                )
            })
            .or_else(|| node.file_fingerprint.clone());
        let seq: i64 = tx.query_row(
            "SELECT seq FROM nodes WHERE id = ?1 AND project_id = ?2",
            params![node_id, project_id],
            |r| r.get(0),
        )?;
        tx.execute(
            "UPDATE nodes SET title = ?1, content = ?2, summary = ?3, status = ?4, confidence = ?5, tags = ?6, updated_at = ?7, content_hash = ?8, provenance = ?9, valid_to = ?10, file_fingerprint = ?11, meta = json_set(meta, '$.human_edited', json('true')) WHERE id = ?12 AND project_id = ?13",
            params![
                title_final, content_final, summary_text, status_final,
                confidence.unwrap_or(node.confidence.unwrap_or(0.5)),
                serde_json::to_string(&tags_final)?, now, content_hash, provenance_json, valid_to,
                file_fingerprint, node_id, project_id
            ],
        )?;
        tx.execute("DELETE FROM node_fts WHERE rowid = ?1", params![seq])?;
        tx.execute("DELETE FROM node_fts_tri WHERE rowid = ?1", params![seq])?;
        let fts_title = fold_turkish(&title_final);
        let fts_content = fold_turkish(&content_final);
        let fts_summary = fold_turkish(&summary_text);
        tx.execute(
            "INSERT INTO node_fts(rowid, title, content, summary) VALUES (?1, ?2, ?3, ?4)",
            params![seq, &fts_title, &fts_content, &fts_summary],
        )?;
        tx.execute(
            "INSERT INTO node_fts_tri(rowid, title, content, summary) VALUES (?1, ?2, ?3, ?4)",
            params![seq, &fts_title, &fts_content, &fts_summary],
        )?;
        // Re-embed updated text.
        let embed_input: String = format!(
            "{title_final}\n{summary_text}\n{content_final}\n{}",
            tags_final.join(" ")
        )
        .chars()
        .take(12_000)
        .collect();
        let vector = embed_text(&embed_input);
        tx.execute(
            "INSERT INTO embeddings(node_id, model, dim, vector, created_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(node_id) DO UPDATE SET model = excluded.model, dim = excluded.dim, vector = excluded.vector, created_at = excluded.created_at",
            params![node_id, EMBEDDING_MODEL, EMBEDDING_DIM as i64, encode_vec_quantized(&vector), now],
        )?;
        self.touch_project(project_id)?;
        tx.commit()?;
        self.get_node_scoped(project_id, node_id)
    }

    // ---------------------------------------------------------------------
    // Search / retrieval
    // ---------------------------------------------------------------------

    pub fn load_embeddings(&self, project_id: &str) -> Result<HashMap<String, Vec<f32>>> {
        let mut stmt = self.conn.prepare(
            "SELECT e.node_id, e.dim, e.vector FROM embeddings e
             JOIN nodes n ON n.id = e.node_id
             WHERE n.project_id = ?1 AND e.model = ?2 AND e.dim = ?3
               AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = n.id AND ri.state <> 'approved')",
        )?;
        let rows = stmt.query_map(
            params![project_id, EMBEDDING_MODEL, EMBEDDING_DIM as i64],
            |row| {
                let id: String = row.get(0)?;
                let dim: i64 = row.get(1)?;
                let bytes: Vec<u8> = row.get(2)?;
                Ok((id, dim, bytes))
            },
        )?;
        let mut out = HashMap::new();
        for r in rows {
            let (id, dim, bytes) = r?;
            let Ok(dim) = usize::try_from(dim) else {
                continue;
            };
            if let Ok(v) = decode_vec(&bytes, dim) {
                out.insert(id, v);
            }
        }
        Ok(out)
    }

    /// FTS5 BM25 search. Returns node ids ordered best-first. Query tokens are
    /// sanitized and OR-ed so natural-language questions still retrieve.
    pub fn fts_candidates(
        &self,
        project_id: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<String>> {
        let words = self.fts_words(project_id, query);
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let first = words.iter().map(|(_, forms)| &forms[..1]);
        let other = words.iter().map(|(_, forms)| &forms[1..]);
        let terms: Vec<&str> = first.chain(other).flatten().map(String::as_str).collect();
        let match_expr = terms.join(" OR ");
        let mut stmt = self.conn.prepare(
            "SELECT nodes.id, bm25(node_fts) FROM node_fts JOIN nodes ON nodes.seq = node_fts.rowid
             WHERE node_fts MATCH ?1 AND nodes.project_id = ?2
               AND nodes.valid_from <= ?4 AND (nodes.valid_to IS NULL OR nodes.valid_to > ?4)
               AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = nodes.id AND ri.state <> 'approved')
             ORDER BY bm25(node_fts) LIMIT ?3",
        )?;
        let mut scored: Vec<(String, f64)> = stmt
            .query_map(
                params![match_expr, project_id, limit as i64, now_ms()],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)),
            )?
            .collect::<rusqlite::Result<_>>()?;
        scored.retain(|(_, score)| score.is_finite());
        let mut magnitudes: Vec<f64> = scored
            .iter()
            .map(|(_, score)| score.abs())
            .filter(|m| m.is_finite())
            .collect();
        magnitudes.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
        let best = magnitudes.first().copied().unwrap_or(0.0);
        let second = magnitudes.get(1).copied().unwrap_or(best);
        if best > 0.0 && second >= LEXICAL_BM25_DEGENERATE_BELOW {
            let floor = best * LEXICAL_BM25_RELATIVE_FLOOR;
            scored.retain(|(_, score)| score.abs() >= floor);
        }
        Ok(scored.into_iter().map(|(id, _)| id).collect())
    }

    /// The words of a query, each with the search terms that stand for it.
    fn fts_words(&self, project_id: &str, query: &str) -> Vec<(String, Vec<String>)> {
        // A word no memory contains may still be there in another form or in
        // the other language. Words that do match are left alone, so exact
        // queries keep their ranking.
        let turkish = crate::skill_route::looks_turkish(query);
        query_tokens(query)
            .into_iter()
            .map(|word| {
                let mut forms = vec![format!("\"{}\"", word.replace('"', ""))];
                if !self.fts_has_match(project_id, &forms[0]) {
                    forms.extend(crate::skill_route::search_variants(&word, turkish));
                }
                (word, forms)
            })
            .collect()
    }

    /// Those of `ids` that share a single ordinary word with a query of four or
    /// more: "best time to visit Kyoto" and a note about the visit time. An
    /// identifier such as `new_billing` counts as a full match.
    pub(crate) fn weak_matches(
        &self,
        project_id: &str,
        query: &str,
        ids: &[String],
    ) -> Result<HashSet<String>> {
        const MIN_WORDS: usize = 4;
        let words = self.fts_words(project_id, query);
        if words.len() < MIN_WORDS || ids.is_empty() {
            return Ok(HashSet::new());
        }
        let mut shared: HashMap<i64, (&str, usize)> = self
            .conn
            .prepare_cached(
                "SELECT nodes.seq, j.key FROM json_each(?1) j JOIN nodes ON nodes.id = j.value",
            )?
            .query_map([serde_json::to_string(ids)?], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            })?
            .map(|row| row.map(|(seq, at)| (seq, (ids[at as usize].as_str(), 0))))
            .collect::<rusqlite::Result<_>>()?;
        let mut stmt = self
            .conn
            .prepare_cached("SELECT rowid FROM node_fts WHERE node_fts MATCH ?1")?;
        for (word, forms) in &words {
            let identifier = word.contains('_')
                || word.chars().any(char::is_alphabetic)
                    && word.chars().any(|c| c.is_ascii_digit());
            let mut rows = stmt.query([forms.join(" OR ")])?;
            while let Some(row) = rows.next()? {
                if let Some((_, count)) = shared.get_mut(&row.get::<_, i64>(0)?) {
                    *count += if identifier { 2 } else { 1 };
                }
            }
        }
        let weak = shared.into_values().filter(|(_, count)| *count == 1);
        Ok(weak.map(|(id, _)| id.to_string()).collect())
    }

    /// True when a current, visible memory of the project matches `expr`.
    /// Errors count as a match: the query then runs unexpanded.
    fn fts_has_match(&self, project_id: &str, expr: &str) -> bool {
        let found = self
            .conn
            .prepare_cached(
                "SELECT 1 FROM node_fts JOIN nodes ON nodes.seq = node_fts.rowid
                 WHERE node_fts MATCH ?1 AND nodes.project_id = ?2
                   AND nodes.valid_from <= ?3 AND (nodes.valid_to IS NULL OR nodes.valid_to > ?3)
                   AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = nodes.id AND ri.state <> 'approved')
                 LIMIT 1",
            )
            .and_then(|mut stmt| {
                stmt.query_row(params![expr, project_id, now_ms()], |_| Ok(()))
                    .optional()
            });
        !matches!(found, Ok(None))
    }

    /// FTS5 trigram search over folded text. Phase 1 matches query tokens as
    /// substrings (Turkish suffixes, identifiers, fragments) directly from the
    /// trigram index. Longer tokens not found in the phase-1 candidates trigger
    /// a typo fallback: spread trigrams per uncovered token, then keep only
    /// candidates with a word within one edit. Normal searches pay one index
    /// lookup; typo tolerance stays a narrow retry.
    pub fn trigram_candidates(
        &self,
        project_id: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<String>> {
        let tokens: Vec<String> = query_tokens(query)
            .into_iter()
            .filter(|t| t.chars().count() >= 3)
            .collect();
        if tokens.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let exact_expr = tokens
            .iter()
            .map(|t| format!("\"{}\"", t.replace('"', "")))
            .collect::<Vec<_>>()
            .join(" OR ");
        let mut exact = self.trigram_fts_ids(project_id, &exact_expr, limit)?;
        let exact_empty = exact.is_empty();
        retain_bm25_floor(&mut exact);
        let mut out: Vec<String> = exact.into_iter().map(|(id, _)| id).collect();
        let mut seen: std::collections::HashSet<String> = out.iter().cloned().collect();

        let mut covered = vec![false; tokens.len()];
        if !exact_empty {
            let mut text_stmt = self.conn.prepare_cached(
                "SELECT title, content, COALESCE(summary, '') FROM nodes WHERE id = ?1",
            )?;
            for id in out.iter().take(25) {
                let hay = self.trigram_node_text(&mut text_stmt, id)?;
                for (i, token) in tokens.iter().enumerate() {
                    if !covered[i] && hay.contains(token.as_str()) {
                        covered[i] = true;
                    }
                }
                if covered.iter().all(|c| *c) {
                    break;
                }
            }
        }
        let uncovered_chars: Vec<Vec<char>> = tokens
            .iter()
            .enumerate()
            .filter(|(i, t)| !covered[*i] && t.chars().count() >= 5)
            .map(|(_, t)| t.chars().collect())
            .collect();
        if uncovered_chars.is_empty() || out.len() >= limit {
            return Ok(out);
        }
        // Typo fallback: up to four spread trigrams per uncovered token.
        let mut tri_terms: Vec<String> = Vec::new();
        for chars in &uncovered_chars {
            let tris: Vec<String> = chars
                .windows(3)
                .map(|w| w.iter().collect::<String>())
                .collect();
            let take = tris.len().min(4);
            for k in 0..take {
                let idx = if take == 1 {
                    0
                } else {
                    k * (tris.len() - 1) / (take - 1)
                };
                if tri_terms.len() >= 128 {
                    break;
                }
                if !tri_terms.contains(&tris[idx]) {
                    tri_terms.push(tris[idx].clone());
                }
            }
        }
        if tri_terms.is_empty() {
            return Ok(out);
        }
        let tri_expr = tri_terms
            .iter()
            .map(|t| format!("\"{}\"", t.replace('"', "")))
            .collect::<Vec<_>>()
            .join(" OR ");
        let raw = self.trigram_fts_ids(project_id, &tri_expr, limit)?;
        let mut text_stmt = self.conn.prepare_cached(
            "SELECT title, content, COALESCE(summary, '') FROM nodes WHERE id = ?1",
        )?;
        let mut typo: Vec<(String, f64)> = Vec::new();
        for (id, score) in raw {
            if out.len() + typo.len() >= limit {
                break;
            }
            if seen.contains(&id) {
                continue;
            }
            let hay = self.trigram_node_text(&mut text_stmt, &id)?;
            if hay_has_one_edit_word(&hay, &uncovered_chars) {
                typo.push((id, score));
            }
        }
        retain_bm25_floor(&mut typo);
        for (id, _) in typo {
            if seen.insert(id.clone()) {
                out.push(id);
            }
        }
        out.truncate(limit);
        Ok(out)
    }

    fn trigram_fts_ids(
        &self,
        project_id: &str,
        match_expr: &str,
        limit: usize,
    ) -> Result<Vec<(String, f64)>> {
        let mut attempt = 0u32;
        loop {
            let query = (|| -> Result<Vec<(String, f64)>> {
                let mut stmt = self.conn.prepare_cached(
                    "SELECT nodes.id, bm25(node_fts_tri) FROM node_fts_tri JOIN nodes ON nodes.seq = node_fts_tri.rowid
                     WHERE node_fts_tri MATCH ?1 AND nodes.project_id = ?2
                       AND nodes.valid_from <= ?4 AND (nodes.valid_to IS NULL OR nodes.valid_to > ?4)
                       AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = nodes.id AND ri.state <> 'approved')
                     ORDER BY bm25(node_fts_tri) LIMIT ?3",
                )?;
                let rows = stmt.query_map(
                    params![match_expr, project_id, limit as i64, now_ms()],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)),
                )?;
                let mut out = Vec::new();
                for row in rows {
                    let (id, score) = row?;
                    if score.is_finite() {
                        out.push((id, score));
                    }
                }
                Ok(out)
            })();
            match query {
                Ok(rows) => return Ok(rows),
                Err(CortexError::Database(e)) if is_busy_db_error(&e) && attempt < 10 => {
                    sleep_db_backoff(attempt);
                    attempt += 1;
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn trigram_node_text(
        &self,
        stmt: &mut rusqlite::CachedStatement<'_>,
        id: &str,
    ) -> Result<String> {
        let text = stmt
            .query_row([id], |r| {
                Ok(format!(
                    "{}\n{}\n{}",
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?
                ))
            })
            .optional()?
            .unwrap_or_default();
        Ok(fold_turkish(&text))
    }

    /// Reciprocal-rank fusion of candidate lists without score calibration.
    /// Deterministic tie-break by node id keeps ordering stable.
    pub fn rrf_fuse_lists(k: f32, lists: &[&[String]]) -> Vec<String> {
        let k = if k.is_finite() { k.max(1.0) } else { 1.0 };
        let mut totals: HashMap<String, f32> = HashMap::new();
        for list in lists {
            for (idx, id) in list.iter().enumerate() {
                *totals.entry(id.clone()).or_insert(0.0) += 1.0 / (k + (idx + 1) as f32);
            }
        }
        let mut out: Vec<(String, f32)> = totals.into_iter().collect();
        out.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        out.into_iter().map(|(id, _)| id).collect()
    }

    /// Lexical candidates for search/pack. With `retrieval.trigram` off this is
    /// exactly FTS5 BM25. When on, sparse base results (<=1 hit: typo/substring
    /// or no-hit queries) are RRF-fused with the trigram list (top-100 each).
    /// Confident multi-hit BM25 queries keep their existing order, so the
    /// experiment cannot reshuffle the held-out/frozen exact-match baseline.
    pub fn lexical_candidates(&self, project_id: &str, query: &str) -> Result<Vec<String>> {
        let fts = self.fts_candidates(project_id, query, 250)?;
        if !self.setting_bool("retrieval.trigram") || fts.len() > 1 {
            return Ok(fts);
        }
        let tri = self
            .trigram_candidates(project_id, query, 100)?
            .into_iter()
            .take(100)
            .collect::<Vec<_>>();
        let fts_top = fts.into_iter().take(100).collect::<Vec<_>>();
        let k = self.setting_int("retrieval.rrf_k").clamp(1, 1000) as f32;
        Ok(Self::rrf_fuse_lists(k, &[&fts_top, &tri]))
    }

    /// Reciprocal Rank Fusion normalized to [0, 1] (both rank-1 gives 1.0).
    pub fn rrf_normalized(k: f32, lex_rank: Option<usize>, sem_rank: Option<usize>) -> f32 {
        let k = if k.is_finite() { k.max(1.0) } else { 1.0 };
        let mut total = 0.0f32;
        if let Some(r) = lex_rank {
            total += 1.0 / (k + r as f32);
        }
        if let Some(r) = sem_rank {
            total += 1.0 / (k + r as f32);
        }
        let max = 2.0 / (k + 1.0);
        (total / max).clamp(0.0, 1.0)
    }

    pub fn hybrid_search(
        &self,
        project_id: &str,
        query: &str,
        kind: Option<NodeKind>,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        let project = self.require_project(project_id)?;
        let root_path = project.root_path;
        let query = query.trim();
        if query.is_empty() {
            return Err(CortexError::invalid("query must not be empty"));
        }
        if query.chars().count() > MAX_QUERY_CHARS {
            return Err(CortexError::invalid(format!(
                "query too long (max {MAX_QUERY_CHARS} chars)"
            )));
        }
        let limit = limit.clamp(1, MAX_SEARCH_LIMIT);
        let rrf_enabled = self.setting_bool("retrieval.rrf");
        let rrf_k = self.setting_int("retrieval.rrf_k").clamp(1, 1000) as f32;
        let qvec = embed_text(query);
        let fts_ids = self.lexical_candidates(project_id, query)?;
        let fts_len = fts_ids.len();
        let mut lexical: HashMap<&str, f32> = HashMap::new();
        let mut lex_ranks: HashMap<&str, usize> = HashMap::new();
        for (idx, id) in fts_ids.iter().enumerate() {
            let score = if fts_len <= 1 {
                1.0
            } else {
                1.0 - (idx as f32 / (fts_len - 1) as f32) * 0.7
            };
            lexical.insert(id.as_str(), score);
            lex_ranks.insert(id.as_str(), idx + 1);
        }
        // Stream lightweight rows + raw (quantized) embedding blobs; score the
        // blob directly without decoding to Vec<f32> or loading full nodes.
        let mut raw: Vec<(String, f32, f32)> = Vec::new();
        let now = now_ms();
        if let Some(want_kind) = kind {
            let mut stmt = self.conn.prepare(
                "SELECT n.id, n.kind, e.dim, e.vector FROM nodes n
                 LEFT JOIN embeddings e ON e.node_id = n.id AND e.model = ?3 AND e.dim = ?4
                 WHERE n.project_id = ?1 AND n.valid_from <= ?2
                   AND (n.valid_to IS NULL OR n.valid_to > ?2)
                   AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = n.id AND ri.state <> 'approved')",
            )?;
            let rows = stmt.query_map(
                params![project_id, now, EMBEDDING_MODEL, EMBEDDING_DIM as i64],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<i64>>(2)?,
                        r.get::<_, Option<Vec<u8>>>(3)?,
                    ))
                },
            )?;
            for row in rows {
                let (id, kind_str, dim, blob) = row?;
                if NodeKind::parse(&kind_str).ok() != Some(want_kind) {
                    continue;
                }
                let sem = match (dim, blob.as_deref()) {
                    (Some(d), Some(b)) if d > 0 => cosine_query_blob(&qvec, b, d as usize)
                        .map(|v| v.clamp(-1.0, 1.0).max(0.0))
                        .unwrap_or(0.0),
                    _ => 0.0,
                };
                let lex = *lexical.get(id.as_str()).unwrap_or(&0.0);
                if lex <= 0.0 && sem < SEMANTIC_ONLY_MIN {
                    continue;
                }
                raw.push((id, lex, sem));
            }
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT n.id, e.dim, e.vector FROM nodes n
                 LEFT JOIN embeddings e ON e.node_id = n.id AND e.model = ?3 AND e.dim = ?4
                 WHERE n.project_id = ?1 AND n.valid_from <= ?2
                   AND (n.valid_to IS NULL OR n.valid_to > ?2)
                   AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = n.id AND ri.state <> 'approved')",
            )?;
            let rows = stmt.query_map(
                params![project_id, now, EMBEDDING_MODEL, EMBEDDING_DIM as i64],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<i64>>(1)?,
                        r.get::<_, Option<Vec<u8>>>(2)?,
                    ))
                },
            )?;
            for row in rows {
                let (id, dim, blob) = row?;
                let sem = match (dim, blob.as_deref()) {
                    (Some(d), Some(b)) if d > 0 => cosine_query_blob(&qvec, b, d as usize)
                        .map(|v| v.clamp(-1.0, 1.0).max(0.0))
                        .unwrap_or(0.0),
                    _ => 0.0,
                };
                let lex = *lexical.get(id.as_str()).unwrap_or(&0.0);
                if lex <= 0.0 && sem < SEMANTIC_ONLY_MIN {
                    continue;
                }
                raw.push((id, lex, sem));
            }
        }
        let mut scored: Vec<(String, f32, f32, f32)> = Vec::with_capacity(raw.len());
        if rrf_enabled {
            let mut order: Vec<usize> = (0..raw.len())
                .filter(|&i| raw[i].2 >= SEMANTIC_ONLY_MIN)
                .collect();
            order.sort_by(|&a, &b| {
                raw[b]
                    .2
                    .partial_cmp(&raw[a].2)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| raw[a].0.cmp(&raw[b].0))
            });
            let mut sem_ranks: HashMap<String, usize> = HashMap::new();
            for (idx, &i) in order.iter().enumerate() {
                sem_ranks.insert(raw[i].0.clone(), idx + 1);
            }
            for (id, lex, sem) in raw {
                let lr = lex_ranks.get(id.as_str()).copied();
                let sr = sem_ranks.get(&id).copied();
                let score = Self::rrf_normalized(rrf_k, lr, sr);
                scored.push((id, score, lex, sem));
            }
        } else {
            for (id, lex, sem) in raw {
                let score = (0.45 * lex + 0.55 * sem).clamp(0.0, 1.0);
                scored.push((id, score, lex, sem));
            }
        }
        scored.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        if let Some(question) = crate::question::classify(query) {
            // The kinds that answer the question go first, when their words
            // match and they are at least half as good as the best hit.
            scored.truncate((limit * 3).max(20));
            let floor = scored.first().map_or(0.0, |h| h.1 / 2.0);
            let mut stmt = self
                .conn
                .prepare_cached("SELECT kind FROM nodes WHERE id = ?1")?;
            let mut wanted = HashSet::new();
            for (id, score, lexical, _) in &scored {
                let kind: String = stmt.query_row([id], |r| r.get(0))?;
                if *lexical > 0.0
                    && *score >= floor
                    && NodeKind::parse(&kind).is_ok_and(|k| question.answered_by(k))
                {
                    wanted.insert(id.clone());
                }
            }
            scored.sort_by_key(|h| !wanted.contains(&h.0)); // stable
        }
        scored.truncate(limit);
        let mut hits = Vec::with_capacity(scored.len());
        let mut stale_cache: HashMap<(String, String), bool> = HashMap::new();
        for (id, score, lexical, semantic) in scored {
            if let Ok(node) = self.get_node_scoped(project_id, &id) {
                let stale = match (node.file_path.as_deref(), node.file_fingerprint.as_deref()) {
                    (Some(fp), Some(stored)) => {
                        let key = (fp.to_string(), stored.to_string());
                        let changed = *stale_cache.entry(key).or_insert_with(|| {
                            self.linked_file_changed(root_path.as_deref(), fp, stored)
                        });
                        changed.then_some(true)
                    }
                    _ => None,
                };
                hits.push(SearchHit {
                    node,
                    score,
                    lexical,
                    semantic,
                    stale,
                });
            }
        }
        Ok(hits)
    }

    /// Record a context pack for savings analytics. Returns generated id.
    #[allow(clippy::too_many_arguments)]
    pub fn record_context_pack(
        &self,
        project_id: &str,
        id: &str,
        task: &str,
        budget_tokens: usize,
        tokens_est: usize,
        naive_tokens_est: usize,
        items: &[(Option<String>, String, usize, f64)],
    ) -> Result<()> {
        let (task_clean, _) = redact_secrets(task);
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO context_packs(id, project_id, task, budget_tokens, tokens_est, naive_tokens_est, items_count, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                id,
                project_id,
                truncate_chars(&task_clean, 500),
                budget_tokens as i64,
                tokens_est as i64,
                naive_tokens_est as i64,
                items.len() as i64,
                now_ms()
            ],
        )?;
        for (node_id, section, tokens, score) in items {
            let score = if score.is_finite() { *score } else { 0.0 };
            tx.execute(
                "INSERT INTO pack_items(pack_id, node_id, section, tokens_est, score) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, node_id, section, *tokens as i64, score],
            )?;
        }
        self.touch_project(project_id)?;
        tx.commit()?;
        Ok(())
    }

    pub fn list_context_packs(&self, project_id: &str, limit: usize) -> Result<Vec<Value>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, task, budget_tokens, tokens_est, naive_tokens_est, items_count, created_at
             FROM context_packs WHERE project_id = ?1 ORDER BY created_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![project_id, limit as i64], |r| {
            Ok(serde_json::json!({
                "id": r.get::<_, String>(0)?,
                "task": r.get::<_, String>(1)?,
                "budgetTokens": r.get::<_, i64>(2)?,
                "tokensEst": r.get::<_, i64>(3)?,
                "naiveTokensEst": r.get::<_, i64>(4)?,
                "itemsCount": r.get::<_, i64>(5)?,
                "createdAt": r.get::<_, i64>(6)?,
            }))
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    // ---------------------------------------------------------------------
    // Stats
    // ---------------------------------------------------------------------

    pub fn stats(&self, project_id: &str) -> Result<ProjectStats> {
        self.require_project(project_id)?;
        let total_edges: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM edges e WHERE e.project_id = ?1
             AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = e.from_id AND ri.state <> 'approved')
             AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = e.to_id AND ri.state <> 'approved')",
            params![project_id],
            |r| r.get(0),
        )?;

        // One scan of `nodes` grouped by (kind, status) so we can derive
        // total_nodes, by_kind, by_status, claims_total and claims_verified.
        let mut total_nodes = 0i64;
        let mut by_kind = BTreeMap::new();
        let mut by_status = BTreeMap::new();
        let mut claims_total = 0i64;
        let mut claims_verified = 0i64;
        {
            let mut stmt = self.conn.prepare(
                // The same rule as `node_has_trusted_support`: a link alone is not proof.
                "SELECT kind, status, COUNT(*), SUM(status = 'verified' AND kind IN ('claim','fact') AND EXISTS (
                     SELECT 1 FROM edges e JOIN nodes n ON n.id = e.from_id
                     WHERE e.project_id = nodes.project_id AND e.to_id = nodes.id
                       AND e.relation = 'supports' AND e.pinned_hash = n.content_hash
                       AND n.status IN ('verified','derived','accepted','confirmed','retrieved','current')
                       AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = n.id AND ri.state <> 'approved')))
                 FROM nodes WHERE project_id = ?1
                 AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = nodes.id AND ri.state <> 'approved')
                 GROUP BY kind, status",
            )?;
            let rows = stmt.query_map(params![project_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })?;
            for r in rows {
                let (kind_str, status_str, cnt, proven) = r?;
                total_nodes += cnt;
                *by_kind.entry(kind_str.clone()).or_insert(0i64) += cnt;
                *by_status.entry(status_str.clone()).or_insert(0i64) += cnt;
                if kind_str == "claim" || kind_str == "fact" {
                    claims_total += cnt;
                    claims_verified += proven;
                }
            }
        }
        let (context_packs, context_tokens_served, context_tokens_naive): (i64, i64, i64) =
            self.conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(tokens_est),0), COALESCE(SUM(naive_tokens_est),0)
                 FROM context_packs WHERE project_id = ?1",
                params![project_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
        let checkpoints: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM checkpoints WHERE project_id = ?1",
            params![project_id],
            |r| r.get(0),
        )?;
        let (verifications, verifications_failed): (i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(CASE WHEN result != 'pass'
                 AND COALESCE(notes, '') NOT LIKE 'no evidence: %' THEN 1 ELSE 0 END),0)
             FROM verifications WHERE project_id = ?1",
            params![project_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let db_bytes = std::fs::metadata(&self.paths.db_path)
            .map(|m| m.len())
            .unwrap_or(0);

        Ok(ProjectStats {
            project_id: project_id.to_string(),
            total_nodes,
            total_edges,
            by_kind,
            by_status,
            claims_total,
            claims_verified,
            context_packs,
            context_tokens_served,
            context_tokens_naive,
            checkpoints,
            verifications,
            verifications_failed,
            db_bytes,
        })
    }
}

fn row_to_project(row: &Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        id: row.get(0)?,
        name: row.get(1)?,
        root_path: row.get(2)?,
        created_at: row.get(3)?,
        updated_at: row.get(4)?,
    })
}

fn row_to_edge(row: &Row<'_>) -> rusqlite::Result<Edge> {
    Ok(Edge {
        id: row.get(0)?,
        project_id: row.get(1)?,
        from_id: row.get(2)?,
        to_id: row.get(3)?,
        relation: row.get(4)?,
        weight: row.get(5)?,
        note: row.get(6)?,
        created_at: row.get(7)?,
        pinned_hash: row.get(8)?,
    })
}

pub(crate) fn node_content_hash(kind: &str, title: &str, content: &str) -> String {
    full_hash(
        format!(
            "{}\n{}\n{}",
            kind,
            collapse_ws(&fold_turkish(title)),
            collapse_ws(&fold_turkish(content))
        )
        .as_bytes(),
    )
}

fn legacy_node_content_hash(kind: &str, title: &str, content: &str) -> String {
    full_hash(
        format!(
            "{}\n{}\n{}",
            kind,
            collapse_ws(&title.to_lowercase()),
            collapse_ws(&content.to_lowercase())
        )
        .as_bytes(),
    )
}

/// Status of a node that may serve as trusted evidence for a verified/derived
/// claim. Hypotheses, unverified notes, refuted/rejected items and stale or
/// suspicious sources cannot verify another claim.
pub fn status_is_trusted_evidence(status: &str) -> bool {
    matches!(
        status,
        "verified" | "derived" | "accepted" | "confirmed" | "retrieved" | "current"
    )
}

pub fn validate_source_url(raw: &str) -> Result<String> {
    if raw.chars().count() > 2048 {
        return Err(CortexError::validation(
            "source_url too long (max 2048 chars)",
        ));
    }
    let parsed = url::Url::parse(raw).map_err(|_| {
        CortexError::validation("source_url must be a valid absolute http/https URL")
    })?;
    match parsed.scheme() {
        "http" | "https" => {}
        _ => return Err(CortexError::validation("source_url must use http or https")),
    }
    if parsed.host_str().unwrap_or("").is_empty() {
        return Err(CortexError::validation("source_url must include a host"));
    }
    Ok(parsed.to_string())
}

/// Normalize slashes and drop a Windows verbatim prefix (`\\?\` / `//?/`).
fn normalize_slashes(raw: &str) -> String {
    let s = raw.trim().replace('\\', "/");
    if let Some(rest) = s.strip_prefix("//?/UNC/") {
        format!("//{rest}")
    } else if let Some(rest) = s.strip_prefix("//?/") {
        rest.to_string()
    } else {
        s
    }
}

fn fs_native_path(path: &str) -> String {
    #[cfg(windows)]
    {
        path.replace('/', "\\")
    }
    #[cfg(not(windows))]
    {
        path.to_string()
    }
}

/// Resolve an existing absolute path (or its existing parent directory) so
/// filesystem aliases such as Windows 8.3 short names and symlinks compare
/// against the canonical project root. Returns a slash-normalized path.
fn resolve_absolute_for_compare(path: &str) -> Option<String> {
    if let Ok(canon) = std::fs::canonicalize(fs_native_path(path)) {
        return Some(normalize_slashes(&canon.to_string_lossy()));
    }
    let p = std::path::Path::new(path);
    let parent = p.parent()?;
    let name = p.file_name()?;
    if name.is_empty() {
        return None;
    }
    let parent_path = normalize_slashes(&parent.to_string_lossy());
    let parent_canon = std::fs::canonicalize(fs_native_path(&parent_path)).ok()?;
    let full = parent_canon.join(name);
    Some(normalize_slashes(&full.to_string_lossy()))
}

pub fn normalize_file_path(raw: &str, project_root: Option<&str>) -> Result<String> {
    if raw.contains('\0') {
        return Err(CortexError::invalid("file_path contains NUL byte"));
    }
    if raw.chars().count() > 1024 {
        return Err(CortexError::invalid("file_path too long (max 1024 chars)"));
    }
    let path_original = normalize_slashes(raw);
    let is_abs = path_original.starts_with('/')
        || (path_original.len() >= 2
            && path_original.as_bytes()[0].is_ascii_alphabetic()
            && path_original.as_bytes()[1] == b':');
    // For an existing absolute path resolve filesystem aliases first (e.g.
    // Windows `RUNNER~1` short names) so a path inside the workspace is not
    // rejected merely because its spelling differs from the canonical root.
    let (path, root_override) = if is_abs && project_root.is_some() {
        match resolve_absolute_for_compare(&path_original) {
            Some(resolved) => {
                let resolved_root = project_root
                    .map(normalize_slashes)
                    .and_then(|r| std::fs::canonicalize(fs_native_path(&r)).ok())
                    .map(|p| normalize_slashes(&p.to_string_lossy()));
                (resolved, resolved_root)
            }
            None => (path_original.clone(), None),
        }
    } else {
        (path_original.clone(), None)
    };
    let rel: String = if let Some(root) = project_root {
        let root_norm = match &root_override {
            Some(r) => r.clone(),
            None => normalize_slashes(root),
        };
        let root_trim = root_norm.trim_end_matches('/');
        // Case-insensitive comparison with identical byte length on Windows; exact elsewhere.
        let path_cmp = if cfg!(windows) {
            path.to_ascii_lowercase()
        } else {
            path.clone()
        };
        let root_cmp = if cfg!(windows) {
            root_trim.to_ascii_lowercase()
        } else {
            root_trim.to_string()
        };
        if path_cmp == root_cmp {
            return Err(CortexError::validation(
                "file_path must point to a file, not the project root",
            ));
        }
        if root_trim.is_empty() && path.starts_with('/') {
            path.trim_start_matches('/').to_string()
        } else if path_cmp.starts_with(&(root_cmp + "/")) {
            // Byte length is preserved by the normalisation above, so slicing the
            // original path keeps its original casing.
            let start = root_trim.len() + 1;
            if start <= path.len() {
                path[start..].to_string()
            } else {
                return Err(CortexError::validation(
                    "file_path must point to a file inside the project workspace",
                ));
            }
        } else if is_abs {
            return Err(CortexError::validation(
                "absolute file_path must be inside the project workspace",
            ));
        } else {
            path.clone()
        }
    } else {
        if is_abs {
            return Err(CortexError::validation(
                "file_path must be relative to the project workspace",
            ));
        }
        path.clone()
    };
    if rel.starts_with('/')
        || (rel.len() >= 2 && rel.as_bytes()[0].is_ascii_alphabetic() && rel.as_bytes()[1] == b':')
    {
        return Err(CortexError::validation(
            "file_path must be relative to the project workspace",
        ));
    }
    let mut parts = Vec::new();
    for comp in rel.split('/') {
        if comp.is_empty() || comp == "." {
            continue;
        }
        if comp == ".." {
            return Err(CortexError::security(format!(
                "file_path must not contain '..': {raw}"
            )));
        }
        if comp.contains('\0') {
            return Err(CortexError::invalid("file_path contains NUL byte"));
        }
        if cfg!(windows)
            && let Some(reason) = crate::util::windows_component_invalid(comp)
        {
            return Err(CortexError::security(format!(
                "file_path contains a Windows-invalid component ({reason}): {comp}"
            )));
        }
        parts.push(comp);
    }
    if parts.is_empty() {
        return Err(CortexError::validation("file_path is empty"));
    }
    Ok(parts.join("/"))
}

fn default_importance(kind: NodeKind, status: &str) -> f64 {
    let base: f64 = match kind {
        NodeKind::Decision => 0.75,
        NodeKind::DeadEnd => 0.8,
        NodeKind::Claim | NodeKind::Fact => 0.65,
        NodeKind::Source => 0.6,
        NodeKind::Task => 0.65,
        NodeKind::Idea => 0.55,
        NodeKind::File | NodeKind::Symbol => 0.55,
        NodeKind::Note => 0.45,
    };
    if matches!(status, "verified" | "confirmed" | "accepted" | "validated") {
        (base + 0.05).min(1.0)
    } else {
        base
    }
}

fn redact_json(value: &mut Value, changed: &mut bool) {
    match value {
        Value::String(s) => {
            let (clean, r) = redact_secrets(s);
            if r {
                *s = clean;
                *changed = true;
            }
        }
        Value::Array(items) => {
            for v in items {
                redact_json(v, changed);
            }
        }
        Value::Object(map) => {
            for (_, v) in map.iter_mut() {
                redact_json(v, changed);
            }
        }
        _ => {}
    }
}

/// True when any word in folded text is within one edit (insert/delete/
/// substitute/adjacent transpose) of a longer query token. This is the typo
/// fallback precision guard for trigram candidates.
fn hay_has_one_edit_word(folded_hay: &str, long_token_chars: &[Vec<char>]) -> bool {
    if long_token_chars.is_empty() {
        return false;
    }
    for word in folded_hay.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
        if word.len() < 3 {
            continue;
        }
        let wlen = if word.is_ascii() {
            word.len()
        } else {
            word.chars().count()
        };
        if !long_token_chars
            .iter()
            .any(|tc| wlen.abs_diff(tc.len()) <= 1)
        {
            continue;
        }
        let wchars: Vec<char> = word.chars().collect();
        for tc in long_token_chars {
            if wchars == *tc {
                return true;
            }
            if wchars.len().abs_diff(tc.len()) <= 1 && within_one_edit_chars(&wchars, tc) {
                return true;
            }
        }
    }
    false
}

fn within_one_edit_chars(x: &[char], y: &[char]) -> bool {
    if x == y {
        return true;
    }
    let (n, m) = (x.len(), y.len());
    if n.abs_diff(m) > 1 {
        return false;
    }
    let mut i = 0usize;
    while i < n && i < m && x[i] == y[i] {
        i += 1;
    }
    if n == m {
        if x[i + 1..] == y[i + 1..] {
            return true;
        }
        i + 1 < n && x[i] == y[i + 1] && x[i + 1] == y[i] && x[i + 2..] == y[i + 2..]
    } else if n > m {
        x[i + 1..] == y[i..]
    } else {
        y[i + 1..] == x[i..]
    }
}

fn retain_bm25_floor(scored: &mut Vec<(String, f64)>) {
    let mut magnitudes: Vec<f64> = scored.iter().map(|(_, s)| s.abs()).collect();
    magnitudes.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    let best = magnitudes.first().copied().unwrap_or(0.0);
    let second = magnitudes.get(1).copied().unwrap_or(best);
    if best > 0.0 && second >= LEXICAL_BM25_DEGENERATE_BELOW {
        let floor = best * LEXICAL_BM25_RELATIVE_FLOOR;
        scored.retain(|(_, score)| score.abs() >= floor);
    }
}

/// Fold Turkish dotted/dotless i variants (and any combining U+0307 left by
/// lowercasing `İ`) to ASCII `i`, and lowercase the text. Used for both the
/// Rust query tokenizer and FTS index rows so `kullanici` ↔ `kullanıcı` and
/// `istanbul` ↔ `İSTANBUL` overlap without a schema change.
pub fn fold_turkish(text: &str) -> String {
    // ASCII fast path: no Turkish-specific letters means we only need to
    // lowercase. Skip per-char matching and combining-mark filtering entirely.
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    // If no Turkish-specific letters appear in the source, just lowercase.
    if !text.chars().any(|c| matches!(c, 'ı' | 'İ' | '\u{0307}')) {
        return text.to_lowercase();
    }
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            'ı' | 'İ' => out.push('i'),
            '\u{0307}' => {}
            other => {
                for lc in other.to_lowercase() {
                    if lc != '\u{0307}' {
                        out.push(lc);
                    }
                }
            }
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QueryLang {
    English,
    Turkish,
    Spanish,
    German,
    French,
    Portuguese,
    Italian,
    Russian,
    Arabic,
    Other,
}

/// Query tokens for memory/skill retrieval: lowercased/folded, deduplicated,
/// language-gated stopword filtering (English defaults; Turkish/Spanish/German/
/// French/Portuguese/Italian/Russian/Arabic function words only when detected).
pub fn query_tokens(query: &str) -> Vec<String> {
    let folded = fold_turkish(query);
    let lang = detect_query_language(query);
    if lang == QueryLang::Turkish {
        // "when"; `zaman` alone stays, as in `zaman aşımı`.
        return tokenize_query(&folded.replace("ne zaman", " "), Some(lang));
    }
    tokenize_query(&folded, Some(lang))
}

/// Main checkout of the linked git worktree at `root`, or `None` when `root`
/// is not one. The link must hold in both directions, as git writes it: a
/// `.git` file from an unpacked archive must not open another project's memory.
pub(crate) fn main_checkout(root: &Path) -> Option<PathBuf> {
    let read = |path: &Path| {
        let meta = std::fs::symlink_metadata(path).ok()?;
        (meta.is_file() && meta.len() <= 4096)
            .then(|| std::fs::read_to_string(path).ok())
            .flatten()
    };
    let dot_git = root.join(".git");
    let link = read(&dot_git)?;
    // `join` keeps an absolute path and resolves git's relative worktrees.
    let admin = canonicalize_path(&root.join(link.strip_prefix("gitdir:")?.trim())).ok()?;
    let back = canonicalize_path(&admin.join(read(&admin.join("gitdir"))?.trim())).ok()?;
    if back != canonicalize_path(&dot_git).ok()? {
        return None;
    }
    let common = canonicalize_path(&admin.join(read(&admin.join("commondir"))?.trim())).ok()?;
    (common.file_name()? == ".git" && admin.starts_with(common.join("worktrees")))
        .then(|| common.parent().map(Path::to_path_buf))
        .flatten()
}

/// Code identifiers such as `it`, `is`, `in`, `or`, `at` are real symbol names:
/// keep stopwords and `_`/digit tokens for `code search`.
pub fn query_tokens_code(query: &str) -> Vec<String> {
    tokenize_query(&fold_turkish(query), None)
}

fn tokenize_query(folded: &str, lang: Option<QueryLang>) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let turkish = lang == Some(QueryLang::Turkish);
    let mut chars = folded.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch.is_alphanumeric() || ch == '_' {
            current.push(ch);
        } else if !current.is_empty() {
            push_token(&mut current, &mut tokens, lang);
            // `Stripe'ın`, `API'de`: the ending would match the English "in".
            if turkish && matches!(ch, '\'' | '’') {
                while chars.next_if(|c| c.is_alphabetic()).is_some() {}
            }
        }
    }
    push_token(&mut current, &mut tokens, lang);
    tokens.truncate(24);
    tokens
}

fn push_token(current: &mut String, tokens: &mut Vec<String>, lang: Option<QueryLang>) {
    let tok = std::mem::take(current);
    if tok.chars().count() < 2 || tokens.contains(&tok) {
        return;
    }
    let codeish = tok.contains('_') || tok.chars().any(|c| c.is_ascii_digit());
    if !codeish
        && let Some(lang) = lang
        && is_stopword_for(lang, &tok)
    {
        return;
    }
    tokens.push(tok);
}

fn is_stopword_for(lang: QueryLang, token: &str) -> bool {
    match lang {
        QueryLang::English => is_english_stopword(token),
        QueryLang::Turkish => is_turkish_stopword(token),
        QueryLang::Spanish => is_spanish_stopword(token),
        QueryLang::German => is_german_stopword(token),
        QueryLang::French => is_french_stopword(token),
        QueryLang::Portuguese => is_portuguese_stopword(token),
        QueryLang::Italian => is_italian_stopword(token),
        QueryLang::Russian => is_russian_stopword(token),
        QueryLang::Arabic => is_arabic_stopword(token),
        QueryLang::Other => false,
    }
}

fn is_cyrillic(c: char) -> bool {
    matches!(
        c as u32,
        0x0400..=0x052F | 0x2DE0..=0x2DFF | 0xA640..=0xA69F
    )
}

fn is_arabic_script(c: char) -> bool {
    matches!(
        c as u32,
        0x0600..=0x06FF
            | 0x0750..=0x077F
            | 0x08A0..=0x08FF
            | 0xFB50..=0xFDFF
            | 0xFE70..=0xFEFF
    )
}

fn is_latin_char(c: char) -> bool {
    c.is_ascii()
        || matches!(
            c as u32,
            0x00C0..=0x024F
                | 0x1E00..=0x1EFF
                | 0x2C60..=0x2C7F
                | 0xA720..=0xA7FF
                | 0xAB30..=0xAB6F
                | 0x0300..=0x036F
        )
}

/// Deterministic, cheap query-language detector. Scripts are checked first so
/// ASCII English/code can never trigger a Latin-list rule; Latin languages need
/// at least two exclusive marker hits and a clear argmax, otherwise English is
/// the safe fallback. Unknown scripts (Japanese/Chinese/Korean/Hindi/etc.) get
/// `Other`, which skips the English stopword list instead of corrupting them.
fn detect_query_language(text: &str) -> QueryLang {
    if text.chars().any(is_cyrillic) {
        return QueryLang::Russian;
    }
    if text.chars().any(is_arabic_script) {
        return QueryLang::Arabic;
    }
    if text.chars().any(|c| c.is_alphabetic() && !is_latin_char(c)) {
        return QueryLang::Other;
    }
    if crate::util::is_turkish_text(text) {
        return QueryLang::Turkish;
    }
    let lower = text.to_lowercase();
    // Each word counts once: "How do I do this" is not Portuguese.
    let words: HashSet<&str> = lower
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| w.chars().count() >= 2)
        .collect();
    let score =
        |markers: &[&str]| -> usize { words.iter().filter(|w| markers.contains(w)).count() };
    let candidates = [
        (QueryLang::Spanish, score(ES_MARKERS)),
        (QueryLang::German, score(DE_MARKERS)),
        (QueryLang::French, score(FR_MARKERS)),
        (QueryLang::Portuguese, score(PT_MARKERS)),
        (QueryLang::Italian, score(IT_MARKERS)),
    ];
    let mut best = 0usize;
    let mut second = 0usize;
    let mut best_lang = QueryLang::English;
    for (lang, hits) in candidates {
        if hits > best {
            second = best;
            best = hits;
            best_lang = lang;
        } else if hits > second {
            second = hits;
        }
    }
    if best >= 2 && best > second {
        best_lang
    } else {
        QueryLang::English
    }
}

const ES_MARKERS: &[&str] = &[
    "el",
    "los",
    "las",
    "del",
    "al",
    "pero",
    "porque",
    "cuando",
    "donde",
    "desde",
    "hasta",
    "muy",
    "también",
    "tambien",
    "puede",
    "pueden",
    "está",
    "están",
    "estan",
    "fue",
    "hola",
    "gracias",
    "cómo",
    "cuál",
    "cual",
    "esos",
    "esas",
    "nuestro",
    "nuestra",
    "quiero",
    "necesito",
    "tengo",
    "tienen",
    "hacer",
    "preferencias",
    "guardan",
    "datos",
    "locales",
    "oscuro",
    "dónde",
    "cuáles",
    "mañana",
    "buenos",
    "buenas",
    "días",
    "ayuda",
    "archivo",
    "configuración",
    "configuracion",
    "aplicación",
    "aplicacion",
    "página",
    "pagina",
    "guardar",
    "eliminar",
    "buscar",
    "crear",
    "incluyen",
];
const DE_MARKERS: &[&str] = &[
    "ein",
    "eine",
    "einen",
    "einem",
    "einer",
    "und",
    "oder",
    "aber",
    "nicht",
    "mit",
    "für",
    "von",
    "zu",
    "zum",
    "zur",
    "im",
    "ist",
    "sind",
    "werden",
    "wird",
    "kann",
    "können",
    "konnen",
    "müssen",
    "mussen",
    "auf",
    "aus",
    "bei",
    "nach",
    "über",
    "unter",
    "vor",
    "durch",
    "gegen",
    "ohne",
    "als",
    "auch",
    "noch",
    "nur",
    "sehr",
    "wie",
    "wer",
    "wo",
    "wann",
    "warum",
    "welche",
    "welcher",
    "welches",
    "mein",
    "meine",
    "dein",
    "deine",
    "bitte",
    "danke",
    "einstellungen",
    "benutzer",
    "gespeichert",
    "lokalen",
    "lokale",
    "dunkles",
    "umfassen",
    "diese",
    "dieser",
    "dieses",
    "diesen",
    "diesem",
    "jede",
    "jeder",
    "jedes",
    "kannst",
    "möchte",
    "mochte",
    "soll",
    "sollen",
    "muss",
    "darf",
    "dürfen",
    "durfen",
    "haben",
    "habe",
    "hast",
    "gibt",
    "geben",
    "gemacht",
    "verwendet",
    "verwenden",
    "ich",
    "du",
    "wir",
    "ihr",
];
const FR_MARKERS: &[&str] = &[
    "les",
    "des",
    "du",
    "une",
    "et",
    "ou",
    "mais",
    "ne",
    "pas",
    "avec",
    "pour",
    "dans",
    "sur",
    "sous",
    "entre",
    "vers",
    "chez",
    "sans",
    "par",
    "au",
    "aux",
    "ce",
    "cet",
    "cette",
    "ces",
    "qui",
    "quoi",
    "dont",
    "où",
    "quand",
    "pourquoi",
    "je",
    "tu",
    "il",
    "elle",
    "nous",
    "vous",
    "ils",
    "elles",
    "mon",
    "ma",
    "mes",
    "ton",
    "ta",
    "tes",
    "notre",
    "votre",
    "leur",
    "leurs",
    "est",
    "sont",
    "était",
    "etait",
    "être",
    "etre",
    "avoir",
    "fait",
    "font",
    "peut",
    "peuvent",
    "doit",
    "doivent",
    "très",
    "tres",
    "moins",
    "merci",
    "bonjour",
    "préférences",
    "utilisateur",
    "stockées",
    "stockees",
    "locales",
    "thème",
    "theme",
    "sombre",
    "tableau",
    "bord",
    "incluent",
    "fichier",
    "fichiers",
    "enregistrer",
    "rechercher",
    "créer",
    "creer",
    "supprimer",
    "configurer",
    "paramètres",
    "parametres",
    "utilisateurs",
    "données",
    "donnees",
];
const PT_MARKERS: &[&str] = &[
    "do",
    "da",
    "dos",
    "das",
    "em",
    "um",
    "uma",
    "uns",
    "umas",
    "não",
    "nao",
    "são",
    "sao",
    "está",
    "estão",
    "estao",
    "também",
    "tambem",
    "muito",
    "muita",
    "muitos",
    "muitas",
    "mais",
    "menos",
    "onde",
    "quando",
    "porque",
    "mas",
    "ou",
    "com",
    "sem",
    "sobre",
    "entre",
    "até",
    "depois",
    "antes",
    "agora",
    "aqui",
    "ali",
    "obrigado",
    "obrigada",
    "olá",
    "ola",
    "preferências",
    "usuário",
    "armazenadas",
    "configurações",
    "configuracoes",
    "dados",
    "escuro",
    "painel",
    "banco",
    "locais",
    "incluem",
    "podem",
    "pode",
    "deve",
    "devem",
    "ser",
    "ter",
    "tem",
    "têm",
    "temos",
    "sou",
    "somos",
    "estou",
    "estamos",
    "arquivo",
    "arquivos",
    "salvar",
    "buscar",
    "criar",
    "remover",
    "configurar",
    "usuários",
    "usuarios",
    "página",
    "pagina",
];
const IT_MARKERS: &[&str] = &[
    "il",
    "lo",
    "gli",
    "le",
    "un",
    "uno",
    "una",
    "di",
    "del",
    "dello",
    "della",
    "dei",
    "degli",
    "delle",
    "al",
    "allo",
    "alla",
    "ai",
    "agli",
    "alle",
    "dal",
    "dallo",
    "dalla",
    "dai",
    "dagli",
    "dalle",
    "nel",
    "nello",
    "nella",
    "nei",
    "negli",
    "nelle",
    "sul",
    "sullo",
    "sulla",
    "sui",
    "sugli",
    "sulle",
    "con",
    "col",
    "coi",
    "per",
    "tra",
    "fra",
    "ma",
    "però",
    "pero",
    "oppure",
    "che",
    "chi",
    "quale",
    "quali",
    "quando",
    "dove",
    "perché",
    "perche",
    "non",
    "più",
    "piu",
    "molto",
    "molta",
    "molti",
    "molte",
    "anche",
    "ancora",
    "solo",
    "sono",
    "siamo",
    "siete",
    "essere",
    "avere",
    "hanno",
    "abbiamo",
    "avete",
    "può",
    "puo",
    "possono",
    "deve",
    "devono",
    "grazie",
    "ciao",
    "buongiorno",
    "preferenze",
    "utente",
    "utenti",
    "salvate",
    "salvato",
    "locali",
    "tema",
    "scuro",
    "pannello",
    "vengono",
    "includono",
    "salvare",
    "cercare",
    "creare",
    "rimuovere",
    "configurare",
    "impostazioni",
    "pagina",
];

/// Turkish function words are filtered from query tokens (after fold_turkish,
/// with diacritics folded for matching) so Turkish prompts do not match almost
/// every stored node via common words like "ve", "bir", "için", "nasıl".
/// Content words and Turkish suffixes stay intact.
fn is_turkish_stopword(token: &str) -> bool {
    let folded: String = token
        .chars()
        .map(|c| match c {
            'ç' => 'c',
            'ğ' => 'g',
            'ı' => 'i',
            'ö' => 'o',
            'ş' => 's',
            'ü' => 'u',
            other => other,
        })
        .collect();
    matches!(
        folded.as_str(),
        "acaba"
            | "ama"
            | "ancak"
            | "artik"
            | "asla"
            | "az"
            | "bana"
            | "bazi"
            | "bazen"
            | "belki"
            | "ben"
            | "benden"
            | "beni"
            | "benim"
            | "bile"
            | "bir"
            | "biraz"
            | "bircok"
            | "biri"
            | "birkac"
            | "biz"
            | "bize"
            | "bizi"
            | "bizim"
            | "bu"
            | "buna"
            | "bunda"
            | "bundan"
            | "bunlar"
            | "bunlari"
            | "bunlarin"
            | "bunun"
            | "burada"
            | "cok"
            | "cunku"
            | "da"
            | "daha"
            | "de"
            | "defa"
            | "degil"
            | "diger"
            | "diye"
            | "en"
            | "gibi"
            | "hem"
            | "hep"
            | "hepsi"
            | "her"
            | "hersey"
            | "hic"
            | "hicbir"
            | "icin"
            | "ile"
            | "ise"
            | "kadar"
            | "karsi"
            | "kendi"
            | "ki"
            | "kim"
            | "mi"
            | "midir"
            | "misin"
            | "misiniz"
            | "miyim"
            | "miyiz"
            | "mu"
            | "mudur"
            | "nasil"
            | "ne"
            | "neden"
            | "nedenle"
            | "nerde"
            | "nerede"
            | "nereye"
            | "nicin"
            | "niye"
            | "o"
            | "olan"
            | "olarak"
            | "oldu"
            | "oldugu"
            | "olmak"
            | "olsa"
            | "olup"
            | "onlar"
            | "onu"
            | "onun"
            | "orada"
            | "oyle"
            | "sadece"
            | "sanki"
            | "sen"
            | "senden"
            | "seni"
            | "senin"
            | "siz"
            | "size"
            | "sizi"
            | "sizin"
            | "sonra"
            | "once"
            | "su"
            | "suna"
            | "sunu"
            | "sunun"
            | "simdi"
            | "tum"
            | "uzere"
            | "var"
            | "ve"
            | "veya"
            | "ya"
            | "yani"
            | "yine"
            | "yok"
            | "zaten"
            | "kac"
            | "hangi"
            | "hangisi"
            | "hangisidir"
            | "hangileri"
            | "hangileridir"
            | "neler"
            | "nelerdir"
            | "neresi"
            | "neresidir"
            | "uzerine"
            | "uzerinde"
            | "olur"
            | "olmaz"
            | "olmali"
            | "yapilir"
            | "yapilmaz"
            | "yapilamaz"
            | "yapilmali"
            | "yapiliyor"
            | "calisir"
            | "calisiyor"
            | "lutfen"
    )
}

fn is_spanish_stopword(token: &str) -> bool {
    matches!(
        token,
        "el" | "la"
            | "los"
            | "las"
            | "un"
            | "una"
            | "unos"
            | "unas"
            | "de"
            | "del"
            | "al"
            | "a"
            | "en"
            | "por"
            | "para"
            | "con"
            | "sin"
            | "sobre"
            | "entre"
            | "hasta"
            | "desde"
            | "que"
            | "quien"
            | "quienes"
            | "cual"
            | "cuales"
            | "como"
            | "cuando"
            | "donde"
            | "porque"
            | "pero"
            | "mas"
            | "más"
            | "muy"
            | "se"
            | "su"
            | "sus"
            | "le"
            | "les"
            | "lo"
            | "mi"
            | "mis"
            | "tu"
            | "tus"
            | "este"
            | "esta"
            | "estos"
            | "estas"
            | "ese"
            | "esa"
            | "esos"
            | "esas"
            | "es"
            | "son"
            | "era"
            | "eran"
            | "fue"
            | "fueron"
            | "ser"
            | "estar"
            | "está"
            | "estan"
            | "están"
            | "ha"
            | "han"
            | "haber"
            | "hay"
            | "tiene"
            | "tienen"
            | "puede"
            | "pueden"
            | "debe"
            | "deben"
            | "hacer"
            | "hola"
            | "gracias"
            | "si"
            | "sí"
            | "no"
            | "ya"
            | "tambien"
            | "también"
            | "solo"
            | "sólo"
            | "hacia"
            | "tras"
            | "mediante"
            | "según"
            | "segun"
            | "durante"
            | "siempre"
            | "nunca"
            | "tampoco"
            | "ademas"
            | "además"
            | "entonces"
            | "luego"
            | "asi"
            | "así"
            | "aqui"
            | "aquí"
            | "alli"
            | "allí"
            | "ahora"
            | "hoy"
            | "mañana"
            | "ayer"
    )
}

fn is_german_stopword(token: &str) -> bool {
    matches!(
        token,
        "der"
            | "die"
            | "das"
            | "den"
            | "dem"
            | "des"
            | "ein"
            | "eine"
            | "einen"
            | "einem"
            | "einer"
            | "und"
            | "oder"
            | "aber"
            | "nicht"
            | "mit"
            | "für"
            | "fur"
            | "von"
            | "zu"
            | "zum"
            | "zur"
            | "im"
            | "am"
            | "in"
            | "an"
            | "auf"
            | "aus"
            | "bei"
            | "nach"
            | "über"
            | "uber"
            | "unter"
            | "vor"
            | "durch"
            | "gegen"
            | "ohne"
            | "als"
            | "auch"
            | "noch"
            | "nur"
            | "sehr"
            | "wie"
            | "wer"
            | "wo"
            | "wann"
            | "warum"
            | "welche"
            | "welcher"
            | "welches"
            | "mein"
            | "meine"
            | "dein"
            | "deine"
            | "bitte"
            | "danke"
            | "ich"
            | "du"
            | "er"
            | "sie"
            | "es"
            | "wir"
            | "ihr"
            | "sind"
            | "ist"
            | "war"
            | "waren"
            | "werden"
            | "wird"
            | "wurde"
            | "kann"
            | "können"
            | "konnen"
            | "müssen"
            | "mussen"
            | "muss"
            | "soll"
            | "sollen"
            | "darf"
            | "dürfen"
            | "durfen"
            | "haben"
            | "hat"
            | "habe"
            | "hast"
            | "gibt"
            | "geben"
            | "diese"
            | "dieser"
            | "dieses"
            | "diesen"
            | "diesem"
            | "jede"
            | "jeder"
            | "jedes"
            | "kannst"
            | "möchte"
            | "mochte"
            | "gemacht"
            | "verwendet"
            | "verwenden"
    )
}

fn is_french_stopword(token: &str) -> bool {
    matches!(
        token,
        "le" | "la"
            | "les"
            | "un"
            | "une"
            | "des"
            | "du"
            | "de"
            | "et"
            | "ou"
            | "mais"
            | "ne"
            | "pas"
            | "avec"
            | "pour"
            | "dans"
            | "sur"
            | "sous"
            | "entre"
            | "vers"
            | "chez"
            | "sans"
            | "par"
            | "au"
            | "aux"
            | "ce"
            | "cet"
            | "cette"
            | "ces"
            | "qui"
            | "que"
            | "quoi"
            | "dont"
            | "où"
            | "quand"
            | "comment"
            | "pourquoi"
            | "je"
            | "tu"
            | "il"
            | "elle"
            | "on"
            | "nous"
            | "vous"
            | "ils"
            | "elles"
            | "mon"
            | "ma"
            | "mes"
            | "ton"
            | "ta"
            | "tes"
            | "son"
            | "sa"
            | "ses"
            | "notre"
            | "votre"
            | "leur"
            | "leurs"
            | "est"
            | "sont"
            | "était"
            | "etait"
            | "être"
            | "etre"
            | "avoir"
            | "fait"
            | "font"
            | "peut"
            | "peuvent"
            | "doit"
            | "doivent"
            | "très"
            | "tres"
            | "moins"
            | "merci"
            | "bonjour"
            | "en"
            | "y"
            | "à"
            | "a"
    )
}

fn is_portuguese_stopword(token: &str) -> bool {
    matches!(
        token,
        "o" | "a"
            | "os"
            | "as"
            | "um"
            | "uma"
            | "uns"
            | "umas"
            | "de"
            | "do"
            | "da"
            | "dos"
            | "das"
            | "em"
            | "no"
            | "na"
            | "nos"
            | "nas"
            | "por"
            | "pelo"
            | "pela"
            | "pelos"
            | "pelas"
            | "para"
            | "com"
            | "sem"
            | "sobre"
            | "entre"
            | "até"
            | "ate"
            | "que"
            | "quem"
            | "qual"
            | "quais"
            | "quando"
            | "onde"
            | "como"
            | "porque"
            | "mas"
            | "ou"
            | "e"
            | "é"
            | "não"
            | "nao"
            | "são"
            | "sao"
            | "está"
            | "estão"
            | "estao"
            | "ser"
            | "ter"
            | "tem"
            | "têm"
            | "temos"
            | "pode"
            | "podem"
            | "deve"
            | "devem"
            | "muito"
            | "muita"
            | "muitos"
            | "muitas"
            | "mais"
            | "menos"
            | "também"
            | "tambem"
            | "já"
            | "ja"
            | "ainda"
            | "só"
            | "so"
            | "aqui"
            | "ali"
            | "obrigado"
            | "obrigada"
            | "olá"
            | "ola"
            | "se"
            | "me"
            | "te"
            | "lhe"
            | "lhes"
            | "meu"
            | "minha"
            | "meus"
            | "minhas"
            | "seu"
            | "sua"
            | "seus"
            | "suas"
            | "este"
            | "esta"
            | "estes"
            | "estas"
            | "esse"
            | "essa"
            | "esses"
            | "essas"
            | "isso"
            | "isto"
            | "aquilo"
    )
}

fn is_italian_stopword(token: &str) -> bool {
    matches!(
        token,
        "il" | "lo"
            | "la"
            | "i"
            | "gli"
            | "le"
            | "un"
            | "uno"
            | "una"
            | "di"
            | "del"
            | "dello"
            | "della"
            | "dei"
            | "degli"
            | "delle"
            | "a"
            | "al"
            | "allo"
            | "alla"
            | "ai"
            | "agli"
            | "alle"
            | "da"
            | "dal"
            | "dallo"
            | "dalla"
            | "dai"
            | "dagli"
            | "dalle"
            | "in"
            | "nel"
            | "nello"
            | "nella"
            | "nei"
            | "negli"
            | "nelle"
            | "con"
            | "col"
            | "coi"
            | "su"
            | "sul"
            | "sullo"
            | "sulla"
            | "sui"
            | "sugli"
            | "sulle"
            | "per"
            | "tra"
            | "fra"
            | "e"
            | "ed"
            | "o"
            | "oppure"
            | "ma"
            | "però"
            | "pero"
            | "che"
            | "chi"
            | "cui"
            | "quale"
            | "quali"
            | "quando"
            | "dove"
            | "come"
            | "perché"
            | "perche"
            | "non"
            | "più"
            | "piu"
            | "molto"
            | "molta"
            | "molti"
            | "molte"
            | "anche"
            | "ancora"
            | "solo"
            | "qui"
            | "qua"
            | "sono"
            | "è"
            | "sei"
            | "siamo"
            | "siete"
            | "essere"
            | "avere"
            | "ha"
            | "hanno"
            | "ho"
            | "hai"
            | "abbiamo"
            | "avete"
            | "può"
            | "puo"
            | "possono"
            | "deve"
            | "devono"
            | "grazie"
            | "ciao"
            | "buongiorno"
            | "mi"
            | "ti"
            | "ci"
            | "vi"
            | "si"
            | "mio"
            | "mia"
            | "miei"
            | "mie"
            | "tuo"
            | "tua"
            | "tuoi"
            | "tue"
            | "suo"
            | "sua"
            | "suoi"
            | "sue"
            | "questo"
            | "questa"
            | "questi"
            | "queste"
            | "quello"
            | "quella"
            | "quelli"
            | "quelle"
    )
}

fn is_russian_stopword(token: &str) -> bool {
    matches!(
        token,
        "и" | "в"
            | "во"
            | "не"
            | "что"
            | "он"
            | "на"
            | "я"
            | "с"
            | "со"
            | "как"
            | "а"
            | "то"
            | "все"
            | "она"
            | "так"
            | "его"
            | "но"
            | "да"
            | "ты"
            | "к"
            | "у"
            | "же"
            | "вы"
            | "за"
            | "бы"
            | "по"
            | "только"
            | "ее"
            | "мне"
            | "было"
            | "вот"
            | "от"
            | "меня"
            | "еще"
            | "нет"
            | "о"
            | "из"
            | "ему"
            | "теперь"
            | "когда"
            | "даже"
            | "ну"
            | "вдруг"
            | "ли"
            | "если"
            | "уже"
            | "или"
            | "ни"
            | "быть"
            | "был"
            | "него"
            | "до"
            | "вас"
            | "нибудь"
            | "опять"
            | "уж"
            | "вам"
            | "ведь"
            | "там"
            | "потом"
            | "себя"
            | "ничего"
            | "ей"
            | "может"
            | "они"
            | "тут"
            | "где"
            | "есть"
            | "надо"
            | "ней"
            | "для"
            | "мы"
            | "тебя"
            | "их"
            | "чем"
            | "была"
            | "сам"
            | "чтоб"
            | "без"
            | "будто"
            | "чего"
            | "раз"
            | "тоже"
            | "себе"
            | "под"
            | "будет"
            | "ж"
            | "тогда"
            | "кто"
            | "этот"
            | "того"
            | "потому"
            | "этого"
            | "какой"
            | "совсем"
            | "ним"
            | "здесь"
            | "будешь"
            | "это"
            | "эта"
            | "эти"
            | "который"
            | "которая"
            | "которое"
            | "которые"
            | "чтобы"
            | "также"
            | "при"
            | "про"
            | "над"
            | "после"
            | "перед"
            | "через"
            | "между"
            | "около"
            | "вокруг"
            | "возле"
            | "ради"
            | "именно"
            | "просто"
            | "туда"
            | "сюда"
            | "отсюда"
            | "оттуда"
            | "зачем"
            | "почему"
            | "отчего"
            | "какая"
            | "какое"
            | "какие"
            | "какого"
            | "какую"
            | "каких"
            | "кем"
            | "ком"
            | "чему"
            | "чём"
            | "кого"
            | "кому"
            | "чей"
            | "чья"
            | "чьё"
            | "чьи"
            | "сколько"
            | "столько"
            | "насколько"
            | "поскольку"
            | "такой"
            | "такая"
            | "такое"
            | "такие"
            | "столь"
            | "настолько"
            | "свой"
            | "своя"
            | "свое"
            | "свои"
            | "своего"
            | "своей"
            | "своих"
    )
}

fn is_arabic_stopword(token: &str) -> bool {
    matches!(
        token,
        "في" | "من"
            | "على"
            | "إلى"
            | "الى"
            | "عن"
            | "مع"
            | "هذا"
            | "هذه"
            | "ذلك"
            | "تلك"
            | "التي"
            | "الذي"
            | "الذين"
            | "هو"
            | "هي"
            | "هم"
            | "هن"
            | "أنا"
            | "انا"
            | "نحن"
            | "أنت"
            | "انت"
            | "أنتم"
            | "انتم"
            | "كان"
            | "كانت"
            | "يكون"
            | "تكون"
            | "ليس"
            | "ليست"
            | "لا"
            | "ما"
            | "لم"
            | "لن"
            | "إن"
            | "ان"
            | "أن"
            | "ألا"
            | "الا"
            | "لكن"
            | "أو"
            | "او"
            | "و"
            | "ثم"
            | "حتى"
            | "اذا"
            | "إذا"
            | "كل"
            | "بعض"
            | "غير"
            | "بين"
            | "بعد"
            | "قبل"
            | "عند"
            | "لدى"
            | "حول"
            | "خلال"
            | "ضد"
            | "نحو"
            | "منذ"
            | "فوق"
            | "تحت"
            | "أمام"
            | "امام"
            | "خلف"
            | "حيث"
            | "بينما"
            | "كما"
            | "كذلك"
            | "أيضا"
            | "ايضا"
            | "فقط"
            | "جدا"
            | "نعم"
            | "ربما"
            | "قد"
            | "لقد"
            | "سوف"
            | "ال"
            | "وال"
            | "بال"
            | "لل"
            | "كال"
    )
}

fn is_english_stopword(token: &str) -> bool {
    matches!(
        token,
        // Contraction tails left after splitting on the apostrophe
        // ("we've", "it'll"); "re" stays searchable (Python module).
        "ve" | "ll"
            | "the"
            | "and"
            | "for"
            | "with"
            | "that"
            | "this"
            | "from"
            | "are"
            | "was"
            | "were"
            | "have"
            | "has"
            | "had"
            | "not"
            | "but"
            | "you"
            | "your"
            | "our"
            | "its"
            | "into"
            | "than"
            | "then"
            | "there"
            | "here"
            | "what"
            | "when"
            | "where"
            | "which"
            | "who"
            | "how"
            | "why"
            | "will"
            | "would"
            | "could"
            | "should"
            | "can"
            | "may"
            | "might"
            | "must"
            | "about"
            | "over"
            | "under"
            | "between"
            | "through"
            | "without"
            | "within"
            | "using"
            | "used"
            | "use"
            | "is"
            | "be"
            | "to"
            | "of"
            | "in"
            | "on"
            | "at"
            | "by"
            | "as"
            | "an"
            | "a"
            | "or"
            | "if"
            | "we"
            | "they"
            | "them"
            | "their"
            | "i"
            | "me"
            | "my"
            | "it"
            | "do"
            | "does"
            | "did"
            | "am"
            | "been"
            | "being"
            | "so"
            | "too"
            | "very"
            | "us"
            | "he"
            | "she"
            | "him"
            | "her"
            | "his"
            | "these"
            | "those"
    )
}

/// Result of a purely local warm-up pass (no network, no provider pings).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrewarmReport {
    pub nodes_loaded: usize,
    pub embeddings_loaded: usize,
    pub fts_rows: i64,
    pub duration_ms: u64,
    pub note: String,
}

impl Store {
    /// Warm SQLite page cache, embeddings and FTS indexes for a project. This
    /// is the only "cache keep-alive" Cortex performs: local, deterministic,
    /// and free of provider API calls (see R26).
    pub fn prewarm(&self, project_id: &str) -> Result<PrewarmReport> {
        self.require_project(project_id)?;
        let started = Instant::now();
        // Only touch cheap pages/aggregates on small databases. Large graphs
        // skip table scans here: SQLite's page cache is already warmed by the
        // schema/query path, and O(N) prewarm cost at every MCP start is waste.
        let page_count: i64 = self
            .conn
            .query_row("PRAGMA page_count", [], |r| r.get(0))
            .unwrap_or(0);
        let page_size: i64 = self
            .conn
            .query_row("PRAGMA page_size", [], |r| r.get(0))
            .unwrap_or(4096);
        let db_bytes = page_count.saturating_mul(page_size);
        let small = db_bytes <= 4 * 1024 * 1024;
        let mut note = "local prewarm only (no provider prompt-cache pings are sent)".to_string();
        let (nodes_loaded, embeddings_loaded, fts_rows) = if small {
            let nodes_loaded: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM nodes WHERE project_id = ?1",
                [project_id],
                |r| r.get(0),
            )?;
            let embeddings_loaded: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM embeddings e JOIN nodes n ON n.id = e.node_id WHERE n.project_id = ?1",
                [project_id],
                |r| r.get(0),
            )?;
            let fts_rows: i64 = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM node_fts JOIN nodes ON nodes.seq = node_fts.rowid WHERE nodes.project_id = ?1",
                    [project_id],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            (
                nodes_loaded.max(0) as usize,
                embeddings_loaded.max(0) as usize,
                fts_rows,
            )
        } else {
            note.push_str("; heavy aggregates skipped on large DB (page cache warms lazily)");
            let _: i64 = self
                .conn
                .query_row("SELECT COUNT(*) FROM sqlite_master", [], |r| r.get(0))
                .unwrap_or(0);
            (0, 0, 0)
        };
        Ok(PrewarmReport {
            nodes_loaded,
            embeddings_loaded,
            fts_rows,
            duration_ms: started.elapsed().as_millis() as u64,
            note,
        })
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageOptimizeReport {
    pub embeddings_total: usize,
    pub embeddings_requantized: usize,
    pub db_bytes_before: u64,
    pub db_bytes_after: u64,
    /// Signed: can be negative if WAL/SHM grew during maintenance.
    pub saved_bytes: i64,
    pub vacuumed: bool,
    /// True only when `PRAGMA wal_checkpoint(TRUNCATE)` reported `busy=0`.
    pub wal_truncated: bool,
    /// The search tables did not match the records and were built again.
    #[serde(default)]
    pub search_index_rebuilt: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupReport {
    pub path: String,
    pub scope: String,
    pub bytes: u64,
    pub integrity_ok: bool,
    pub schema_version: i64,
    pub nodes: i64,
    pub context_packs: i64,
    pub roll_streams: i64,
    pub roll_decisions: i64,
    pub savings_events: i64,
}

#[cfg(unix)]
type BackupDirectory = tempfile::TempDir;

#[cfg(unix)]
fn backup_directory(parent: &Path) -> Result<BackupDirectory> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let uid = rustix::process::geteuid().as_raw();
    // Check top-down: a writable ancestor is safe only when sticky and
    // controlled by the caller or root. Refuse replaced or untrusted children.
    for ancestor in parent.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let metadata = std::fs::symlink_metadata(ancestor)?;
        let mode = metadata.mode();
        if !metadata.is_dir()
            || (metadata.uid() != uid && metadata.uid() != 0)
            || (mode & 0o022 != 0 && mode & 0o1000 == 0)
        {
            return Err(CortexError::Security(
                "backup destination must be beneath directories controlled by you or the system"
                    .into(),
            ));
        }
        #[cfg(target_os = "macos")]
        if !macos_backup_acl_is_safe(ancestor)? {
            return Err(CortexError::Security(
                "backup destination must not have extended ACL grants".into(),
            ));
        }
    }
    Ok(tempfile::Builder::new()
        .prefix(".cortex-backup-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)?)
}

#[cfg(target_os = "macos")]
fn macos_backup_acl_is_safe(path: &Path) -> std::io::Result<bool> {
    use std::{
        ffi::{CString, c_char, c_int, c_void},
        os::unix::ffi::OsStrExt,
        ptr::null_mut,
    };

    // Darwin extended ACLs can grant write/delete independently of POSIX
    // mode bits. Deny-only ACLs are safe and common on home directories.
    const ACL_TYPE_EXTENDED: c_int = 0x100;
    const ACL_EXTENDED_DENY: c_int = 2;
    const ACL_FIRST_ENTRY: c_int = 0;
    const ACL_NEXT_ENTRY: c_int = -1;
    const EINVAL: i32 = 22;
    unsafe extern "C" {
        fn acl_get_link_np(path: *const c_char, kind: c_int) -> *mut c_void;
        fn acl_get_entry(acl: *mut c_void, index: c_int, entry: *mut *mut c_void) -> c_int;
        fn acl_get_tag_type(entry: *mut c_void, tag: *mut c_int) -> c_int;
        fn acl_free(object: *mut c_void) -> c_int;
    }

    let path = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: the path is terminated; entry pointers are used only while
    // their ACL is live. A successfully allocated ACL is freed once.
    unsafe {
        let acl = acl_get_link_np(path.as_ptr(), ACL_TYPE_EXTENDED);
        if acl.is_null() {
            let error = std::io::Error::last_os_error();
            return if error.kind() == std::io::ErrorKind::NotFound {
                Ok(true)
            } else {
                Err(error)
            };
        }
        let mut index = ACL_FIRST_ENTRY;
        let result = loop {
            let mut entry = null_mut();
            if acl_get_entry(acl, index, &mut entry) != 0 {
                let error = std::io::Error::last_os_error();
                break if error.raw_os_error() == Some(EINVAL) {
                    Ok(true)
                } else {
                    Err(error)
                };
            }
            let mut tag = 0;
            if acl_get_tag_type(entry, &mut tag) != 0 {
                break Err(std::io::Error::last_os_error());
            }
            if tag != ACL_EXTENDED_DENY {
                break Ok(false);
            }
            index = ACL_NEXT_ENTRY;
        };
        acl_free(acl);
        result
    }
}

#[cfg(windows)]
struct BackupDirectory {
    path: std::path::PathBuf,
    ancestors: Vec<std::fs::File>,
}

#[cfg(windows)]
impl BackupDirectory {
    fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(windows)]
impl Drop for BackupDirectory {
    fn drop(&mut self) {
        self.ancestors.pop(); // Unpin the staging directory; keep the parent anchored.
        let _ = std::fs::remove_dir(&self.path);
    }
}

#[cfg(windows)]
fn backup_directory(parent: &Path) -> Result<BackupDirectory> {
    let mut ancestors = crate::config::pin_windows_directories(parent)?;
    let path = parent.join(format!(".cortex-backup-{}", crate::ids::new_id("b")?));
    crate::config::windows_backup_permissions(&path, true, true)?;
    let mut pinned = crate::config::pin_windows_directories(&path)?;
    if !crate::config::windows_directory_owned_by_caller(&path)? {
        return Err(CortexError::Security(
            "backup staging directory owner changed".into(),
        ));
    }
    ancestors.push(
        pinned
            .pop()
            .ok_or_else(|| CortexError::invalid("missing staging directory"))?,
    );
    let directory = BackupDirectory { path, ancestors };
    crate::config::windows_backup_permissions(directory.path(), true, false)?;
    Ok(directory)
}

impl Store {
    fn stage_database_backup(
        &self,
        parent: &Path,
    ) -> Result<(BackupDirectory, tempfile::NamedTempFile, Connection)> {
        let directory = backup_directory(parent)?;
        let staged = tempfile::NamedTempFile::new_in(directory.path())?;
        #[cfg(windows)]
        crate::config::windows_backup_permissions(staged.path(), false, false)?;
        let dest_str = staged
            .path()
            .to_str()
            .ok_or_else(|| CortexError::validation("backup path must be valid UTF-8"))?;
        self.conn.execute("VACUUM INTO ?1", params![dest_str])?;
        staged.as_file().sync_all()?;
        let verified =
            Connection::open_with_flags(staged.path(), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let integrity: String = verified.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        if integrity != "ok" {
            return Err(CortexError::Config(format!(
                "backup integrity_check failed: {integrity}"
            )));
        }
        Ok((directory, staged, verified))
    }

    /// Write a consistent, read-only-verifiable backup using `VACUUM INTO`.
    /// Refuses to overwrite an existing path or the live database itself.
    pub fn backup_to(&self, dest: &Path) -> Result<BackupReport> {
        if dest.as_os_str().is_empty() {
            return Err(CortexError::validation("backup path is required"));
        }
        if std::fs::symlink_metadata(dest).is_ok() {
            return Err(CortexError::validation(format!(
                "backup destination already exists: {}",
                dest.display()
            )));
        }
        if let Some(parent) = dest.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let check_parent = dest
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        if let (Ok(dest_dir), Ok(db_path), Ok(live_dir)) = (
            canonicalize_path(check_parent),
            canonicalize_path(&self.paths.db_path),
            canonicalize_path(
                self.paths
                    .db_path
                    .parent()
                    .unwrap_or_else(|| Path::new(".")),
            ),
        ) && dest_dir == live_dir
            && dest.file_name() == db_path.file_name()
        {
            return Err(CortexError::validation(
                "backup destination must differ from the live database",
            ));
        }
        let parent = canonicalize_path(check_parent)?;
        let filename = dest
            .file_name()
            .ok_or_else(|| CortexError::invalid("backup filename is required"))?;
        let (_directory, staged, conn) = self.stage_database_backup(&parent)?;
        let report = {
            let schema_version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
            let count = |table: &str| -> Result<i64> {
                conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                    .map_err(Into::into)
            };
            BackupReport {
                path: dest.display().to_string(),
                scope: "sqlite_only".into(),
                bytes: staged.as_file().metadata()?.len(),
                integrity_ok: true,
                schema_version,
                nodes: count("nodes")?,
                context_packs: count("context_packs")?,
                roll_streams: count("roll_streams")?,
                roll_decisions: count("roll_decisions")?,
                savings_events: count("savings_events")?,
            }
        };
        drop(conn);
        staged
            .persist_noclobber(parent.join(filename))
            .map_err(|e| e.error)?;
        Ok(report)
    }

    fn db_files_bytes(&self) -> u64 {
        let mut total = 0u64;
        for name in ["cortex.db", "cortex.db-wal", "cortex.db-shm"] {
            let p = self.paths.root.join(name);
            if let Ok(m) = std::fs::metadata(&p) {
                total += m.len();
            }
        }
        total
    }

    /// Convert legacy f32 embedding blobs to int8 quantized format.
    /// Returns (total_embeddings, requantized_count).
    fn requantize_embeddings_rows(&self) -> Result<(usize, usize)> {
        let rows: Vec<(String, usize, Vec<u8>)> = {
            let mut stmt = self
                .conn
                .prepare("SELECT node_id, dim, vector FROM embeddings")?;
            let iter = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)? as usize,
                    r.get::<_, Vec<u8>>(2)?,
                ))
            })?;
            let mut v = Vec::new();
            for r in iter {
                v.push(r?);
            }
            v
        };
        let total = rows.len();
        let mut requantized = 0usize;
        for (node_id, dim, blob) in rows {
            if dim == 0 || dim.checked_mul(4) != Some(blob.len()) {
                continue;
            }
            let Ok(vec) = decode_vec(&blob, dim) else {
                continue;
            };
            let compact = encode_vec_quantized(&vec);
            self.conn.execute(
                "UPDATE embeddings SET vector = ?1 WHERE node_id = ?2",
                params![compact, node_id],
            )?;
            requantized += 1;
        }
        Ok((total, requantized))
    }

    fn requantize_embeddings(&self) -> Result<(usize, usize)> {
        let tx = self.conn.unchecked_transaction()?;
        let result = self.requantize_embeddings_rows()?;
        tx.commit()?;
        Ok(result)
    }

    /// One-shot storage maintenance: requantize any legacy embeddings, then
    /// VACUUM and checkpoint WAL to actually return freed bytes to the OS.
    pub fn optimize_storage(&self) -> Result<StorageOptimizeReport> {
        let before = self.db_files_bytes();
        let (total, requantized) = self.requantize_embeddings()?;
        let search_index_rebuilt = self.search_index_gap()? > 0;
        if search_index_rebuilt {
            let tx = self.conn.unchecked_transaction()?;
            self.rebuild_node_fts_folded()?;
            self.rebuild_code_fts()?;
            tx.commit()?;
        }
        self.conn.execute_batch("VACUUM;")?;
        let vacuumed = true;
        let wal_truncated = self
            .conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                Ok(r.get::<_, i64>(0)? == 0)
            })?;
        let after = self.db_files_bytes();
        Ok(StorageOptimizeReport {
            embeddings_total: total,
            embeddings_requantized: requantized,
            db_bytes_before: before,
            db_bytes_after: after,
            saved_bytes: before as i64 - after as i64,
            vacuumed,
            wal_truncated,
            search_index_rebuilt,
        })
    }

    /// How many rows the search tables are away from the records they index.
    /// Anything but 0 means search silently misses (or invents) records.
    pub fn search_index_gap(&self) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT abs((SELECT COUNT(*) FROM nodes) - (SELECT COUNT(*) FROM node_fts_docsize))
                  + abs((SELECT COUNT(*) FROM nodes) - (SELECT COUNT(*) FROM node_fts_tri_docsize))
                  + abs((SELECT COUNT(*) FROM code_symbols) - (SELECT COUNT(*) FROM code_fts_docsize))",
            [],
            |r| r.get(0),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(windows)]
    fn legacy_windows_project_keeps_its_memory_across_reopens() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("repo");
        std::fs::create_dir(&ws).unwrap();
        let raw = ws.canonicalize().unwrap().display().to_string();
        let id = format!("p_{}", short_hash(&[raw.as_bytes()]));
        let paths = CorePaths::new(tmp.path().join("data"));
        let store = Store::open(&paths).unwrap();
        store.conn.execute("INSERT INTO projects(id,name,root_path,created_at,updated_at) VALUES (?1,'repo',?2,0,0)", params![id,raw]).unwrap();
        store
            .remember(
                &id,
                crate::model::RememberInput {
                    title: "previous session".into(),
                    content: "kept".into(),
                    kind: Some("note".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        drop(store);
        for _ in 0..2 {
            let store = Store::open(&paths).unwrap();
            assert_eq!(store.ensure_project_at(&ws).unwrap().id, id);
            assert_eq!(store.all_nodes(&id).unwrap().len(), 1);
            assert_eq!(store.list_projects().unwrap().len(), 1);
        }
    }

    #[test]
    fn rank_fusion_stays_finite_and_bounded() {
        for k in [0., 1., 60., f32::MAX, f32::NAN, f32::INFINITY] {
            assert_eq!(Store::rrf_normalized(k, Some(1), Some(1)), 1.);
            assert_eq!(Store::rrf_normalized(k, None, None), 0.);
            assert!((0.0..=1.0).contains(&Store::rrf_normalized(k, Some(usize::MAX), None)));
        }
    }

    #[test]
    fn short_technical_terms_survive_english_queries() {
        assert_eq!(query_tokens("size var"), vec!["size", "var"]);
        assert_eq!(query_tokens("size"), vec!["size"]);
        assert!(query_tokens("bu ve bir için nasıl").is_empty());
        assert_eq!(query_tokens("How do I do this?"), Vec::<String>::new());
        assert_eq!(
            query_tokens("Stripe'ın ücreti kaç?"),
            vec!["stripe", "ücreti"]
        );
        assert_eq!(
            query_tokens("zaman aşımı ne zaman olur"),
            vec!["zaman", "aşimi"]
        );
    }

    #[test]
    fn file_path_normalization_handles_verbatim_prefixes_and_traversal() {
        assert_eq!(
            normalize_file_path(r"\\?\C:\repo\src\main.rs", Some(r"\\?\C:\repo")).unwrap(),
            "src/main.rs"
        );
        assert_eq!(
            normalize_file_path(r"C:\repo\src\main.rs", Some(r"C:\repo")).unwrap(),
            "src/main.rs"
        );
        assert_eq!(
            normalize_file_path("./src//lib.rs", Some(r"C:\repo")).unwrap(),
            "src/lib.rs"
        );
        assert!(normalize_file_path("../etc/passwd", Some(r"C:\repo")).is_err());
        assert!(normalize_file_path(r"D:\other\file.rs", Some(r"C:\repo")).is_err());
        assert!(normalize_file_path(r"C:\repo", Some(r"C:\repo")).is_err());
        assert_eq!(
            normalize_file_path(r"\\?\C:\repo\src\a.rs", Some(r"C:\repo")).unwrap(),
            "src/a.rs"
        );
    }
}
