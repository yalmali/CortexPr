//! Presentation DTOs and read helpers shared by the desktop GUI (and any future
//! local daemon / web client). Keeping them in core makes the graph layout,
//! detail view and search behavior unit-testable without a webview.

use std::collections::HashMap;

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
}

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
    Ok(GraphData {
        shown: graph_nodes.len(),
        total,
        nodes: graph_nodes,
        edges: graph_edges,
    })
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
    let hits: Vec<SearchHit> = store.hybrid_search(project_id, query, kind, limit)?;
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
