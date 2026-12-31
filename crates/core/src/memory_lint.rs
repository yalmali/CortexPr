//! A check of the memory itself. It reads and suggests; a person decides.

use std::collections::HashSet;

use crate::embed::cosine;
use crate::error::Result;
use crate::model::NodeKind;
use crate::store::Store;
use crate::util::{now_ms, truncate_words};

const DUPLICATE_SIMILARITY: f32 = 0.93;
const OLD_TASK_MS: i64 = 60 * 24 * 60 * 60 * 1000;
const MAX_CHECKED: usize = 2_000;

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryProblem {
    pub id: String,
    pub title: String,
    pub problem: String,
    pub suggestion: String,
}

impl Store {
    pub fn lint_memory(&self, project_id: &str) -> Result<Vec<MemoryProblem>> {
        let project = self.require_project(project_id)?;
        let root = project.root_path.as_deref();
        let nodes: Vec<_> = self
            .recent_nodes(project_id, MAX_CHECKED)?
            .into_iter()
            .filter(|n| n.valid_to.is_none() && !crate::model::status_is_invalid(&n.status))
            .collect();
        let mut out = Vec::new();
        for n in &nodes {
            let mut add = |problem: &str, suggestion: String| {
                out.push(MemoryProblem {
                    id: n.id.clone(),
                    title: truncate_words(&crate::redact::sanitize_untrusted(&n.title).0, 90),
                    problem: problem.to_string(),
                    suggestion,
                });
            };
            let gone =
                |path: &str| root.is_some_and(|r| !std::path::Path::new(r).join(path).exists());
            let shown = |path: &str| truncate_words(&crate::redact::sanitize_line(path).0, 120);
            match n.file_path.as_deref() {
                Some(path) if gone(path) => add(
                    "file_gone",
                    format!(
                        "{} no longer exists. If the memory is obsolete: cortex forget {} --yes",
                        shown(path),
                        n.id
                    ),
                ),
                Some(path) if self.node_file_stale_with_root(root, n) => add(
                    "file_changed",
                    format!(
                        "Compare it with {}; if it is still right, save its text again: cortex update {} --content ...",
                        shown(path),
                        n.id
                    ),
                ),
                _ => {}
            }
            if NodeKind::status_requires_evidence(&n.status)
                && n.source_url.is_none()
                && !self.node_has_trusted_support(project_id, &n.id)?
            {
                add(
                    "evidence_missing",
                    format!(
                        "Its evidence was removed or changed: cortex update {} --status {}",
                        n.id,
                        n.kind.default_status()
                    ),
                );
            }
            if n.kind == NodeKind::Task
                && !matches!(n.status.as_str(), "done" | "closed" | "completed")
                && now_ms() - n.updated_at > OLD_TASK_MS
            {
                add(
                    "old_task",
                    format!(
                        "Open for more than 60 days. If finished: cortex update {} --status done",
                        n.id
                    ),
                );
            }
        }
        let vectors = self.load_embeddings(project_id)?;
        let mut told = HashSet::new();
        for (i, a) in nodes.iter().enumerate() {
            for b in &nodes[i + 1..] {
                if a.kind != b.kind || told.contains(&b.id) {
                    continue;
                }
                let (Some(x), Some(y)) = (vectors.get(&a.id), vectors.get(&b.id)) else {
                    continue;
                };
                if cosine(x, y) >= DUPLICATE_SIMILARITY {
                    told.insert(b.id.clone());
                    // `nodes` starts with the newest.
                    out.push(MemoryProblem {
                        id: b.id.clone(),
                        title: truncate_words(&crate::redact::sanitize_untrusted(&b.title).0, 90),
                        problem: "near_duplicate".into(),
                        suggestion: format!(
                            "Says nearly the same as the newer [{}]. Keep one: cortex forget {} --yes",
                            a.id, b.id
                        ),
                    });
                }
            }
        }
        Ok(out)
    }
}
