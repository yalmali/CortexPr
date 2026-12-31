//! Presentation DTOs and read helpers shared by the desktop GUI (and any future
//! local daemon / web client). Keeping them in core makes the graph layout,
//! detail view and search behavior unit-testable without a webview.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::mcp::{tool_definitions_for, tool_list_tokens_for};
use crate::model::{Edge, Node, NodeKind, Project, ProjectStats, SEMANTIC_RELATION, SearchHit};
use crate::store::Store;
use crate::util::collapse_ws;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Boot {
    pub version: String,
    pub data_dir: String,
    pub db_bytes: u64,
    pub embedding_model: String,
    pub embedding_dim: usize,
    pub projects: Vec<Project>,
    pub mcp_tool_count: usize,
    pub mcp_tool_tokens: usize,
}

pub fn boot(store: &Store, version: &str) -> Result<Boot> {
    let projects = store.list_projects()?;
    let db_bytes = std::fs::metadata(&store.paths().db_path)
        .map(|m| m.len())
        .unwrap_or(0);
    Ok(Boot {
        version: version.to_string(),
        data_dir: store.paths().root.display().to_string(),
        db_bytes,
        embedding_model: crate::embed::EMBEDDING_MODEL.to_string(),
        embedding_dim: crate::embed::EMBEDDING_DIM,
        projects,
        mcp_tool_count: tool_definitions_for(store).len(),
        mcp_tool_tokens: tool_list_tokens_for(store),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphNode {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub summary: String,
    pub status: String,
    pub confidence: f64,
    pub region: String,
    pub pos: [f32; 3],
    pub importance: f64,
    pub degree: u32,
    pub tags: Vec<String>,
    pub file_path: Option<String>,
    pub source_url: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub access_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphEdge {
    pub id: i64,
    pub source: String,
    pub target: String,
    pub relation: String,
    pub weight: f64,
    pub semantic: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphData {
    /// Number of nodes in the payload (capped at [`GRAPH_MAX_NODES`]).
    pub shown: usize,
    /// Number of nodes the project actually holds.
    pub total: usize,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    /// Indexed source-file layer (file-level nodes and aggregated file edges).
    #[serde(default)]
    pub code: CodeGraphData,
}

/// One indexed source file in the Brain Map code layer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeGraphFile {
    /// Synthetic node id (`code:<path>`), never colliding with memory node ids.
    pub id: String,
    pub path: String,
    pub lang: String,
    pub lines: i64,
    pub tokens: i64,
    pub symbols: i64,
    pub degree: u32,
    pub pos: [f32; 3],
}

/// File-to-file edge aggregated from symbol calls and relative imports.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeGraphEdge {
    pub source: String,
    pub target: String,
    /// Number of cross-file call references.
    pub calls: u32,
    /// Number of resolved relative/module imports.
    pub imports: u32,
    /// The functions called most, at most `LINK_NAMES` of `name_count`.
    #[serde(default)]
    pub names: Vec<String>,
    #[serde(default)]
    pub name_count: usize,
    /// Normalised 0.2..=1.0 strength used by the renderer.
    pub weight: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CodeGraphData {
    pub files: Vec<CodeGraphFile>,
    pub edges: Vec<CodeGraphEdge>,
    pub total_files: usize,
    pub shown_files: usize,
    pub total_symbols: usize,
    /// Aggregated file-to-file edges before the display cap.
    pub total_edges: usize,
    pub shown_edges: usize,
    /// Raw symbol-level edges stored by the code index (calls + imports).
    pub raw_edges: usize,
}

/// Upper bounds for the Brain Map code layer. Memory nodes and code nodes have
/// independent caps so a huge indexed repository cannot hide the memory graph.
pub const CODE_GRAPH_MAX_FILES: usize = 2_000;
pub const CODE_GRAPH_MAX_EDGES: usize = 4_000;
/// Names that say why two files are linked.
const LINK_NAMES: usize = 3;

/// Hard ceiling for the serialized `graph_data` payload (memory graph + code
/// layer). When both layers are near their caps, the code layer is trimmed
/// deterministically (edges first, then files) and reports `shownFiles` /
/// `shownEdges` against the true totals; the memory graph is never trimmed
/// below its own existing cap.
pub const GRAPH_PAYLOAD_BUDGET_BYTES: usize = 1_500_000;

/// Upper bound for nodes in one brain-map payload. The renderer draws an
/// instanced scene, so a bounded, explicitly reported view keeps the JSON
/// payload and the frame time predictable on large projects. 3 000 nodes keep
/// the serialized payload around 1.35 MB at the worst case measured
/// (25k-node project, 120-char summaries) — see `crates/core/tests/perf_graph.rs`.
pub const GRAPH_MAX_NODES: usize = 3_000;

/// Deterministic 3D position inside a stylised brain volume. Nodes cluster in
/// anatomically inspired regions by kind; mirrored hemispheres are chosen by a
/// hash of the node id so large memories fill both sides evenly.
pub fn brain_position(id: &str, kind: NodeKind) -> [f32; 3] {
    let h = blake3::hash(format!("cortex-pos-v1|{}|{}", kind.as_str(), id).as_bytes());
    let b = h.as_bytes();
    let side: f32 = if b[0] & 1 == 0 { 1.0 } else { -1.0 };
    let (ax, ay, az, sx, sy, sz) = match kind.region() {
        "prefrontal" => (0.26, 0.38, 0.66, 0.17, 0.15, 0.15),
        "frontal" => (0.55, 0.28, 0.42, 0.14, 0.17, 0.17),
        "temporal" => (0.55, -0.10, 0.08, 0.13, 0.17, 0.25),
        "parietal" => (0.50, 0.46, -0.26, 0.15, 0.15, 0.21),
        "occipital" => (0.30, 0.16, -0.70, 0.15, 0.19, 0.14),
        "limbic" => (0.20, -0.02, 0.0, 0.10, 0.13, 0.19),
        "cerebellum" => (0.22, -0.58, -0.62, 0.15, 0.11, 0.15),
        _ => (0.30, 0.20, 0.20, 0.15, 0.15, 0.15),
    };
    // Deterministic direction inside a unit ball.
    let u = (b[2] as f32) / 255.0;
    let theta = ((b[3] as f32) * 256.0 + b[4] as f32) / 65535.0 * std::f32::consts::TAU;
    let phi_cos = ((b[5] as f32) * 256.0 + b[6] as f32) / 65535.0 * 2.0 - 1.0;
    let phi_sin = (1.0 - phi_cos * phi_cos).max(0.0).sqrt();
    let r = u.cbrt() * 0.92;
    let dx = phi_sin * theta.cos() * r;
    let dy = phi_sin * theta.sin() * r;
    let dz = phi_cos * r;
    [
        (ax * side + dx * sx).clamp(-1.05, 1.05),
        (ay + dy * sy).clamp(-0.92, 0.96),
        (az + dz * sz).clamp(-1.08, 1.08),
    ]
}

pub fn graph_data(store: &Store, project_id: &str) -> Result<GraphData> {
    graph_data_with_code(store, project_id, true)
}

/// Like [`graph_data`], with an opt-out for the code layer so hosts showing
/// only the memory graph do not pay for the code queries/serialization.
pub fn graph_data_with_code(
    store: &Store,
    project_id: &str,
    include_code: bool,
) -> Result<GraphData> {
    store.require_project(project_id)?;
    // Light rows only: the old path loaded every node's full `content` and
    // `meta` (a 25k-node project serialized megabytes of memory text into the
    // webview). The summary falls back to a short SQL prefix instead.
    let total: i64 = store.conn().query_row(
        "SELECT COUNT(*) FROM nodes WHERE project_id = ?1
         AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = nodes.id AND ri.state <> 'approved')",
        rusqlite::params![project_id],
        |r| r.get(0),
    )?;
    let total = total.max(0) as usize;
    let mut stmt = store.conn().prepare(
        "SELECT id, kind, title,
                COALESCE(summary, substr(content, 1, 240)),
                status, COALESCE(confidence, 0.5), file_path, source_url,
                importance, access_count, created_at, updated_at, tags
         FROM nodes
         WHERE project_id = ?1
           AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = nodes.id AND ri.state <> 'approved')
         ORDER BY importance DESC, updated_at DESC, id
         LIMIT ?2",
    )?;
    let rows = stmt.query_map(rusqlite::params![project_id, GRAPH_MAX_NODES as i64], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, f64>(5)?,
            r.get::<_, Option<String>>(6)?,
            r.get::<_, Option<String>>(7)?,
            r.get::<_, f64>(8)?,
            r.get::<_, i64>(9)?,
            r.get::<_, i64>(10)?,
            r.get::<_, i64>(11)?,
            r.get::<_, String>(12)?,
        ))
    })?;
    let mut graph_nodes: Vec<GraphNode> = Vec::new();
    for row in rows {
        let (
            id,
            kind_str,
            title,
            summary,
            status,
            confidence,
            file_path,
            source_url,
            importance,
            access_count,
            created_at,
            updated_at,
            tags_json,
        ) = row?;
        let kind = NodeKind::parse(&kind_str).unwrap_or(NodeKind::Note);
        // Summary prefix only: the brain map shows a short line per node and
        // the full text is available through `node_detail`.
        let summary = summary
            .map(|s| crate::util::truncate_words(&collapse_ws(&s), 120))
            .unwrap_or_default();
        let pos = brain_position(&id, kind);
        graph_nodes.push(GraphNode {
            id,
            kind: kind.as_str().to_string(),
            title,
            summary,
            status,
            confidence,
            region: kind.region().to_string(),
            pos,
            importance,
            degree: 0,
            tags: serde_json::from_str(&tags_json).unwrap_or_default(),
            file_path,
            source_url,
            created_at,
            updated_at,
            access_count,
        });
    }
    drop(stmt);

    // Only edges whose endpoints are both visible; degree is computed on the
    // visible subgraph so the renderer shows what it actually draws.
    let mut edge_stmt = store.conn().prepare(
        "WITH kept(id) AS (
             SELECT id FROM nodes WHERE project_id = ?1
               AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = nodes.id AND ri.state <> 'approved')
             ORDER BY importance DESC, updated_at DESC, id LIMIT ?2
         )
         SELECT e.id, e.from_id, e.to_id, e.relation, e.weight, e.note
         FROM edges e
         JOIN kept kf ON kf.id = e.from_id
         JOIN kept kt ON kt.id = e.to_id
         WHERE e.project_id = ?1",
    )?;
    let edge_rows =
        edge_stmt.query_map(rusqlite::params![project_id, GRAPH_MAX_NODES as i64], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, f64>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        })?;
    let mut degree: HashMap<String, u32> = HashMap::new();
    let mut edges: Vec<(i64, String, String, String, f64, Option<String>)> = Vec::new();
    for row in edge_rows {
        let (id, from_id, to_id, relation, weight, note) = row?;
        *degree.entry(from_id.clone()).or_insert(0) += 1;
        *degree.entry(to_id.clone()).or_insert(0) += 1;
        edges.push((id, from_id, to_id, relation, weight, note));
    }
    for node in &mut graph_nodes {
        node.degree = degree.get(&node.id).copied().unwrap_or(0);
    }

    // If a project grows huge, keep the strongest edges so the renderer stays
    // fluid; explicit links always win over semantic similarity edges.
    let max_edges = 12_000usize;
    let mut graph_edges: Vec<GraphEdge> = edges
        .into_iter()
        .map(|(id, from_id, to_id, relation, weight, note)| GraphEdge {
            id,
            source: from_id,
            target: to_id,
            semantic: relation == SEMANTIC_RELATION,
            relation,
            weight,
            note,
        })
        .collect();
    if graph_edges.len() > max_edges {
        // Explicit links (semantic == false) must survive truncation before
        // similarity edges; then keep the strongest edges.
        graph_edges.sort_by(|a, b| {
            a.semantic.cmp(&b.semantic).then_with(|| {
                b.weight
                    .partial_cmp(&a.weight)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        });
        graph_edges.truncate(max_edges);
    }
    let code = if include_code {
        code_graph_data(store, project_id)?
    } else {
        CodeGraphData::default()
    };
    let mut graph = GraphData {
        shown: graph_nodes.len(),
        total,
        nodes: graph_nodes,
        edges: graph_edges,
        code,
    };
    trim_graph_to_budget(&mut graph);
    Ok(graph)
}

fn recompute_code_degrees(code: &mut CodeGraphData) {
    let mut degrees: HashMap<String, u32> = HashMap::new();
    for edge in &code.edges {
        for id in [&edge.source, &edge.target] {
            *degrees.entry(id.clone()).or_insert(0) += 1;
        }
    }
    for file in &mut code.files {
        file.degree = degrees.get(&file.id).copied().unwrap_or(0);
    }
}

fn recompute_memory_degrees(graph: &mut GraphData) {
    let mut degrees: HashMap<String, u32> = HashMap::new();
    for edge in &graph.edges {
        for id in [&edge.source, &edge.target] {
            *degrees.entry(id.clone()).or_insert(0) += 1;
        }
    }
    for node in &mut graph.nodes {
        node.degree = degrees.get(&node.id).copied().unwrap_or(0);
    }
}

fn json_bytes<T: serde::Serialize>(value: &T) -> usize {
    serde_json::to_vec(value).map_or(0, |bytes| bytes.len())
}

/// How many of `items` stay when `excess` bytes must go; at least one goes.
fn kept<T: serde::Serialize>(items: &[T], excess: usize) -> usize {
    let share = excess as f64 / json_bytes(&items).max(1) as f64;
    let gone = (items.len() as f64 * share).ceil() as usize;
    items.len().saturating_sub(gone.max(1))
}

/// Hard serialized-payload ceiling: trim the code layer first (edges, then
/// files), then memory edges (strongest explicit/weighted first), then lowest
/// priority memory nodes. `total` counts always stay truthful; `shown`/degree
/// reflect what is actually in the payload.
fn trim_graph_to_budget(graph: &mut GraphData) {
    let mut memory_edges_sorted = false;
    while let Some(excess) = json_bytes(graph).checked_sub(GRAPH_PAYLOAD_BUDGET_BYTES + 1) {
        if !graph.code.edges.is_empty() {
            let keep = kept(&graph.code.edges, excess);
            graph.code.edges.truncate(keep);
            graph.code.shown_edges = graph.code.edges.len();
            recompute_code_degrees(&mut graph.code);
            continue;
        }
        if !graph.code.files.is_empty() {
            let keep = kept(&graph.code.files, excess);
            graph.code.files.truncate(keep);
            graph.code.shown_files = graph.code.files.len();
            let shown: HashSet<String> = graph
                .code
                .files
                .iter()
                .map(|file| file.id.clone())
                .collect();
            graph
                .code
                .edges
                .retain(|edge| shown.contains(&edge.source) && shown.contains(&edge.target));
            graph.code.shown_edges = graph.code.edges.len();
            recompute_code_degrees(&mut graph.code);
            continue;
        }
        if !graph.edges.is_empty() {
            if !memory_edges_sorted {
                graph.edges.sort_by(|a, b| {
                    a.semantic
                        .cmp(&b.semantic)
                        .then_with(|| {
                            b.weight
                                .partial_cmp(&a.weight)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| a.id.cmp(&b.id))
                });
                memory_edges_sorted = true;
            }
            let keep = kept(&graph.edges, excess);
            graph.edges.truncate(keep);
            recompute_memory_degrees(graph);
            continue;
        }
        if !graph.nodes.is_empty() {
            let keep = kept(&graph.nodes, excess);
            graph.nodes.truncate(keep);
            graph.shown = graph.nodes.len();
            let shown: HashSet<String> = graph.nodes.iter().map(|node| node.id.clone()).collect();
            graph
                .edges
                .retain(|edge| shown.contains(&edge.source) && shown.contains(&edge.target));
            recompute_memory_degrees(graph);
            continue;
        }
        break;
    }
}

/// File-level code graph for the Brain Map. Reads indexed rows, plus the
/// `Cargo.toml` of each indexed Rust library (no file system walk): every indexed file becomes a node, symbol calls are rolled up
/// to their defining files, and relative JS/TS plus Rust module imports are
/// resolved to target files. Raw symbol-level edges remain in SQLite; this
/// presentation layer is bounded and reports shown/total counts explicitly.
pub fn code_graph_data(store: &Store, project_id: &str) -> Result<CodeGraphData> {
    let project = store.require_project(project_id)?;
    let conn = store.conn();
    let total_files: i64 = conn.query_row(
        "SELECT COUNT(*) FROM code_files WHERE project_id = ?1",
        rusqlite::params![project_id],
        |r| r.get(0),
    )?;
    let total_symbols: i64 = conn.query_row(
        "SELECT COUNT(*) FROM code_symbols WHERE project_id = ?1",
        rusqlite::params![project_id],
        |r| r.get(0),
    )?;
    let raw_edges: i64 = conn.query_row(
        "SELECT COUNT(*) FROM code_edges WHERE project_id = ?1",
        rusqlite::params![project_id],
        |r| r.get(0),
    )?;

    // All indexed paths are used to resolve edges so `totalEdges` reflects the
    // whole project even when only the top files fit the display cap.
    let all_paths: HashSet<String> = {
        let mut stmt = conn.prepare("SELECT path FROM code_files WHERE project_id = ?1")?;
        let rows = stmt.query_map(rusqlite::params![project_id], |r| r.get::<_, String>(0))?;
        let mut out = HashSet::new();
        for row in rows {
            out.insert(row?);
        }
        out
    };

    let mut file_rows: Vec<(String, String, i64, i64, i64)> = {
        let mut stmt = conn.prepare(
            "SELECT path, lang, lines, tokens, symbols_count
             FROM code_files WHERE project_id = ?1
             ORDER BY lines DESC, symbols_count DESC, path LIMIT ?2",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![project_id, CODE_GRAPH_MAX_FILES as i64],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        out
    };

    let mut files: Vec<CodeGraphFile> = file_rows
        .drain(..)
        .map(|(path, lang, lines, tokens, symbols)| {
            let id = format!("code:{path}");
            let pos = brain_position(&id, crate::model::NodeKind::File);
            CodeGraphFile {
                id,
                path,
                lang,
                lines,
                tokens,
                symbols,
                degree: 0,
                pos,
            }
        })
        .collect();
    let index: HashMap<String, usize> = files
        .iter()
        .enumerate()
        .map(|(i, f)| (f.path.clone(), i))
        .collect();

    let mut agg: BTreeMap<(String, String), (u32, u32)> = BTreeMap::new();
    let mut called: HashMap<(String, String), Vec<(i64, String)>> = HashMap::new();
    let mut imported: HashMap<String, HashSet<String>> = HashMap::new();
    let crates = project
        .root_path
        .as_deref()
        .map(|root| workspace_crates(root, &all_paths))
        .unwrap_or_default();
    let packages = python_packages(project.root_path.as_deref(), &all_paths);
    let modules = go_modules(project.root_path.as_deref(), &all_paths);
    let mut go_files: HashMap<&str, Vec<String>> = HashMap::new();
    for path in all_paths.iter().filter(|p| language_family(p) == "go") {
        go_files
            .entry(folder_of(path))
            .or_default()
            .push(path.clone());
    }
    for files in go_files.values() {
        // The files of one folder see each other without an import.
        for path in files {
            let others = files.iter().filter(|other| *other != path);
            let seen = imported.entry(path.clone()).or_default();
            seen.extend(others.cloned());
        }
    }
    // Imports: only deterministic, resolvable module specifiers become edges.
    {
        let mut stmt = conn.prepare(
            "SELECT file_path, to_name FROM code_edges
             WHERE project_id = ?1 AND relation = 'imports'",
        )?;
        let rows = stmt.query_map(rusqlite::params![project_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (src, spec) = row?;
            if !all_paths.contains(&src) {
                continue;
            }
            if language_family(&src) == "go" {
                // A folder, not a file: which of its files is meant, only a
                // call tells.
                if let Some(folder) = go_folder(&modules, spec.trim()) {
                    let files = go_files.get(folder.as_str()).into_iter().flatten();
                    imported.entry(src).or_default().extend(files.cloned());
                }
                continue;
            }
            let resolved = match language_family(&src) {
                "py" => resolve_python_import(&all_paths, &packages, &src, spec.trim()),
                "rs" => resolve_code_import(&all_paths, &src, &spec)
                    .or_else(|| resolve_crate_import(&all_paths, &crates, spec.trim())),
                _ => resolve_code_import(&all_paths, &src, &spec),
            };
            let Some(dst) = resolved else {
                continue;
            };
            if dst == src || !all_paths.contains(&dst) {
                continue;
            }
            imported.entry(src.clone()).or_default().insert(dst.clone());
            let entry = agg.entry((src, dst)).or_insert((0, 0));
            entry.1 = entry.1.saturating_add(1);
        }
    }
    // Cross-file calls: resolved by name on every read. Stored symbol ids embed
    // line numbers, so an edit to one file would drop every link pointing at it.
    {
        let mut definitions: HashMap<String, Vec<String>> = HashMap::new();
        let mut stmt = conn.prepare(
            "SELECT DISTINCT name, file_path FROM code_symbols
             WHERE project_id = ?1 ORDER BY name, file_path",
        )?;
        let rows = stmt.query_map(rusqlite::params![project_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (name, path) = row?;
            definitions.entry(name).or_default().push(path);
        }
        let mut stmt = conn.prepare(
            "SELECT file_path, to_name, COUNT(*) FROM code_edges
             WHERE project_id = ?1 AND relation = 'calls'
             GROUP BY file_path, to_name",
        )?;
        let rows = stmt.query_map(rusqlite::params![project_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        let no_imports = HashSet::new();
        for row in rows {
            let (src, name, count) = row?;
            let Some(defined_in) = definitions.get(&name) else {
                continue;
            };
            let seen = imported.get(&src).unwrap_or(&no_imports);
            let Some(dst) = resolve_call_target(&src, &name, defined_in, seen) else {
                continue;
            };
            if !all_paths.contains(&src) || !all_paths.contains(dst) {
                continue;
            }
            let pair = (src, dst.to_string());
            called.entry(pair.clone()).or_default().push((count, name));
            let entry = agg.entry(pair).or_insert((0, 0));
            entry.0 = entry
                .0
                .saturating_add(count.clamp(0, u32::MAX as i64) as u32);
        }
    }

    let total_edges = agg.len();
    // Degree reflects every aggregated file edge touching a visible file
    // across the whole indexed project (before file/edge display caps).
    for (source, target) in agg.keys() {
        if let Some(&i) = index.get(source) {
            files[i].degree = files[i].degree.saturating_add(1);
        }
        if let Some(&i) = index.get(target) {
            files[i].degree = files[i].degree.saturating_add(1);
        }
    }
    let mut pairs: Vec<(String, String, u32, u32)> = agg
        .into_iter()
        .filter(|((source, target), _)| index.contains_key(source) && index.contains_key(target))
        .map(|((source, target), (calls, imports))| (source, target, calls, imports))
        .collect();
    pairs.sort_by(|a, b| {
        (b.2 + b.3)
            .cmp(&(a.2 + a.3))
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.cmp(&b.1))
    });
    let max_count = pairs
        .first()
        .map(|(_, _, calls, imports)| (*calls + *imports).max(1) as f64)
        .unwrap_or(1.0);
    pairs.truncate(CODE_GRAPH_MAX_EDGES);
    let mut edges = Vec::with_capacity(pairs.len());
    for (source, target, calls, imports) in pairs {
        let count = (calls + imports).max(1) as f64;
        let weight = ((1.0 + count.ln()) / (1.0 + max_count.ln())).clamp(0.2, 1.0);
        let pair = (source, target);
        let mut names = called.remove(&pair).unwrap_or_default();
        names.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        edges.push(CodeGraphEdge {
            source: format!("code:{}", pair.0),
            target: format!("code:{}", pair.1),
            calls,
            imports,
            name_count: names.len(),
            names: names
                .into_iter()
                .take(LINK_NAMES)
                .map(|(_, name)| name)
                .collect(),
            weight,
        });
    }

    Ok(CodeGraphData {
        shown_files: files.len(),
        files,
        total_files: total_files.max(0) as usize,
        total_symbols: total_symbols.max(0) as usize,
        total_edges,
        shown_edges: edges.len(),
        raw_edges: raw_edges.max(0) as usize,
        edges,
    })
}

/// Method names most standard libraries also define. A call to one of these says
/// nothing about a project file unless the caller imports that file.
pub(crate) const COMMON_CALL_NAMES: &[&str] = &[
    "add",
    "all",
    "any",
    "append",
    "apply",
    "as_ref",
    "as_str",
    "build",
    "call",
    "clear",
    "clone",
    "close",
    "collect",
    "contains",
    "count",
    "create",
    "default",
    "delete",
    "display",
    "drop",
    "each",
    "end",
    "entry",
    "eq",
    "err",
    "error",
    "exists",
    "extend",
    "filter",
    "find",
    "finish",
    "first",
    "flush",
    "fmt",
    "format",
    "from",
    "from_str",
    "get",
    "has",
    "hash",
    "index",
    "init",
    "insert",
    "into",
    "is_empty",
    "is_some",
    "items",
    "iter",
    "join",
    "keys",
    "kill",
    "last",
    "len",
    "list",
    "load",
    "lock",
    "log",
    "main",
    "map",
    "match",
    "max",
    "min",
    "new",
    "next",
    "ok",
    "open",
    "parse",
    "path",
    "pop",
    "push",
    "read",
    "remove",
    "render",
    "replace",
    "reset",
    "resolve",
    "run",
    "send",
    "set",
    "slice",
    "some",
    "sort",
    "spawn",
    "split",
    "start",
    "stop",
    "take",
    "test",
    "then",
    "to_string",
    "trim",
    "update",
    "value",
    "values",
    "with",
    "write",
];

fn is_test_path(path: &str) -> bool {
    crate::code_index::is_test_path(path)
}

/// Languages that can call each other directly share a family.
fn language_family(path: &str) -> &'static str {
    let ext = path
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" => "js",
        "rs" => "rs",
        "py" | "pyi" => "py",
        "go" => "go",
        _ => "other",
    }
}

/// Package folder of a source file: `crates/core` for `crates/core/src/a.rs`.
fn package_root(path: &str) -> &str {
    ["/src/", "/tests/", "/test/", "/scripts/"]
        .iter()
        .filter_map(|marker| path.find(marker))
        .min()
        .map_or("", |end| &path[..end])
}

/// Pick the file a call by bare name refers to, or `None` when it is the
/// caller's own function or when several files are equally likely. A missing
/// link is less harmful on a map than an invented one.
fn resolve_call_target<'a>(
    source: &str,
    name: &str,
    defined_in: &'a [String],
    imported: &HashSet<String>,
) -> Option<&'a str> {
    if defined_in.iter().any(|path| path == source) {
        return None;
    }
    let family = language_family(source);
    let from_test = is_test_path(source);
    let candidates: Vec<&str> = defined_in
        .iter()
        .map(String::as_str)
        .filter(|path| language_family(path) == family && (from_test || !is_test_path(path)))
        .collect();
    let only = |mut hits: Vec<&'a str>| (hits.len() == 1).then(|| hits.remove(0));
    let via_import: Vec<&str> = candidates
        .iter()
        .copied()
        .filter(|path| imported.contains(*path))
        .collect();
    if !via_import.is_empty() {
        return only(via_import);
    }
    if COMMON_CALL_NAMES.contains(&name) {
        return None;
    }
    if candidates.len() > 1 {
        let root = package_root(source);
        return only(
            candidates
                .into_iter()
                .filter(|path| package_root(path) == root && !is_test_path(path))
                .collect(),
        );
    }
    only(candidates)
}

fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// Folder and name of each Go module that has files here, the longest name
/// first: a module can lie inside another one.
fn go_modules(root: Option<&str>, files: &HashSet<String>) -> Vec<(String, String)> {
    const MAX_BYTES: u64 = 256 * 1024;
    let Some(root) = root.map(Path::new) else {
        return Vec::new();
    };
    let mut folders = BTreeSet::new();
    for path in files.iter().filter(|p| language_family(p) == "go") {
        let mut folder = folder_of(path);
        while folders.insert(folder) && !folder.is_empty() {
            folder = folder_of(folder);
        }
    }
    let mut out = Vec::new();
    for folder in folders {
        let file = root.join(folder).join("go.mod");
        let is_small =
            std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES);
        let Some(text) = is_small
            .then(|| std::fs::read_to_string(&file).ok())
            .flatten()
        else {
            continue;
        };
        let mut lines = text.lines().map(str::trim);
        if let Some(name) = lines.find_map(|l| l.strip_prefix("module ")) {
            let name = name.split("//").next().unwrap_or_default().trim();
            out.push((folder.to_string(), name.trim_matches('"').to_string()));
        }
    }
    out.sort_by_key(|(_, name)| std::cmp::Reverse(name.len()));
    out
}

/// The folder of this project that a Go import means.
fn go_folder(modules: &[(String, String)], spec: &str) -> Option<String> {
    modules.iter().find_map(|(folder, name)| {
        let rest = spec.strip_prefix(name.as_str())?;
        let rest = match rest.strip_prefix('/') {
            Some(rest) => rest,
            None if rest.is_empty() => "",
            None => return None,
        };
        lexical_join(folder, rest)
    })
}

fn lexical_join(base_dir: &str, spec: &str) -> Option<String> {
    let mut parts: Vec<&str> = if base_dir.is_empty() {
        Vec::new()
    } else {
        base_dir.split('/').filter(|s| !s.is_empty()).collect()
    };
    for seg in spec.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}

/// Find the crate `src` root of a Rust source path and its path inside `src`.
fn rust_src_root(source_path: &str) -> Option<(&str, &str)> {
    if let Some(pos) = source_path.find("/src/") {
        Some((&source_path[..pos + 4], &source_path[pos + 5..]))
    } else if let Some(rest) = source_path.strip_prefix("src/") {
        Some(("src", rest))
    } else {
        None
    }
}

/// Module path represented by a file relative to `src` (e.g. `foo/bar.rs` ->
/// `["foo", "bar"]`, `foo/mod.rs` -> `["foo"]`, `lib.rs` -> `[]`).
fn rust_module_path(rel_in_src: &str) -> Vec<String> {
    let mut parts: Vec<String> = rel_in_src
        .split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let Some(file) = parts.pop() else {
        return Vec::new();
    };
    let stem = file.strip_suffix(".rs").unwrap_or(&file);
    if stem != "mod" && stem != "lib" && stem != "main" {
        parts.push(stem.to_string());
    }
    parts
}

fn rust_module_file(
    files: &HashSet<String>,
    src_root: &str,
    module_parts: &[String],
) -> Option<String> {
    if module_parts.is_empty() {
        return None;
    }
    let joined = module_parts.join("/");
    let direct = format!("{src_root}/{joined}.rs");
    if files.contains(&direct) {
        return Some(direct);
    }
    let mod_rs = format!("{src_root}/{joined}/mod.rs");
    if files.contains(&mod_rs) {
        return Some(mod_rs);
    }
    None
}

fn resolve_rust_import(files: &HashSet<String>, source_path: &str, spec: &str) -> Option<String> {
    let (src_root, rel) = rust_src_root(source_path)?;
    let source_mod = rust_module_path(rel);
    let (base, rest): (Vec<String>, &str) = if let Some(r) = spec.strip_prefix("crate::") {
        (Vec::new(), r)
    } else if let Some(r) = spec.strip_prefix("self::") {
        (source_mod, r)
    } else {
        let mut r = spec;
        let mut base = source_mod;
        let mut matched = false;
        while let Some(next) = r.strip_prefix("super::") {
            matched = true;
            base.pop()?;
            r = next;
        }
        if !matched {
            return None;
        }
        (base, r)
    };
    let segs: Vec<&str> = rest
        .split("::")
        .filter(|s| !s.is_empty() && !s.contains('<'))
        .collect();
    if segs.is_empty() {
        return None;
    }
    // Try the full path first, then progressively shorter module prefixes:
    // `crate::error::Result` resolves through `src/error.rs`, while
    // `crate::foo::bar::Thing` resolves through `src/foo/bar.rs`.
    for take in (1..=segs.len()).rev() {
        let mut candidate = base.clone();
        candidate.extend(segs[..take].iter().map(|s| s.to_string()));
        if let Some(hit) = rust_module_file(files, src_root, &candidate) {
            return Some(hit);
        }
    }
    None
}

/// Name other crates use for a Cargo package: `[lib] name`, else the package
/// name, with `-` written as `_`.
fn crate_name(manifest: &str) -> Option<String> {
    let mut section = "";
    let (mut package, mut lib) = (None, None);
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            section = line;
        } else if let Some((key, value)) = line.split_once('=')
            && key.trim() == "name"
        {
            let name = value.split('"').nth(1).map(|n| n.replace('-', "_"));
            match section {
                "[package]" => package = name,
                "[lib]" => lib = name,
                _ => {}
            }
        }
    }
    lib.or(package)
}

/// Importable crate names of the workspace, with the `src` folder of each. A
/// name that two crates share is left out.
fn workspace_crates(root: &str, files: &HashSet<String>) -> HashMap<String, String> {
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for lib in files.iter().filter(|path| path.ends_with("src/lib.rs")) {
        let Some((src_root, "lib.rs")) = rust_src_root(lib) else {
            continue;
        };
        let manifest = format!("{}Cargo.toml", src_root.strip_suffix("src").unwrap_or(""));
        let manifest = crate::provenance::confined_file(root, &manifest)
            .and_then(|(path, _)| crate::skills::read_limited_utf8(&path, 256 * 1024));
        if let Some(name) = manifest.as_deref().and_then(crate_name) {
            found.entry(name).or_default().push(src_root.to_string());
        }
    }
    found
        .into_iter()
        .filter_map(|(name, mut roots)| (roots.len() == 1).then(|| (name, roots.remove(0))))
        .collect()
}

/// `use other_crate::module::Item`: the module file, or the crate's `lib.rs`
/// for an item the crate root exports.
fn resolve_crate_import(
    files: &HashSet<String>,
    crates: &HashMap<String, String>,
    spec: &str,
) -> Option<String> {
    let mut segs = spec.split("::");
    let src_root = crates.get(segs.next()?)?;
    let module: Vec<String> = segs
        .filter(|s| !s.is_empty() && !s.contains('<'))
        .map(str::to_string)
        .collect();
    for take in (1..=module.len()).rev() {
        if let Some(hit) = rust_module_file(files, src_root, &module[..take]) {
            return Some(hit);
        }
    }
    // Only a root item (`other_crate::Thing`, `other_crate::Kind::Variant`)
    // lives in lib.rs; an unresolved module path must not invent an import
    // edge. Rust names types in CamelCase and modules in snake_case.
    let first = module.first()?;
    (module.len() == 1 || first.starts_with(char::is_uppercase))
        .then(|| format!("{src_root}/lib.rs"))
}

/// Folders with an `__init__.py`. It is often empty, and the index leaves empty
/// files out, so the project folder is asked as well.
fn python_packages(root: Option<&str>, files: &HashSet<String>) -> HashSet<String> {
    let mut seen = HashSet::new();
    let mut found = HashSet::new();
    for path in files.iter().filter(|p| language_family(p) == "py") {
        let mut dir = path.as_str();
        while let Some((up, _)) = dir.rsplit_once('/') {
            dir = up;
            if !seen.insert(dir) {
                break;
            }
            let marker = format!("{dir}/__init__.py");
            if files.contains(&marker)
                || root.is_some_and(|r| std::path::Path::new(r).join(&marker).is_file())
            {
                found.insert(dir.to_string());
            }
        }
    }
    found
}

/// The file of a Python module, as Python would look for it: one dot is the
/// folder of the source, every further one the folder above. Without a dot the
/// search starts at the folder that holds the outermost package.
fn resolve_python_import(
    files: &HashSet<String>,
    packages: &HashSet<String>,
    source_path: &str,
    spec: &str,
) -> Option<String> {
    let above = |dir: &str| dir.rsplit_once('/').map_or("", |(up, _)| up).to_string();
    let module = |dir: &str, name: &str| {
        let path = [dir, &name.replace('.', "/")]
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("/");
        [format!("{path}.py"), format!("{path}/__init__.py")]
            .into_iter()
            .find(|p| files.contains(p))
    };
    let mut dir = above(source_path);
    let name = spec.trim_start_matches('.');
    let dots = spec.len() - name.len();
    if dots > 0 {
        for _ in 1..dots {
            if dir.is_empty() {
                return None;
            }
            dir = above(&dir);
        }
        return module(&dir, name);
    }
    while packages.contains(&dir) {
        dir = above(&dir);
    }
    // Tests and scripts start from the project folder or its `src`.
    [dir.as_str(), "", "src"]
        .into_iter()
        .find_map(|root| module(root, name))
}

fn resolve_code_import(files: &HashSet<String>, source_path: &str, spec: &str) -> Option<String> {
    let spec = spec.trim();
    if spec.is_empty() || spec.len() > 200 {
        return None;
    }
    if spec.starts_with('.') {
        let base_dir = source_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        let joined = lexical_join(base_dir, spec)?;
        let mut candidates = vec![joined.clone()];
        for ext in ["ts", "tsx", "js", "jsx", "mjs", "cjs", "json", "css"] {
            candidates.push(format!("{joined}.{ext}"));
        }
        for idx in ["index.ts", "index.tsx", "index.js", "index.jsx"] {
            candidates.push(format!("{joined}/{idx}"));
        }
        return candidates.into_iter().find(|c| files.contains(c));
    }
    if spec.starts_with("crate::") || spec.starts_with("self::") || spec.starts_with("super::") {
        return resolve_rust_import(files, source_path, spec);
    }
    None
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeLite {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub status: String,
    pub confidence: f64,
    pub region: String,
    pub summary: String,
    pub file_path: Option<String>,
    pub source_url: Option<String>,
    pub updated_at: i64,
    /// Local reference check (resolved / unverifiable); absent when unchecked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<crate::provenance::Provenance>,
    /// Present (`true`) only when the linked file changed since the node was saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale: Option<bool>,
}

impl NodeLite {
    pub fn from_node(n: &Node) -> Self {
        Self {
            id: n.id.clone(),
            kind: n.kind.as_str().to_string(),
            title: n.title.clone(),
            status: n.status.clone(),
            confidence: n.confidence.unwrap_or(0.5),
            region: n.kind.region().to_string(),
            summary: n
                .summary
                .clone()
                .unwrap_or_else(|| crate::util::truncate_words(&collapse_ws(&n.content), 160)),
            file_path: n.file_path.clone(),
            source_url: n.source_url.clone(),
            updated_at: n.updated_at,
            provenance: n.provenance.clone(),
            stale: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkView {
    pub edge: Edge,
    pub other: NodeLite,
    /// "out" when the inspected node is edge.from, "in" otherwise.
    pub direction: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeDetail {
    pub node: Node,
    pub links: Vec<LinkView>,
    pub evidence_count: usize,
    pub contradiction_count: usize,
}

pub fn node_detail(store: &Store, project_id: &str, node_id: &str) -> Result<NodeDetail> {
    let node = store.get_node_scoped(project_id, node_id)?;
    let edges = store.node_edges(project_id, node_id)?;
    let mut links = Vec::with_capacity(edges.len());
    let mut evidence_count = 0usize;
    let mut contradiction_count = 0usize;
    for edge in edges {
        let (other_id, direction) = if edge.from_id == node_id {
            (&edge.to_id, "out")
        } else {
            (&edge.from_id, "in")
        };
        if let Ok(other) = store.get_node_scoped(project_id, other_id)
            && crate::review::is_approved(store.conn(), &other.id)?
        {
            if edge.relation == "supports" && edge.to_id == node_id {
                evidence_count += 1;
            }
            if edge.relation == "contradicts" {
                contradiction_count += 1;
            }
            links.push(LinkView {
                edge,
                other: NodeLite::from_node(&other),
                direction: direction.to_string(),
            });
        }
    }
    links.sort_by(|a, b| {
        b.edge
            .weight
            .partial_cmp(&a.edge.weight)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(NodeDetail {
        node,
        links,
        evidence_count,
        contradiction_count,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchLite {
    pub node: NodeLite,
    pub score: f32,
    pub lexical: f32,
    pub semantic: f32,
}

pub fn search_lite(
    store: &Store,
    project_id: &str,
    query: &str,
    kind: Option<NodeKind>,
    limit: usize,
) -> Result<Vec<SearchLite>> {
    let hits: Vec<SearchHit> = store.find_memories(project_id, query, kind, limit)?.hits;
    Ok(hits
        .into_iter()
        .map(|h| {
            let mut node = NodeLite::from_node(&h.node);
            node.stale = h.stale;
            SearchLite {
                node,
                score: h.score,
                lexical: h.lexical,
                semantic: h.semantic,
            }
        })
        .collect())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub stats: ProjectStats,
    pub recent: Vec<NodeLite>,
    pub regions: Vec<RegionCount>,
    pub verified_ratio: f64,
    pub tokens_saved: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegionCount {
    pub region: String,
    pub count: i64,
}

pub fn overview(store: &Store, project_id: &str) -> Result<Overview> {
    let stats = store.stats(project_id)?;
    let recent_nodes = store.recent_nodes(project_id, 8)?;
    let recent = recent_nodes.iter().map(NodeLite::from_node).collect();
    let mut region_counts: HashMap<&'static str, i64> = HashMap::new();
    for k in NodeKind::ALL {
        region_counts.insert(k.region(), 0);
    }
    for (kind_str, count) in &stats.by_kind {
        if let Ok(kind) = NodeKind::parse(kind_str) {
            *region_counts.entry(kind.region()).or_insert(0) += count;
        }
    }
    let regions = [
        "prefrontal",
        "frontal",
        "temporal",
        "parietal",
        "occipital",
        "limbic",
        "cerebellum",
    ]
    .iter()
    .map(|r| RegionCount {
        region: (*r).to_string(),
        count: *region_counts.get(r).unwrap_or(&0),
    })
    .collect();
    let verified_ratio = if stats.claims_total > 0 {
        stats.claims_verified as f64 / stats.claims_total as f64
    } else {
        0.0
    };
    let tokens_saved = (stats.context_tokens_naive - stats.context_tokens_served).max(0);
    Ok(Overview {
        stats,
        recent,
        regions,
        verified_ratio,
        tokens_saved,
    })
}
