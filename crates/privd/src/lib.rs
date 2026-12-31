//! Commands that the agent of the server runs, and changes that can be undone.
//!
//! The server itself has only the rights of its user. The program of this
//! crate, `cortex-privd`, runs as root and does what needs more. The owner
//! installs it with one command, or never. It is not a service that waits:
//! systemd holds its socket and starts it for each request.
//!
//! Who can speak to the socket can do what the owner can do with `sudo`. That
//! is the server alone: it gets a system user of its own (`account`). The
//! commands of the agent run as the owner, where the socket does not exist
//! (`run`).

pub mod account;
pub mod ask;
pub mod kept;
pub mod run;

/// Where systemd listens for the helper.
pub const SOCKET: &str = "/run/cortex-privd.sock";
