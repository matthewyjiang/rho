//! When a quiet session is worth compacting before its provider's prompt
//! cache runs out: summarizing then reads the conversation at the cache-read
//! price, once, and the next request starts short instead of writing all of
//! it to the cache again.
//!
//! [`quiet_step`] decides; its host, the daemon, says when the session is
//! idle and runs the compaction.

use std::time::{Duration, Instant};

use rho_providers::model::ModelMetadata;

use crate::cache_warm::{cache_prices, CachePrices, PING_MARGIN};

#[cfg(test)]
#[path = "quiet_compaction_tests.rs"]
mod tests;

/// Tokens a handoff's summary takes to write.
///
/// Receipt: median 3,035 over the 27 handoffs in a usage ledger, read
/// 2026-12-23.
const SUMMARY_TOKENS: u64 = 3_000;

/// Prompt tokens of the first request after a handoff, cached ones included.
///
/// Receipt: median 29,911 (12,972 to 33,025) over the 13 handoffs in that
/// ledger that a request followed.
const RESTARTED_PROMPT_TOKENS: u64 = 30_000;

/// The shortest cache lifetime an agent whose file asks for this is
/// compacted under.
///
/// Receipt: over one usage ledger's leads, compacting before a 5-minute
/// lifetime ends would run in some 950 pauses, and before an hour's in 102.
pub(crate) const AGENT_LIFETIME: Duration = Duration::from_secs(30 * 60);

/// The part of the conversation a session's last request left in the
/// provider's cache. A compaction leaves none until the next request, so a
/// conversation with nothing new since is never compacted again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CachedPrefix {
    /// When the request was sent.
    pub(crate) read_at: Instant,
    /// What it read from the cache and what it wrote there, as reported.
    pub(crate) tokens: u64,
}

/// What to do with a quiet session now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuietStep {
    /// Nothing, until another request uses the cache.
    Leave,
    /// Nothing before this time.
    LookAgain(Instant),
    Compact,
}

/// Decides for a session whose last request left `cached`, on a model with
/// catalog row `metadata` whose provider is known to keep a prefix for
/// `lifetime`. One Rho only assumes is `None` and leaves the session alone,
/// as does one under `shortest`: it ends in pauses too short to interrupt a
/// conversation for.
///
/// The compaction is due [`PING_MARGIN`] before the cache runs out.
pub(crate) fn quiet_step(
    now: Instant,
    cached: Option<CachedPrefix>,
    lifetime: Option<Duration>,
    shortest: Duration,
    metadata: Option<&ModelMetadata>,
) -> QuietStep {
    let (Some(cached), Some(lifetime)) = (cached, lifetime) else {
        return QuietStep::Leave;
    };
    let expires = cached.read_at + lifetime;
    if lifetime < shortest || now >= expires || !pays(cached.tokens, metadata) {
        return QuietStep::Leave;
    }
    let due = expires - PING_MARGIN;
    if now < due {
        QuietStep::LookAgain(due)
    } else {
        QuietStep::Compact
    }
}

/// Whether reading `cached` tokens once more, writing the summary and
/// starting over from it costs less than writing `cached` to the cache again.
/// What the last request did not report as cached is written either way, so
/// it is left out.
///
/// Without prices it does not: nothing shows that it saves anything, and a
/// summary loses detail for good.
fn pays(cached: u64, metadata: Option<&ModelMetadata>) -> bool {
    let output = metadata
        .and_then(|metadata| metadata.cost_default)
        .and_then(|cost| cost.output_micros_per_m);
    let (Some(CachePrices { read, write }), Some(output)) = (cache_prices(metadata), output) else {
        return false;
    };
    let cost = |tokens: u64, price: u64| u128::from(tokens) * u128::from(price);
    cost(cached, read) + cost(SUMMARY_TOKENS, output) + cost(RESTARTED_PROMPT_TOKENS, write)
        < cost(cached, write)
}
