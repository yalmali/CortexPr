use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::{CortexError, Result};

/// Memory node kinds. The kind determines its brain region, default status,
/// validation rules and how the graph renders it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Fact,
    Decision,
    DeadEnd,
    File,
    Symbol,
    Source,
    Claim,
    Idea,
    Task,
    Note,
}

impl NodeKind {
    pub const ALL: [NodeKind; 10] = [
        NodeKind::Fact,
        NodeKind::Decision,
        NodeKind::DeadEnd,
        NodeKind::File,
        NodeKind::Symbol,
        NodeKind::Source,
        NodeKind::Claim,
        NodeKind::Idea,
        NodeKind::Task,
        NodeKind::Note,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            NodeKind::Fact => "fact",
            NodeKind::Decision => "decision",
            NodeKind::DeadEnd => "dead_end",
            NodeKind::File => "file",
            NodeKind::Symbol => "symbol",
            NodeKind::Source => "source",
            NodeKind::Claim => "claim",
            NodeKind::Idea => "idea",
            NodeKind::Task => "task",
            NodeKind::Note => "note",
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "fact" => Ok(NodeKind::Fact),
            "decision" => Ok(NodeKind::Decision),
            "dead_end" | "dead-end" | "deadend" => Ok(NodeKind::DeadEnd),
            "file" => Ok(NodeKind::File),
            "symbol" => Ok(NodeKind::Symbol),
            "source" => Ok(NodeKind::Source),
            "claim" => Ok(NodeKind::Claim),
            "idea" => Ok(NodeKind::Idea),
            "task" => Ok(NodeKind::Task),
            "note" => Ok(NodeKind::Note),
            other => Err(CortexError::invalid(format!(
                "unknown kind '{other}'; valid: fact, decision, dead_end, file, symbol, source, claim, idea, task, note"
            ))),
        }
    }

    pub fn default_status(self) -> &'static str {
        match self {
            NodeKind::Fact => "unverified",
            NodeKind::Decision => "accepted",
            NodeKind::DeadEnd => "confirmed",
            NodeKind::File | NodeKind::Symbol => "current",
            NodeKind::Source => "retrieved",
            NodeKind::Claim => "hypothesis",
            NodeKind::Idea => "proposed",
            NodeKind::Task => "open",
            NodeKind::Note => "unverified",
        }
    }

    pub fn allowed_statuses(self) -> &'static [&'static str] {
        match self {
            NodeKind::Fact => &["verified", "unverified", "derived", "refuted"],
            NodeKind::Decision => &["proposed", "accepted", "superseded"],
            NodeKind::DeadEnd => &["confirmed", "suspected"],
            NodeKind::File | NodeKind::Symbol => &["current", "stale", "missing"],
            NodeKind::Source => &["retrieved", "unreachable", "paywalled", "suspicious"],
            NodeKind::Claim => &["verified", "derived", "hypothesis", "refuted"],
            NodeKind::Idea => &["proposed", "exploring", "validated", "parked", "rejected"],
            NodeKind::Task => &["open", "in_progress", "done", "blocked"],
            NodeKind::Note => &["unverified", "verified", "hypothesis"],
        }
    }

    /// Brain region used for layout and UI legend.
    pub fn region(self) -> &'static str {
        match self {
            NodeKind::Decision | NodeKind::Task => "prefrontal",
            NodeKind::Idea => "frontal",
            NodeKind::Fact | NodeKind::Source => "temporal",
            NodeKind::File | NodeKind::Symbol => "parietal",
            NodeKind::DeadEnd => "limbic",
            NodeKind::Claim => "occipital",
            NodeKind::Note => "cerebellum",
        }
    }

    /// True when the status asserts a fact and therefore needs evidence.
    pub fn status_requires_evidence(status: &str) -> bool {
        matches!(status, "verified" | "derived")
    }
}

impl fmt::Display for NodeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for NodeKind {
    type Err = CortexError;
    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

pub fn validate_status(kind: NodeKind, status: &str) -> Result<()> {
    let status = status.trim();
    if kind.allowed_statuses().contains(&status) {
        Ok(())
    } else {
        let hint = match (kind, status) {
            (NodeKind::Fact, "hypothesis") => {
                " (an unproven fact is 'unverified'; use kind 'claim' for a 'hypothesis')"
            }
            (NodeKind::Claim, "unverified") => {
                " (an unproven claim is a 'hypothesis'; use kind 'fact' for 'unverified')"
            }
            _ => "",
        };
        Err(CortexError::InvalidStatus {
            value: crate::util::truncate_chars(&crate::redact::sanitize_line(status).0, 60),
            kind: kind.as_str(),
            allowed: kind.allowed_statuses().to_vec(),
            hint,
        })
    }
}

pub fn default_confidence(kind: NodeKind, status: &str) -> f64 {
    match status {
        "verified" => 0.95,
        "derived" => 0.75,
        "confirmed" => 0.9,
        "accepted" | "validated" => 0.85,
        "refuted" | "rejected" | "superseded" | "unreachable" | "suspicious" | "missing" => 0.9,
        "current" | "retrieved" | "done" => 0.8,
        "hypothesis" | "suspected" | "exploring" | "open" => 0.4,
        "proposed" | "parked" | "blocked" | "stale" | "paywalled" => 0.5,
        _ => match kind {
            NodeKind::Fact | NodeKind::Claim => 0.45,
            _ => 0.6,
        },
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub root_path: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: String,
    pub project_id: String,
    pub kind: NodeKind,
    pub title: String,
    pub content: String,
    pub summary: Option<String>,
    pub status: String,
    pub confidence: Option<f64>,
    pub source_url: Option<String>,
    pub file_path: Option<String>,
    pub content_hash: String,
    pub tags: Vec<String>,
    pub meta: serde_json::Value,
    pub importance: f64,
    pub access_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
    /// Local reference check recorded at write/update time. `None` for legacy
    /// nodes and for nodes without checkable local references.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<crate::provenance::Provenance>,
    /// BLAKE3 fingerprint of the linked workspace file at write time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_fingerprint: Option<String>,
    /// Bitemporal validity window: when the node became valid/known and when it
    /// stopped being active (`None` while active).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_from: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_to: Option<i64>,
}

/// Statuses that retire a node from active retrieval. The row and its history
/// stay in SQLite; only its validity window closes.
pub fn status_is_invalid(status: &str) -> bool {
    matches!(status, "superseded" | "refuted" | "rejected" | "missing")
}

/// Reserved sensitivity convention: nodes tagged `secret` (case-insensitive)
/// are never auto-included in context packs; explicit search can still find
/// them for an authorized local caller.
pub fn tags_mark_secret(tags: &[String]) -> bool {
    tags.iter().any(|t| {
        let t = t.trim().to_ascii_lowercase();
        t == "secret" || t == "sensitivity:secret"
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Edge {
    pub id: i64,
    pub project_id: String,
    pub from_id: String,
    pub to_id: String,
    pub relation: String,
    pub weight: f64,
    pub note: Option<String>,
    pub created_at: i64,
    /// Content digest of the evidence/counter node captured when a
    /// supports/contradicts edge was created (NULL on legacy edges).
    #[serde(default)]
    pub pinned_hash: Option<String>,
}

pub const EXPLICIT_RELATIONS: &[&str] = &[
    "supports",
    "contradicts",
    "derived_from",
    "supersedes",
    "references",
    "relates_to",
    "part_of",
    "blocks",
    "fixes",
    "dead_end_for",
    "touches",
];

pub const SEMANTIC_RELATION: &str = "similar_to";

pub fn validate_relation(relation: &str) -> Result<()> {
    let r = relation.trim().to_ascii_lowercase();
    if r == SEMANTIC_RELATION || EXPLICIT_RELATIONS.contains(&r.as_str()) {
        Ok(())
    } else {
        let mut allowed: Vec<&'static str> = EXPLICIT_RELATIONS.to_vec();
        allowed.push(SEMANTIC_RELATION);
        Err(CortexError::InvalidRelation {
            value: crate::util::truncate_chars(&crate::redact::sanitize_line(relation).0, 60),
            allowed,
        })
    }
}

/// Input accepted by `remember` (MCP tool) and the CLI.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RememberInput {
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub confidence: Option<f64>,
    #[serde(default)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub file_path: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub evidence_ids: Vec<String>,
    #[serde(default)]
    pub contradicts_ids: Vec<String>,
    #[serde(default)]
    pub meta: Option<serde_json::Value>,
    /// Store as a pending capture (hidden from recall until reviewed).
    #[serde(default)]
    pub capture: bool,
    /// The caller is an agent: it may not overwrite what a person edited.
    #[serde(skip)]
    pub by_agent: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RememberOutcome {
    pub node: Node,
    pub deduped: bool,
    pub redacted: bool,
    pub edges_added: usize,
    pub similar: Vec<SimilarNode>,
    /// `approved` or `pending` (capture queue state; rejected nodes never
    /// reach this outcome).
    pub review_state: String,
    /// A person edited this memory, so the agent's change was only proposed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimilarNode {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub score: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub node: Node,
    pub score: f32,
    pub lexical: f32,
    pub semantic: f32,
    /// Present (`true`) only when the linked workspace file changed since save.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectStats {
    pub project_id: String,
    pub total_nodes: i64,
    pub total_edges: i64,
    pub by_kind: std::collections::BTreeMap<String, i64>,
    pub by_status: std::collections::BTreeMap<String, i64>,
    pub claims_total: i64,
    pub claims_verified: i64,
    pub context_packs: i64,
    pub context_tokens_served: i64,
    pub context_tokens_naive: i64,
    pub checkpoints: i64,
    pub verifications: i64,
    pub verifications_failed: i64,
    pub db_bytes: u64,
}
