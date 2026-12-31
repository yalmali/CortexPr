//! Two memories that say the same become one.

use rusqlite::{Transaction, TransactionBehavior, params};

use crate::error::{CortexError, Result};
use crate::model::Node;
use crate::store::Store;
use crate::util::now_ms;

impl Store {
    /// `gone_id` is deleted and its links and tags move to `kept_id`, whose
    /// text stays as it is. What supported the deleted memory was said about
    /// another text, so here it no longer counts as evidence, unless both
    /// texts are the same.
    pub fn merge_nodes(&self, project_id: &str, kept_id: &str, gone_id: &str) -> Result<Node> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let kept = self.get_node_scoped(project_id, kept_id)?;
        let gone = self.get_node_scoped(project_id, gone_id)?;
        if kept.id == gone.id {
            return Err(CortexError::validation(
                "a memory cannot be merged with itself",
            ));
        }
        if kept.kind != gone.kind {
            return Err(CortexError::validation(
                "only memories of the same kind can be merged",
            ));
        }
        for node in [&kept, &gone] {
            if !crate::review::is_approved(&tx, &node.id)? {
                return Err(CortexError::validation(
                    "a memory that waits for review cannot be merged; decide about it first",
                ));
            }
        }
        if kept.content_hash != gone.content_hash {
            tx.execute(
                "UPDATE edges SET pinned_hash = NULL
                 WHERE project_id = ?1 AND to_id = ?2 AND relation = 'supports'",
                params![project_id, gone.id],
            )?;
        }
        // A link that the kept one has already goes away with the deleted one.
        tx.execute(
            "UPDATE OR IGNORE edges SET from_id = ?1
             WHERE project_id = ?3 AND from_id = ?2 AND to_id <> ?1",
            params![kept.id, gone.id, project_id],
        )?;
        tx.execute(
            "UPDATE OR IGNORE edges SET to_id = ?1
             WHERE project_id = ?3 AND to_id = ?2 AND from_id <> ?1",
            params![kept.id, gone.id, project_id],
        )?;
        let mut tags = kept.tags.clone();
        for tag in &gone.tags {
            // Holding in every project is decided for each memory.
            let is_mark = tag == crate::everywhere::EVERYWHERE;
            if tags.len() < 16 && !tags.contains(tag) && !is_mark {
                tags.push(tag.clone());
            }
        }
        // A secret stays one, also when the kept memory has all its tags.
        if crate::model::tags_mark_secret(&gone.tags) && !crate::model::tags_mark_secret(&tags) {
            tags.pop();
            tags.push("secret".into());
        }
        tx.execute(
            "UPDATE nodes SET tags = ?1, access_count = access_count + ?2, updated_at = ?3,
                 meta = json_set(meta, '$.human_edited', json('true'))
             WHERE id = ?4 AND project_id = ?5",
            params![
                serde_json::to_string(&tags)?,
                gone.access_count,
                now_ms(),
                kept.id,
                project_id
            ],
        )?;
        self.delete_node_in(&tx, project_id, &gone.id)?;
        self.touch_project(project_id)?;
        tx.commit()?;
        self.forget_meaning(project_id, &gone.id)?;
        self.get_node_scoped(project_id, &kept.id)
    }
}
