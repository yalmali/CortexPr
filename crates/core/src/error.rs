use std::path::PathBuf;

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
    #[error("not found: {0}")]
    NotFound(String),
    #[error("security check failed: {0}")]
    Security(String),
    #[error("path escapes the workspace: {0}")]
    PathEscape(PathBuf),
    #[error("config error: {0}")]
    Config(String),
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
}

pub type Result<T> = std::result::Result<T, CortexError>;
