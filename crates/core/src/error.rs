use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Structured compare-and-swap conflict for rolling decisions. Returned when
/// `expected_active` no longer matches the current active decision, so two
/// concurrent writers cannot silently overwrite each other.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RollConflict {
    pub project_id: String,
    pub stream: String,
    pub key: Option<String>,
    pub expected_active: Option<String>,
    pub actual_active: Option<String>,
    pub message: String,
}

/// Typed errors for the core. User-facing messages are short and actionable;
/// internal errors never include secrets or file contents.
#[derive(Debug, thiserror::Error)]
pub enum CortexError {
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("validation failed: {0}")]
    Validation(String),
    /// Switched off, or this project has no folder: a state, not a mistake.
    #[error("not available: {0}")]
    Unavailable(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("security check failed: {0}")]
    Security(String),
    #[error("path escapes the workspace: {0}")]
    PathEscape(PathBuf),
    #[error("config error: {0}")]
    Config(String),
    #[error("{}", .0.message)]
    Conflict(Box<RollConflict>),
    /// Allowlisted status error: `allowed` travels with the error so MCP
    /// `structuredContent` never parses prose that echoes caller input.
    #[error("validation failed: invalid status '{value}' for kind '{kind}'; allowed: {}{hint}", .allowed.join(", "))]
    InvalidStatus {
        value: String,
        kind: &'static str,
        allowed: Vec<&'static str>,
        hint: &'static str,
    },
    #[error("validation failed: invalid relation '{value}'; allowed: {}", .allowed.join(", "))]
    InvalidRelation {
        value: String,
        allowed: Vec<&'static str>,
    },
}

impl CortexError {
    pub fn invalid(msg: impl Into<String>) -> Self {
        Self::InvalidInput(msg.into())
    }
    pub fn validation(msg: impl Into<String>) -> Self {
        Self::Validation(msg.into())
    }
    pub fn security(msg: impl Into<String>) -> Self {
        Self::Security(msg.into())
    }
    pub fn conflict(conflict: RollConflict) -> Self {
        Self::Conflict(Box::new(conflict))
    }
}

pub type Result<T> = std::result::Result<T, CortexError>;
