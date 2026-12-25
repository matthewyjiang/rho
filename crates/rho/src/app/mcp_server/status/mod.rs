//! What `rho mcp serve` records for its daemon, which reads it for
//! `rho/mcp/get` ([`read`]). Everything lives in `<rho home>/mcp-serve`
//! (`watch::DIR`), the directory the webhook watches use, which is private:
//!
//! - `servers/<id>.json`, one per running server (`record.rs`): how its
//!   clients reach it, over HTTP the credential store it reads its tokens
//!   from, its pid, and when it started. Each server writes
//!   only its own, so several run at once without clobbering each other.
//!   The server holds `servers/<id>.lock` for as long as it runs, so a
//!   record whose lock is free belongs to a server that stopped or was
//!   killed, and reads as gone.
//! - `token-uses.json` (`uses.rs`): each token's last use and the MCP
//!   client that made it, which outlive any one server. Every HTTP server
//!   merges its uses in under `token-uses.lock`, at most about once a
//!   minute.
//!
//! Every file is replaced whole through a rename, so a reader never sees a
//! torn one. None holds a secret: the tokens' hashes and the webhooks' URLs
//! stay in the credential store.

use std::path::Path;

mod record;
mod report;
mod uses;

pub(crate) use record::{running_http, RecordedTransport, Registration, RunningHttp};
pub(crate) use report::read;
pub(crate) use uses::{forget, last_client, UseRecorder, UsedBy};

/// Records this process as server `id`, serving on `transport`, in `dir`,
/// `<rho home>/mcp-serve`, until the registration drops. A server that
/// cannot record itself still serves, said in a warning: its daemon does
/// not list it, and [`running_http`] does not either.
pub(crate) fn register(dir: &Path, id: &str, transport: RecordedTransport) -> Option<Registration> {
    let record = record::ServerRecord {
        transport,
        pid: std::process::id(),
        started_at: unix_now(),
    };
    Registration::register(dir, id, &record)
        .inspect_err(|error| {
            tracing::warn!(error = %format!("{error:#}"), "could not record this MCP server for the daemon; rho/mcp/get will not list it, nor will changes of its tokens find it");
        })
        .ok()
}

/// Unix time, in seconds.
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}
