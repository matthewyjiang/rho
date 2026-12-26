//! What the host's cache warmer (see [`crate::cache_warm`]) asks of the
//! session it warms. Only the daemon warms a session it runs.

use std::sync::Arc;

use super::{CacheWarming, SessionRuntime};
use crate::{cache_warm::CacheWarmPing, tools::process::CacheWarmRoute};

impl SessionRuntime {
    /// Whether the session's host pings its cache while a process holds it.
    pub(crate) fn cache_is_warmed(&self) -> bool {
        matches!(self.build.host.cache_warming, CacheWarming::Host(_))
    }

    /// Whether the session's agent asks to be compacted when quiet.
    pub(crate) fn agent_compacts_when_quiet(&self) -> bool {
        self.agent.definition().compact_when_quiet
    }

    /// The session's model route as its host reads it, when the host
    /// follows what the cache holds.
    pub(crate) fn cache_warm_route(&self) -> Option<&CacheWarmRoute> {
        self.build.host.cache_warming.route()
    }

    /// A ping that re-reads the prefix the session's next turn sends, on the
    /// model that turn runs on.
    pub(crate) fn cache_warm_ping(&self) -> Result<CacheWarmPing, rho_sdk::Error> {
        CacheWarmPing::for_session(
            Arc::clone(&self.built.provider),
            &self.built.session,
            self.built.runtime.usage_recording(),
        )
    }
}
