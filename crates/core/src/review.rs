//! Capture ≠ belief: a small review queue for agent-written captures.
//!
//! Normal memories are approved immediately (no `review_items` row). A capture
//! written with `capture: true` gets a `review_items` row in `pending` state
//! and is hidden from search, context packs, graph/overview and evidence
//! checks until a human approves it. Rejection keeps the node (tombstone) and
//! records an append-only review event with the reason; approving requires a
//! closed-set evidence kind (`test`, `commit`, `file`, `user`) and a non-empty
//! reference (a test name for `test`).

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::error::{CortexError, Result};
use crate::model::{Node, NodeKind};
use crate::redact::redact_secrets;
use crate::store::Store;
use crate::util::{collapse_ws, now_ms};

pub const EVIDENCE_KINDS: [&str; 4] = ["test", "commit", "file", "user"];
pub const MAX_REVIEW_REASON: usize = 500;
pub const MAX_EVIDENCE_REF: usize = 300;

type ReviewRow = (
    String,
    String,
    String,
    String,
    String,
    i64,
    Option<i64>,
    Option<String>,
);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewItem {
    pub node: Node,
    pub state: String,
    pub reason: String,
    pub evidence_kind: String,
    pub evidence_ref: String,
    pub captured_at: i64,
    pub reviewed_at: Option<i64>,
    /// Content digest pin state without exposing the raw digest:
    /// "pinned" (matches current node content), "stale" (captured content
    /// changed since capture) or "unpinned" (legacy capture with no digest).
    pub pin_state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewEvent {
    pub id: i64,
    pub node_id: String,
    pub decision: String,
    pub reason: String,
    pub evidence_kind: String,
    pub evidence_ref: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewCounts {
    pub pending: i64,
    pub approved: i64,
    pub rejected: i64,
}

/// Current review state for a node. No row means `approved` (normal memory).
pub(crate) fn review_state_for(conn: &Connection, node_id: &str) -> Result<String> {
    let state: Option<String> = conn
        .query_row(
            "SELECT state FROM review_items WHERE node_id = ?1",
            [node_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(state.unwrap_or_else(|| "approved".to_string()))
}

pub(crate) fn is_approved(conn: &Connection, node_id: &str) -> Result<bool> {
    Ok(review_state_for(conn, node_id)? == "approved")
}

fn pin_state_for(stored: Option<&str>, current: &str) -> &'static str {
    match stored {
        Some(pin) if pin == current => "pinned",
        Some(_) => "stale",
        None => "unpinned",
    }
}

/// Record a new pending capture inside the caller's remember transaction.
pub(crate) fn record_capture(
    conn: &Connection,
    project_id: &str,
    node_id: &str,
    now: i64,
) -> Result<()> {
    // Pin the captured node's content digest at capture time. Existing rows
    // migrated from schema v14 stay NULL and are treated as unpinned.
    let content_hash: String = conn.query_row(
        "SELECT content_hash FROM nodes WHERE id = ?1 AND project_id = ?2",
        params![node_id, project_id],
        |r| r.get(0),
    )?;
    conn.execute(
        "INSERT INTO review_items(node_id, project_id, state, created_at, content_hash)
         VALUES (?1, ?2, 'pending', ?3, ?4)",
        params![node_id, project_id, now, content_hash],
    )?;
    conn.execute(
        "INSERT INTO review_events(node_id, project_id, decision, reason, created_at)
         VALUES (?1, ?2, 'captured', 'captured without review', ?3)",
        params![node_id, project_id, now],
    )?;
    Ok(())
}

/// Strip ANSI/control/bidi characters, collapse whitespace, redact secrets
/// and enforce the length limit on the final stored value.
fn clean_review_text(
    raw: &str,
    max: usize,
    required_msg: &str,
    too_long_msg: &str,
) -> Result<String> {
    let stripped = crate::redact::strip_control_chars(raw);
    let collapsed = collapse_ws(stripped.trim());
    if collapsed.is_empty() {
        return Err(CortexError::validation(required_msg));
    }
    if collapsed.chars().count() > max {
        return Err(CortexError::validation(too_long_msg));
    }
    let (redacted, _) = redact_secrets(&collapsed);
    let clean = collapse_ws(redacted.trim());
    if clean.is_empty() {
        return Err(CortexError::validation(required_msg));
    }
    if clean.chars().count() > max {
        return Err(CortexError::validation(too_long_msg));
    }
    Ok(clean)
}

fn clean_reason(raw: &str) -> Result<String> {
    clean_review_text(
        raw,
        MAX_REVIEW_REASON,
        "a review reason is required (say why this capture is accepted or rejected)",
        &format!("review reason too long (max {MAX_REVIEW_REASON} chars)"),
    )
}

fn clean_evidence(kind: &str, reference: &str) -> Result<(String, String)> {
    let kind = kind.trim().to_ascii_lowercase();
    if !EVIDENCE_KINDS.contains(&kind.as_str()) {
        return Err(CortexError::validation(format!(
            "evidence kind must be one of: {}",
            EVIDENCE_KINDS.join(", ")
        )));
    }
    let reference = clean_review_text(
        reference,
        MAX_EVIDENCE_REF,
        "evidence ref is required (test name for test, commit sha, file path or user)",
        &format!("evidence ref too long (max {MAX_EVIDENCE_REF} chars)"),
    )?;
    Ok((kind, reference))
}

impl Store {
    pub fn review_state(&self, project_id: &str, node_id: &str) -> Result<String> {
        self.get_node_scoped(project_id, node_id)?;
        review_state_for(&self.conn, node_id)
    }

    /// List captured candidates (default `pending`; `all` includes reviewed).
    pub fn review_queue(
        &self,
        project_id: &str,
        state: Option<&str>,
        kind: Option<NodeKind>,
        limit: usize,
    ) -> Result<Vec<ReviewItem>> {
        self.require_project(project_id)?;
        let filter = state
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "pending".to_string());
        let state_opt: Option<&str> = match filter.as_str() {
            "pending" => Some("pending"),
            "approved" => Some("approved"),
            "rejected" => Some("rejected"),
            "all" | "any" => None,
            other => {
                return Err(CortexError::validation(format!(
                    "unknown review state '{other}'; use pending, approved, rejected or all"
                )));
            }
        };
        let kind_str = kind.map(|k| k.as_str().to_string());
        let limit = limit.clamp(1, 500);
        let rows: Vec<ReviewRow> = {
            let mut stmt = self.conn.prepare(
                "SELECT ri.node_id, ri.state, ri.reason, ri.evidence_kind, ri.evidence_ref,
                        ri.created_at, ri.reviewed_at, ri.content_hash
                 FROM review_items ri
                 JOIN nodes n ON n.id = ri.node_id
                 WHERE ri.project_id = ?1
                   AND (?3 IS NULL OR ri.state = ?3)
                   AND (?4 IS NULL OR n.kind = ?4)
                 ORDER BY ri.created_at DESC, ri.node_id
                 LIMIT ?2",
            )?;
            let mapped = stmt.query_map(
                params![project_id, limit as i64, state_opt, kind_str.as_deref()],
                |r| {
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
                },
            )?;
            let mut out = Vec::new();
            for row in mapped {
                out.push(row?);
            }
            out
        };
        let mut items = Vec::with_capacity(rows.len());
        for (
            node_id,
            state,
            reason,
            evidence_kind,
            evidence_ref,
            captured_at,
            reviewed_at,
            content_hash,
        ) in rows
        {
            let node = self.get_node_scoped(project_id, &node_id)?;
            let pin_state = pin_state_for(content_hash.as_deref(), &node.content_hash).to_string();
            items.push(ReviewItem {
                node,
                state,
                reason,
                evidence_kind,
                evidence_ref,
                captured_at,
                reviewed_at,
                pin_state,
            });
        }
        Ok(items)
    }

    pub fn review_item(&self, project_id: &str, node_id: &str) -> Result<ReviewItem> {
        let node = self.get_node_scoped(project_id, node_id)?;
        type ReviewRow = (
            String,
            String,
            String,
            String,
            i64,
            Option<i64>,
            Option<String>,
        );
        let row: Option<ReviewRow> = self
            .conn
            .query_row(
                "SELECT state, reason, evidence_kind, evidence_ref, created_at, reviewed_at, content_hash
                 FROM review_items WHERE node_id = ?1 AND project_id = ?2",
                params![node_id, project_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            state,
            reason,
            evidence_kind,
            evidence_ref,
            captured_at,
            reviewed_at,
            content_hash,
        )) = row
        else {
            return Err(CortexError::validation(format!(
                "node '{node_id}' is not in the review queue (already approved or never captured)"
            )));
        };
        let pin_state = pin_state_for(content_hash.as_deref(), &node.content_hash).to_string();
        Ok(ReviewItem {
            node,
            state,
            reason,
            evidence_kind,
            evidence_ref,
            captured_at,
            reviewed_at,
            pin_state,
        })
    }

    pub fn review_events(&self, project_id: &str, node_id: &str) -> Result<Vec<ReviewEvent>> {
        self.get_node_scoped(project_id, node_id)?;
        let mut stmt = self.conn.prepare(
            "SELECT id, node_id, decision, reason, evidence_kind, evidence_ref, created_at
             FROM review_events WHERE project_id = ?1 AND node_id = ?2
             ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![project_id, node_id], |r| {
            Ok(ReviewEvent {
                id: r.get(0)?,
                node_id: r.get(1)?,
                decision: r.get(2)?,
                reason: r.get(3)?,
                evidence_kind: r.get(4)?,
                evidence_ref: r.get(5)?,
                created_at: r.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn review_counts(&self, project_id: &str) -> Result<ReviewCounts> {
        self.require_project(project_id)?;
        let mut counts = ReviewCounts::default();
        let mut stmt = self.conn.prepare(
            "SELECT state, COUNT(*) FROM review_items WHERE project_id = ?1 GROUP BY state",
        )?;
        let rows = stmt.query_map(params![project_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (state, count) = row?;
            match state.as_str() {
                "pending" => counts.pending = count,
                "approved" => counts.approved = count,
                "rejected" => counts.rejected = count,
                _ => {}
            }
        }
        Ok(counts)
    }

    fn review_transition(
        &self,
        project_id: &str,
        node_id: &str,
        decision: &str,
        reason: &str,
        evidence_kind: &str,
        evidence_ref: &str,
    ) -> Result<ReviewItem> {
        // Serialize review transitions before reading state. A deferred
        // transaction could read "pending" before another writer commits and
        // then read the row's new state for the UPDATE guard, letting both
        // concurrent same-state decisions succeed and append two events.
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let queued_row: Option<(String, Option<String>)> = tx
            .query_row(
                "SELECT state, content_hash FROM review_items WHERE node_id = ?1 AND project_id = ?2",
                params![node_id, project_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((queued, stored_hash)) = queued_row else {
            return Err(CortexError::validation(format!(
                "node '{node_id}' is not a captured candidate in this project's review queue"
            )));
        };
        if decision == "approved" && queued == "approved" {
            return Err(CortexError::validation(format!(
                "capture '{node_id}' is already approved (state from queue: {queued})"
            )));
        }
        if decision == "rejected" && queued == "rejected" {
            return Err(CortexError::validation(format!(
                "capture '{node_id}' is already rejected"
            )));
        }
        // Reject always allowed; approval of a pinned capture requires the
        // node content to still match its capture-time digest. Legacy rows
        // with NULL content_hash are explicitly unpinned and remain approvable.
        if decision == "approved"
            && let Some(pin) = stored_hash.as_deref()
        {
            let node_hash: Option<String> = tx
                .query_row(
                    "SELECT content_hash FROM nodes WHERE id = ?1 AND project_id = ?2",
                    params![node_id, project_id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(node_hash) = node_hash else {
                return Err(CortexError::validation(format!(
                    "node '{node_id}' is not a captured candidate in this project's review queue"
                )));
            };
            if pin != node_hash {
                return Err(CortexError::validation(format!(
                    "capture '{node_id}' content changed since capture: its content digest pin is stale; re-capture the updated content or reject it"
                )));
            }
        }
        let now = now_ms();
        // State-guarded update: the BEGIN IMMEDIATE transaction plus the state
        // guard ensure two concurrent decisions (CLI + GUI/another process)
        // cannot both append an event; the loser gets the validation error.
        let changed = tx.execute(
            "UPDATE review_items
             SET state = ?1, reason = ?2, evidence_kind = ?3, evidence_ref = ?4, reviewed_at = ?5
             WHERE node_id = ?6 AND project_id = ?7 AND state = ?8",
            params![
                decision,
                reason,
                evidence_kind,
                evidence_ref,
                now,
                node_id,
                project_id,
                queued
            ],
        )?;
        if changed != 1 {
            return Err(CortexError::validation(format!(
                "capture '{node_id}' review state changed concurrently; refresh the queue and retry"
            )));
        }
        tx.execute(
            "INSERT INTO review_events(node_id, project_id, decision, reason, evidence_kind, evidence_ref, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                node_id,
                project_id,
                decision,
                reason,
                evidence_kind,
                evidence_ref,
                now
            ],
        )?;
        tx.commit()?;
        self.review_item(project_id, node_id)
    }

    /// Approve a pending (or previously rejected) capture. Requires a reason
    /// and closed-set evidence with a reference (e.g. the test name for `test`).
    pub fn review_approve(
        &self,
        project_id: &str,
        node_id: &str,
        reason: &str,
        evidence_kind: &str,
        evidence_ref: &str,
    ) -> Result<ReviewItem> {
        self.get_node_scoped(project_id, node_id)?;
        let reason = clean_reason(reason)?;
        let (kind, reference) = clean_evidence(evidence_kind, evidence_ref)?;
        self.review_transition(project_id, node_id, "approved", &reason, &kind, &reference)
    }

    /// Reject a capture with a mandatory reason. The node stays in the graph
    /// as a tombstone (visible in the queue/history) but is hidden from recall.
    pub fn review_reject(
        &self,
        project_id: &str,
        node_id: &str,
        reason: &str,
    ) -> Result<ReviewItem> {
        self.get_node_scoped(project_id, node_id)?;
        let reason = clean_reason(reason)?;
        self.review_transition(project_id, node_id, "rejected", &reason, "", "")
    }

    /// Take a decision back: the capture waits for review again and is hidden
    /// from recall until then. The history keeps both steps.
    pub fn review_reopen(&self, project_id: &str, node_id: &str) -> Result<ReviewItem> {
        self.get_node_scoped(project_id, node_id)?;
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let changed = tx.execute(
            "UPDATE review_items
             SET state = 'pending', reason = '', evidence_kind = '', evidence_ref = '', reviewed_at = NULL
             WHERE node_id = ?1 AND project_id = ?2 AND state <> 'pending'",
            params![node_id, project_id],
        )?;
        if changed != 1 {
            return Err(CortexError::validation(format!(
                "capture '{node_id}' has no decision to take back"
            )));
        }
        tx.execute(
            "INSERT INTO review_events(node_id, project_id, decision, reason, created_at)
             VALUES (?1, ?2, 'captured', 'decision taken back', ?3)",
            params![node_id, project_id, now_ms()],
        )?;
        tx.commit()?;
        self.review_item(project_id, node_id)
    }
}
