//! Tasks for the agent of the user's own server, given by an agent here.
//!
//! The core does not speak to a network. A program that can reach the server
//! hands over a [`Give`] function (`cortex-link`).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use crate::error::{CortexError, Result};
use crate::store::Store;

/// The connected servers; written by `cortex-link`.
pub const SERVERS_FILE: &str = "servers.json";
/// Hosts end a call that takes about half a minute or more.
const PATIENCE: Duration = Duration::from_secs(20);
const MAX_FILES: usize = 20;

/// A new order, or with `id` one for a task that is there already: without
/// text only its state.
#[derive(Debug, Default)]
pub struct Order {
    pub text: String,
    pub id: Option<i64>,
    pub stop: bool,
    /// Files of this computer that go with it.
    pub files: Vec<PathBuf>,
    /// Where files from the server go, instead of a folder of their own.
    pub into: Option<PathBuf>,
    pub server: Option<String>,
    /// How long to wait for the end; None waits until it comes.
    pub patience: Option<Duration>,
}

/// `data` is the data folder of Cortex. Gives a text for the agent.
pub type Give = fn(data: &Path, order: &Order) -> Result<String>;

static GIVE: OnceLock<Give> = OnceLock::new();

/// Called once by each program that is able to reach a server.
pub fn set_giver(give: Give) {
    let _ = GIVE.set(give);
}

/// `folder` is that of the project. Gives a text for the agent.
pub type Share = fn(data: &Path, folder: &Path, input: &serde_json::Value) -> Result<String>;

static SHARE: OnceLock<Share> = OnceLock::new();

/// Called once by each program that is able to reach a server.
pub fn set_sharer(share: Share) {
    let _ = SHARE.set(share);
}

impl Store {
    /// A step in a project that several people work on, over the server.
    pub fn shared_project(&self, project_id: &str, input: &serde_json::Value) -> Result<String> {
        let share = SHARE
            .get()
            .ok_or_else(|| CortexError::Unavailable("this program reaches no server".into()))?;
        let root = self.require_project(project_id)?.root_path;
        let root = root.ok_or_else(|| CortexError::invalid("this project has no folder"))?;
        let mut input = input.clone();
        let text = input["text"].as_str().unwrap_or_default().trim();
        input["text"] = crate::redact::redact_secrets(text).0.into();
        share(&self.paths().root, Path::new(&root), &input)
    }

    /// Whether a server is connected that could take a task.
    pub fn has_server(&self) -> bool {
        let file = std::fs::read(self.paths().root.join(SERVERS_FILE));
        let list = file.ok().and_then(|f| serde_json::from_slice(&f).ok());
        GIVE.get().is_some() && list.is_some_and(|l: Vec<serde_json::Value>| !l.is_empty())
    }

    /// Give a task for an agent that works in this project. Its paths stay
    /// inside the project.
    pub fn give_server_task(
        &self,
        project_id: &str,
        mut order: Order,
        files: &[String],
        into: Option<&str>,
    ) -> Result<String> {
        let give = GIVE
            .get()
            .ok_or_else(|| CortexError::Unavailable("this program reaches no server".into()))?;
        if files.len() > MAX_FILES {
            return Err(CortexError::invalid("files is limited to 20 paths"));
        }
        let root = self.require_project(project_id)?.root_path;
        let inside = |path: &str| -> Result<PathBuf> {
            let root = root
                .as_deref()
                .ok_or_else(|| CortexError::invalid("this project has no folder"))?;
            let root = Path::new(root).canonicalize()?;
            let real = root
                .join(path)
                .canonicalize()
                .map_err(|_| CortexError::NotFound(format!("in the project: {path}")))?;
            if !real.starts_with(&root) {
                return Err(CortexError::Security(
                    "paths of a server task must stay inside the project".into(),
                ));
            }
            Ok(real)
        };
        order.files = files.iter().map(|f| inside(f)).collect::<Result<_>>()?;
        order.into = into.map(inside).transpose()?;
        order.text = crate::redact::redact_secrets(order.text.trim()).0;
        order.patience = Some(PATIENCE);
        give(&self.paths().root, &order)
    }
}
