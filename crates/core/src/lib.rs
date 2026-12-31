//! Cortex core: local-first memory graph, context engine, truth ledger,
//! checkpoints and workspace hygiene for AI coding agents.
//!
//! The crate is transport-agnostic: the CLI, the MCP server and the desktop GUI
//! all call into [`Store`]. Data lives in a single SQLite database (WAL) plus a
//! content-addressed blob directory under the Cortex data directory.

pub mod api;
mod beneath;
pub mod checkpoint;
mod checks;
pub mod code_index;
mod code_names;
mod code_uses;
pub mod config;
pub mod context;
mod corrections;
pub mod demo;
mod dependents;
pub mod diag;
pub mod disk;
pub mod documents;
mod edit_notes;
pub mod embed;
pub mod error;
pub mod eval;
pub mod everywhere;
pub mod evidence;
pub mod export;
pub mod extensions;
#[cfg(test)]
mod garbled;
mod hints;
pub mod hooks;
pub mod hygiene;
pub mod hygiene_explain;
pub mod ids;
pub mod import_notes;
mod imports;
pub mod integrations;
mod launch;
pub mod mcp;
pub mod meaning;
pub mod memory_lint;
mod merge;
pub mod model;
pub mod opencode_plugin;
pub mod package_guides;
pub mod pi;
pub mod provenance;
mod question;
pub mod reasons;
pub mod redact;
pub mod review;
pub mod rolling;
pub mod run_check;
pub mod savings;
mod seen_errors;
pub mod server_task;
pub mod sessions;
pub mod settings;
mod shell;
pub mod skill_route;
pub mod skill_self_test;
pub mod skills;
pub mod snippet;
pub mod store;
mod summary;
pub mod task;
mod tool_hooks;
mod transcript;
pub mod undo;
pub mod usage;
pub mod util;
mod visit;
pub mod workspace;

pub use config::CorePaths;
pub use error::{CortexError, Result};
pub use model::*;
pub use store::Store;
