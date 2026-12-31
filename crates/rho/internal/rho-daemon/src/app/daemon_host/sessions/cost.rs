//! The session's cost on its usage events (#1670) and the tokens it used,
//! which a token usage event carries right after each of them, both read from the durable
//! usage ledger as ACP's `usage_update` and `/spend` read it, so it counts
//! turns before a daemon restart and every provider request (retries,
//! compaction, titles, subagents) once.
//!
//! The ledger gains a request only once it completes, so while a response
//! streams, [`TurnCost`] adds what the provider has counted of it so far.

use rho_protocol::{SessionEvent as WireEvent, TokenUsage};
use rho_sdk::{model::ModelUsage, RunEvent};

use rho_sessions::{
    app::{
        session_events::FeedEvent,
        session_runtime::{CurrentModel, SessionEvent},
    },
    usage::{
        pricing::{catalog_cost_usd_micros, usage_difference},
        report::{catalog_route_pricing, RoutePricing, SessionUsage, Valuation},
        session_tokens::{join_counts, join_tokens, request_tokens},
    },
};

/// What a session has cost and the tokens that took, as clients are told.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Spend {
    /// In millionths of a dollar; `None` while no request had a price.
    pub(super) cost_usd_micros: Option<u64>,
    pub(super) tokens: TokenUsage,
}

impl Spend {
    /// What the ledger holds of `session`.
    pub(super) async fn recorded(session: &rho_sdk::SessionId) -> Self {
        crate::usage::session_usage(session).await.into()
    }

    /// Both spends' numbers, each two put together with `join`.
    fn joined(self, other: Self, join: fn(u64, u64) -> u64) -> Self {
        Self {
            cost_usd_micros: join_counts(self.cost_usd_micros, other.cost_usd_micros, join),
            tokens: join_tokens(self.tokens, other.tokens, join),
        }
    }
}

impl From<SessionUsage> for Spend {
    fn from(usage: SessionUsage) -> Self {
        Self {
            cost_usd_micros: usd_micros(usage.spend.valuation()),
            tokens: usage.tokens,
        }
    }
}

/// One turn's pricing of the session's usage events: the ledger's total at
/// each model step and at the run's end, plus, between those, the response
/// under way.
pub(super) struct TurnCost {
    /// The catalog price of the model the turn runs on, which values
    /// usage the provider put no cost on.
    pricing: RoutePricing,
    /// The session's spend as the ledger last had it.
    ledger: Spend,
    /// The run's usage when the ledger was last read: every request it
    /// counts has completed, so the ledger holds it.
    recorded: ModelUsage,
    /// The run's usage as the provider last counted it.
    run: ModelUsage,
    /// The most the session has been reported to spend since the ledger was
    /// last read. A response the provider discards leaves the
    /// run's usage, though the ledger will count it, so the numbers hold
    /// here rather than fall until the next read.
    shown: Spend,
}

impl TurnCost {
    /// A turn on `model`. Looks its catalog price up once: a stale row is
    /// fine for an estimate the ledger settles.
    pub(super) fn on(model: &CurrentModel) -> Self {
        Self::priced_by(catalog_route_pricing(&model.provider, &model.model))
    }

    /// A turn on a model the catalog has no price for.
    #[cfg(test)]
    pub(super) fn unpriced() -> Self {
        Self::priced_by(RoutePricing::Unknown)
    }

    fn priced_by(pricing: RoutePricing) -> Self {
        Self {
            pricing,
            ledger: Spend::default(),
            recorded: ModelUsage::default(),
            run: ModelUsage::default(),
            shown: Spend::default(),
        }
    }

    /// `events`, the wire events of the turn's `event`, with the session's
    /// spend so far on their usage event and after it. Reads the ledger only
    /// for a usage event that no response is streaming under.
    pub(super) async fn priced(
        &mut self,
        event: &SessionEvent,
        mut events: Vec<FeedEvent>,
        session: &rho_sdk::SessionId,
    ) -> Vec<FeedEvent> {
        let streamed = match event {
            SessionEvent::Run(RunEvent::UsageUpdated { usage }) => Some(self.streaming(usage)),
            _ => None,
        };
        let Some(cost) = usage_cost(events.iter_mut().map(|event| &mut event.event)) else {
            return events;
        };
        let spend = match streamed {
            Some(streamed) => streamed,
            None => {
                let ledger = Spend::recorded(session).await;
                self.read_ledger(ledger);
                ledger
            }
        };
        *cost = spend.cost_usd_micros;
        events.extend(tokens_event(spend.tokens).map(FeedEvent::from));
        events
    }

    /// What the run's latest request used, as the provider last counted it.
    pub(super) fn request_usage(&self) -> ModelUsage {
        usage_difference(&self.run, Some(&self.recorded))
    }

    /// The session's spend with the response under way at `run`, the run's
    /// usage so far: the ledger's total plus what the run used since.
    fn streaming(&mut self, run: &ModelUsage) -> Spend {
        self.run = run.clone();
        let unrecorded = self.request_usage();
        let mut tokens = request_tokens(&unrecorded);
        if unrecorded.cache_read_tokens == Some(0) {
            // A difference of the run's counts can't tell a request that read
            // nothing from one whose provider reported no cache. The ledger
            // can, so its prompt joins the hit rate then.
            tokens.cache_prompt_tokens = None;
        }
        let unrecorded = Spend {
            cost_usd_micros: unrecorded.cost_usd_micros.or_else(|| match &self.pricing {
                RoutePricing::Catalog(metadata) => catalog_cost_usd_micros(&unrecorded, metadata),
                RoutePricing::Local | RoutePricing::Unknown => None,
            }),
            tokens,
        };
        let spend = self.ledger.joined(unrecorded, u64::saturating_add);
        self.shown = self.shown.joined(spend, u64::max);
        self.shown
    }

    /// Takes `ledger` as the session's spend with every request the run has
    /// made so far in it.
    fn read_ledger(&mut self, ledger: Spend) {
        self.ledger = ledger;
        self.recorded = self.run.clone();
        self.shown = Spend::default();
    }
}

/// The event that tells `tokens`; none while no request reported any.
pub(super) fn tokens_event(tokens: TokenUsage) -> Option<WireEvent> {
    (tokens != TokenUsage::default()).then_some(WireEvent::TokenUsage(tokens))
}

/// The cost of the usage event among `events`, to set: one runtime event
/// maps to at most one.
fn usage_cost<'a>(
    events: impl IntoIterator<Item = &'a mut WireEvent>,
) -> Option<&'a mut Option<u64>> {
    events.into_iter().find_map(|event| match event {
        WireEvent::Usage {
            cost_usd_micros, ..
        } => Some(cost_usd_micros),
        _ => None,
    })
}

/// `events`, one runtime event's wire events outside a turn's run, with
/// `session`'s spend so far on their usage event and after them. Reads the
/// ledger only when there is one.
pub(super) async fn priced(
    mut events: Vec<WireEvent>,
    session: &rho_sdk::SessionId,
) -> Vec<WireEvent> {
    if let Some(cost) = usage_cost(&mut events) {
        let spend = Spend::recorded(session).await;
        *cost = spend.cost_usd_micros;
        events.extend(tokens_event(spend.tokens));
    }
    events
}

/// What `valuation` comes to in millionths of a dollar once a request had
/// a price; none, never 0, otherwise, as for a session that ran only local
/// models (the TUI statusline shows none either).
fn usd_micros(valuation: Valuation) -> Option<u64> {
    match valuation {
        Valuation::Usd(micros) => Some(micros),
        Valuation::Local | Valuation::Unpriced => None,
    }
}

#[cfg(test)]
#[path = "cost_tests.rs"]
mod tests;
