//! A session's running cost and token counts for hosts that display them,
//! such as the daemon's session events and ACP's `usage_update`.
//!
//! The total comes from the durable ledger, not from in-process counters, so
//! it survives a restart and `session/load`, and every provider request
//! (retried attempts, compaction, titles, subagents) counts exactly once.

use std::sync::LazyLock;

use rho_sessions::usage::report::{catalog_route_pricing, SessionSpends, SessionUsage};

static SPENDS: LazyLock<SessionSpends> = LazyLock::new(SessionSpends::default);

/// Cumulative usage of `session_id`, priced like `/spend`.
///
/// An unreadable ledger counts as no usage: a display can wait for the next
/// read. Unit tests never record to the default ledger, so they always get
/// none.
pub(crate) async fn session_usage(session_id: &rho_sdk::SessionId) -> SessionUsage {
    if cfg!(test) {
        return SessionUsage::default();
    }
    let Ok(path) = rho_sessions::paths::usage_database_path() else {
        return SessionUsage::default();
    };
    let session_id = session_id.to_string();
    let usage =
        tokio::task::spawn_blocking(move || SPENDS.read(&path, &session_id, catalog_route_pricing))
            .await;
    match usage {
        Ok(Ok(usage)) => usage,
        Ok(Err(error)) => {
            tracing::debug!(target: "rho_coding_agent::usage::session_cost", %error, "could not read session usage from the usage ledger");
            SessionUsage::default()
        }
        Err(error) => {
            tracing::debug!(target: "rho_coding_agent::usage::session_cost", %error, "session usage task failed");
            SessionUsage::default()
        }
    }
}
