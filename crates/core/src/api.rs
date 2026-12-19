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
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
}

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
    let nodes = store.all_nodes(project_id)?;
    let edges = store.all_edges(project_id)?;
    let mut degree: HashMap<&str, u32> = HashMap::new();
    for e in &edges {
        *degree.entry(e.from_id.as_str()).or_insert(0) += 1;
        *degree.entry(e.to_id.as_str()).or_insert(0) += 1;
    }
    let graph_nodes: Vec<GraphNode> = nodes
        .iter()
        .map(|n| GraphNode {
            id: n.id.clone(),
            kind: n.kind.as_str().to_string(),
            title: n.title.clone(),
            summary: n
                .summary
                .clone()
                .unwrap_or_else(|| crate::util::truncate_words(&collapse_ws(&n.content), 180)),
            status: n.status.clone(),
            confidence: n.confidence.unwrap_or(0.5),
            region: n.kind.region().to_string(),
            pos: brain_position(&n.id, n.kind),
            importance: n.importance,
            degree: *degree.get(n.id.as_str()).unwrap_or(&0),
            tags: n.tags.clone(),
            file_path: n.file_path.clone(),
            source_url: n.source_url.clone(),
            created_at: n.created_at,
            updated_at: n.updated_at,
            access_count: n.access_count,
        })
        .collect();

    // If a project grows huge, keep the strongest edges so the renderer stays
    // fluid; explicit links always win over semantic similarity edges.
    let max_edges = 12_000usize;
    let mut graph_edges: Vec<GraphEdge> = edges
        .iter()
        .map(|e| GraphEdge {
            id: e.id,
            source: e.from_id.clone(),
            target: e.to_id.clone(),
            relation: e.relation.clone(),
            weight: e.weight,
            semantic: e.relation == SEMANTIC_RELATION,
            note: e.note.clone(),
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
        if edge.relation == "supports" && edge.to_id == node_id {
            evidence_count += 1;
        }
        if edge.relation == "contradicts" {
            contradiction_count += 1;
        }
        if let Ok(other) = store.get_node_scoped(project_id, other_id) {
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
        .map(|h| SearchLite {
            node: NodeLite::from_node(&h.node),
            score: h.score,
            lexical: h.lexical,
            semantic: h.semantic,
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
