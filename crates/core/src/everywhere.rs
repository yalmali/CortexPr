//! Memories that hold in every project, such as how somebody likes to work.
//! Only a person marks one, because it then reaches every agent of every
//! project; without a mark nothing leaves its own project.

use crate::error::{CortexError, Result};
use crate::model::{Node, status_is_invalid, tags_mark_secret};
use crate::redact::sanitize_line;
use crate::store::Store;
use crate::util::truncate_words;

/// The mark, kept with the other tags of a memory.
pub const EVERYWHERE: &str = "everywhere";
const MAX_MARKED: usize = 20;
const MAX_SHOWN: usize = 6;

pub fn is_everywhere(node: &Node) -> bool {
    node.tags.iter().any(|t| t == EVERYWHERE)
}

impl Store {
    /// The marked memories of all projects, the newest first.
    pub fn everywhere(&self) -> Result<Vec<Node>> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {} FROM nodes WHERE tags LIKE ?1 AND valid_to IS NULL
             AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = nodes.id AND ri.state <> 'approved')
             ORDER BY updated_at DESC, seq DESC",
            Self::NODE_COLS
        ))?;
        let rows = stmt.query_map([format!("%\"{EVERYWHERE}\"%")], Self::row_to_node)?;
        let mut out = Vec::new();
        for row in rows {
            let node = row?;
            if is_everywhere(&node)
                && !status_is_invalid(&node.status)
                && !tags_mark_secret(&node.tags)
            {
                out.push(node);
            }
        }
        Ok(out)
    }

    /// Only for a person's own press or command: never offered to agents.
    pub fn set_everywhere(&self, project_id: &str, node_id: &str, on: bool) -> Result<Node> {
        let node = self.get_node_scoped(project_id, node_id)?;
        if is_everywhere(&node) == on {
            return Ok(node);
        }
        if on {
            if tags_mark_secret(&node.tags) || status_is_invalid(&node.status) {
                return Err(CortexError::validation(
                    "a secret or refuted memory cannot be used in other projects",
                ));
            }
            if self.everywhere()?.len() >= MAX_MARKED {
                return Err(CortexError::validation(format!(
                    "at most {MAX_MARKED} memories can hold in every project: each one is read in every session"
                )));
            }
        }
        let tags = Some(node.tags);
        self.update_node_marked(project_id, node_id, None, None, None, None, tags, Some(on))
    }

    /// For the brief of a session. What belongs to the open project itself is
    /// already among its own memories, but only some kinds; so all are named.
    pub(crate) fn everywhere_lines(&self) -> Result<String> {
        let mut out = String::new();
        for node in self.everywhere()?.iter().take(MAX_SHOWN) {
            let title = sanitize_line(&node.title).0;
            out.push_str(&format!("  - {}\n", truncate_words(&title, 160)));
        }
        if !out.is_empty() {
            out.insert_str(0, "- the user set these for every project:\n");
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::CorePaths;
    use crate::model::RememberInput;

    #[test]
    fn only_what_a_person_marked_reaches_other_projects() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
        let project = |name: &str| {
            let root = dir.path().join(name);
            std::fs::create_dir(&root).unwrap();
            store.ensure_project_at(&root).unwrap().id
        };
        let (one, two) = (project("one"), project("two"));
        let input = |title: &str| RememberInput {
            kind: Some("decision".into()),
            title: title.into(),
            content: "Agreed on Monday.".into(),
            tags: vec!["style".into(), EVERYWHERE.into()],
            ..Default::default()
        };
        // The mark of an agent does not count.
        let node = store
            .remember(&one, input("Answer in Turkish"))
            .unwrap()
            .node;
        store.remember(&one, input("Uses port 8080")).unwrap();
        assert!(store.everywhere_lines().unwrap().is_empty());
        assert!(store.set_everywhere(&two, &node.id, true).is_err());

        let tags = Some(vec!["style".to_string(), EVERYWHERE.to_string()]);
        store
            .update_node(&one, &node.id, None, None, None, None, tags)
            .unwrap();
        assert!(store.everywhere().unwrap().is_empty(), "marked by an edit");

        let marked = store.set_everywhere(&one, &node.id, true).unwrap();
        assert!(marked.tags.contains(&"style".to_string()));
        let root = dir.path().join("two");
        let brief = crate::hooks::session_start_context(&store, &root).unwrap();
        let brief = brief.unwrap();
        assert!(brief.contains("Answer in Turkish"), "{brief}");
        assert!(!brief.contains("8080"), "{brief}");

        // An edit of the tags does not take the mark away either.
        store
            .update_node(&one, &node.id, None, None, None, None, Some(Vec::new()))
            .unwrap();
        assert_eq!(store.everywhere().unwrap().len(), 1);

        store.set_everywhere(&one, &node.id, false).unwrap();
        assert!(store.everywhere().unwrap().is_empty());
    }
}
