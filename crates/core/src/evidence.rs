//! Read-only evidence trail and contradiction visibility for a memory node.
//!
//! Uses the existing review semantics: a node is approved when it has no
//! `review_items` row or its state is `approved`; pending/rejected captures
//! never count as support or contradiction. Secret-tagged nodes are withheld.
//! Supports/contradicts edges also carry a content digest pin captured when the
//! edge was created; only current pinned approved trusted evidence counts.

use serde::{Deserialize, Serialize};

use crate::error::{CortexError, Result};
use crate::model::tags_mark_secret;
use crate::redact::sanitize_untrusted;
use crate::store::{Store, status_is_trusted_evidence};
use crate::util::{collapse_ws, truncate_words};

pub const DISPUTED_WARNING: &str = "DISPUTED (approved contradiction)";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceTrailEntry {
    pub node_id: String,
    pub kind: String,
    pub status: String,
    pub title: String,
    /// "pinned" (digest matches current content), "unpinned" (legacy edge with
    /// no digest) or "stale" (content changed since the edge was pinned).
    pub pin_state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceTrail {
    pub node_id: String,
    pub kind: String,
    pub status: String,
    pub title: String,
    pub summary: String,
    pub confidence: Option<f64>,
    pub source_url: Option<String>,
    pub file_path: Option<String>,
    pub approved_trusted_supports: Vec<EvidenceTrailEntry>,
    pub approved_contradictions: Vec<EvidenceTrailEntry>,
    pub unpinned_supports: Vec<EvidenceTrailEntry>,
    pub stale_supports: Vec<EvidenceTrailEntry>,
    pub unpinned_contradictions: Vec<EvidenceTrailEntry>,
    pub stale_contradictions: Vec<EvidenceTrailEntry>,
    pub gaps: Vec<String>,
    pub mixed_recorded_outcomes: bool,
}

struct RelationEvidence {
    pinned: Vec<EvidenceTrailEntry>,
    unpinned: Vec<EvidenceTrailEntry>,
    stale: Vec<EvidenceTrailEntry>,
}

impl Store {
    fn trusted_relation_entries(
        &self,
        project_id: &str,
        node_id: &str,
        relation: &str,
    ) -> Result<RelationEvidence> {
        let mut evidence = RelationEvidence {
            pinned: Vec::new(),
            unpinned: Vec::new(),
            stale: Vec::new(),
        };
        for edge in self.node_edges(project_id, node_id)? {
            if edge.relation != relation {
                continue;
            }
            let other_id = if relation == "supports" {
                if edge.to_id != node_id {
                    continue;
                }
                edge.from_id.as_str()
            } else if edge.from_id == node_id {
                edge.to_id.as_str()
            } else {
                edge.from_id.as_str()
            };
            let Ok(other) = self.get_node_scoped(project_id, other_id) else {
                continue;
            };
            if tags_mark_secret(&other.tags)
                || !status_is_trusted_evidence(&other.status)
                || !crate::review::is_approved(&self.conn, &other.id)?
            {
                continue;
            }
            let pin_state = match edge.pinned_hash.as_deref() {
                None => "unpinned",
                Some(pin) if pin == other.content_hash => "pinned",
                Some(_) => "stale",
            };
            let (safe_title, _) = sanitize_untrusted(&collapse_ws(&other.title));
            let entry = EvidenceTrailEntry {
                node_id: other.id,
                kind: other.kind.as_str().to_string(),
                status: other.status,
                title: truncate_words(&safe_title, 120),
                pin_state: pin_state.to_string(),
            };
            match pin_state {
                "pinned" => evidence.pinned.push(entry),
                "unpinned" => evidence.unpinned.push(entry),
                _ => evidence.stale.push(entry),
            }
        }
        evidence.pinned.sort_by(|a, b| a.node_id.cmp(&b.node_id));
        evidence.unpinned.sort_by(|a, b| a.node_id.cmp(&b.node_id));
        evidence.stale.sort_by(|a, b| a.node_id.cmp(&b.node_id));
        Ok(evidence)
    }

    fn approved_trusted_relation_entries(
        &self,
        project_id: &str,
        node_id: &str,
        relation: &str,
    ) -> Result<Vec<EvidenceTrailEntry>> {
        Ok(self
            .trusted_relation_entries(project_id, node_id, relation)?
            .pinned)
    }

    /// True when `node_id` has at least one approved, trusted contradiction
    /// whose content digest pin still matches the evidence node.
    pub fn node_has_approved_trusted_contradiction(
        &self,
        project_id: &str,
        node_id: &str,
    ) -> Result<bool> {
        Ok(!self
            .approved_trusted_relation_entries(project_id, node_id, "contradicts")?
            .is_empty())
    }

    /// Read-only evidence trail for a node: summary, approved trusted supports,
    /// approved trusted contradictions, explicit unpinned/stale lists, gaps and
    /// mixed-outcome visibility. Secret-tagged targets return an error without
    /// echoing the ID or content; secret-tagged evidence entries are omitted
    /// entirely.
    pub fn evidence_trail(&self, project_id: &str, node_id: &str) -> Result<EvidenceTrail> {
        let project = self.require_project(project_id)?;
        let node = self.get_node_scoped(project_id, node_id)?;
        if tags_mark_secret(&node.tags) {
            return Err(CortexError::security(
                "evidence trail withheld for a secret-tagged node",
            ));
        }
        if crate::review::review_state_for(&self.conn, &node.id)? != "approved" {
            return Err(CortexError::invalid(
                "evidence trail unavailable for a pending or rejected capture",
            ));
        }
        let support_ev = self.trusted_relation_entries(project_id, &node.id, "supports")?;
        let contra_ev = self.trusted_relation_entries(project_id, &node.id, "contradicts")?;
        let supports = support_ev.pinned;
        let unpinned_supports = support_ev.unpinned;
        let stale_supports = support_ev.stale;
        let contradictions = contra_ev.pinned;
        let unpinned_contradictions = contra_ev.unpinned;
        let stale_contradictions = contra_ev.stale;
        let mut gaps = Vec::new();
        if supports.is_empty() {
            if !unpinned_supports.is_empty() {
                gaps.push("support_unpinned".to_string());
            } else if !stale_supports.is_empty() {
                gaps.push("support_stale".to_string());
            } else if node
                .source_url
                .as_deref()
                .is_some_and(|u| !u.trim().is_empty())
            {
                gaps.push("url_only".to_string());
            } else {
                gaps.push("no_support".to_string());
            }
        }
        if node
            .provenance
            .as_ref()
            .is_some_and(|p| p.grade == "unverifiable")
        {
            gaps.push("provenance_unverifiable".to_string());
        }
        let file_stale = match (node.file_path.as_deref(), node.file_fingerprint.as_deref()) {
            (Some(fp), Some(stored)) => {
                crate::provenance::file_changed(project.root_path.as_deref(), fp, stored)
            }
            _ => false,
        };
        if file_stale {
            gaps.push("file_stale".to_string());
        }
        let (safe_title, _) = sanitize_untrusted(&collapse_ws(&node.title));
        let raw_summary = node
            .summary
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&node.content);
        let (safe_summary, _) = sanitize_untrusted(raw_summary);
        let summary = truncate_words(&collapse_ws(&safe_summary), 400);
        let mixed_recorded_outcomes = !supports.is_empty() && !contradictions.is_empty();
        Ok(EvidenceTrail {
            node_id: node.id,
            kind: node.kind.as_str().to_string(),
            status: node.status,
            title: truncate_words(&safe_title, 160),
            summary,
            confidence: node.confidence,
            source_url: node.source_url,
            file_path: node.file_path,
            approved_trusted_supports: supports,
            approved_contradictions: contradictions,
            unpinned_supports,
            stale_supports,
            unpinned_contradictions,
            stale_contradictions,
            gaps,
            mixed_recorded_outcomes,
        })
    }
}
