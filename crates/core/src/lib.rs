//! Cortex core: local-first memory graph, context engine, truth ledger,
//! checkpoints and workspace hygiene for AI coding agents.
//!
//! The crate is transport-agnostic: the CLI, the MCP server and the desktop GUI
//! all call into [`Store`]. Data lives in a single SQLite database (WAL) plus a
//! content-addressed blob directory under the Cortex data directory.

pub mod api;
pub mod checkpoint;
pub mod code_index;
pub mod config;
pub mod context;
pub mod demo;
pub mod diag;
pub mod embed;
pub mod error;
pub mod eval;
pub mod evidence;
pub mod extensions;
pub mod hooks;
pub mod hygiene;
pub mod ids;
pub mod integrations;
pub mod mcp;
pub mod model;
pub mod opencode_plugin;
pub mod provenance;
pub mod redact;
pub mod review;
pub mod rolling;
pub mod savings;
pub mod settings;
pub mod skill_route;
pub mod skills;
pub mod snippet;
pub mod store;
pub mod task;
pub mod usage;
pub mod util;
pub mod workspace;

pub use config::CorePaths;
pub use error::{CortexError, Result};
pub use model::*;
pub use store::Store;
