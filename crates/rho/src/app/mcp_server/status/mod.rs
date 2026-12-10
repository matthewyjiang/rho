//! What `rho mcp serve` records for its daemon, which reads it for
//! `rho/mcp/get` (`report.rs`). Everything lives in `<rho home>/mcp-serve`
//! (`watch::DIR`), the directory the webhook watches use, which is private:
//!
//! - `servers/<id>.json`, one per running server (`record.rs`): how its
//!   clients reach it, its pid, and when it started. Each server writes
//!   only its own, so several run at once without clobbering each other.
//!   The server holds `servers/<id>.lock` for as long as it runs, so a
//!   record whose lock is free belongs to a server that stopped or was
//!   killed, and reads as gone.
//! - `token-uses.json` (`uses.rs`): each token's last use and the MCP
//!   client that made it, which outlive any one server. Every HTTP server
//!   merges its uses in under `token-uses.lock`, at most once a minute.
//!
//! Every file is replaced whole through a rename, so a reader never sees a
//! torn one. None holds a secret: the tokens' hashes and the webhooks' URLs
//! stay in the credential store.

mod record;
mod report;
mod uses;

pub(crate) use record::{RecordedTransport, Registration, ServerRecord};
pub(crate) use report::McpStatus;
pub(crate) use uses::{UseRecorder, UsedBy};
