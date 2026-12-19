
CREATE TABLE IF NOT EXISTS projects (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    root_path TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS nodes (
    id TEXT PRIMARY KEY,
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
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_nodes_project_kind ON nodes(project_id, kind);
CREATE INDEX IF NOT EXISTS idx_nodes_hash ON nodes(project_id, content_hash);
CREATE INDEX IF NOT EXISTS idx_nodes_file ON nodes(project_id, file_path);
CREATE VIRTUAL TABLE IF NOT EXISTS node_fts USING fts5(
    node_id UNINDEXED, title, content, summary, tokenize='unicode61 remove_diacritics 2'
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
CREATE TABLE IF NOT EXISTS roll_decisions (
    project_id TEXT NOT NULL,
    stream TEXT NOT NULL,
    seq INTEGER NOT NULL,
    key TEXT,
    text TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'active' CHECK(status IN ('active','superseded')),
    supersedes TEXT NOT NULL DEFAULT '[]',
    superseded_by INTEGER,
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

-- golden fixture seed
INSERT INTO projects(id, name, root_path, created_at, updated_at) VALUES ('p_0000000000000001', 'golden-v6', '/tmp/golden-v6', 1, 1);
INSERT INTO roll_streams(project_id, stream, nonce, next_chunk_seq, next_block_seq, next_decision_seq, created_at, updated_at) VALUES ('p_0000000000000001', 'legacy', 'ns_golden', 1, 1, 2, 1, 1);
INSERT INTO roll_decisions(project_id, stream, seq, key, text, status, supersedes, superseded_by, created_at, updated_at) VALUES ('p_0000000000000001', 'legacy', 1, 'storage', 'legacy v6 decision', 'active', '[]', NULL, 1, 1);
PRAGMA user_version = 6;
