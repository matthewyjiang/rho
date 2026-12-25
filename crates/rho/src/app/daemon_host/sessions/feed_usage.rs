//! The session's context use, spend and tokens, which no saved row holds.

use rho_protocol as wire;

use super::Feed;
use crate::app::daemon_host::sessions::cost::{tokens_event, Spend};

/// What the last usage events said.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct FeedUsage {
    /// `None` before the first.
    pub(super) context: Option<wire::JobUsage>,
    tokens: wire::TokenUsage,
}

impl FeedUsage {
    /// Takes over what `event` says, if it is a usage event.
    pub(super) fn follow(&mut self, event: &wire::SessionEvent) {
        match event {
            wire::SessionEvent::Usage {
                used_tokens,
                window_tokens,
                cost_usd_micros,
            } => {
                self.context = Some(wire::JobUsage {
                    used_tokens: *used_tokens,
                    window_tokens: *window_tokens,
                    cost_usd_micros: *cost_usd_micros,
                });
            }
            wire::SessionEvent::TokenUsage(tokens) => self.tokens = *tokens,
            _ => {}
        }
    }

    /// The events that say it, which [`Self::follow`] reads back.
    pub(super) fn events(self) -> Vec<wire::SessionEvent> {
        self.context
            .map(|usage| wire::SessionEvent::Usage {
                used_tokens: usage.used_tokens,
                window_tokens: usage.window_tokens,
                cost_usd_micros: usage.cost_usd_micros,
            })
            .into_iter()
            .chain(tokens_event(self.tokens))
            .collect()
    }
}

impl Feed {
    /// Starts the session's usage at `usage`, a usage event of the context
    /// its saved conversation fills. Sent to no live client, but a reset
    /// replays it until a saved turn's usage replaces it.
    pub(in crate::app::daemon_host::sessions) fn seed_usage(&self, usage: &wire::SessionEvent) {
        let mut state = self.state();
        state.usage = FeedUsage::default();
        state.usage.follow(usage);
        state.saved_usage = state.usage;
    }

    /// Adds `spend`, what the session spent before it opened, to the usage
    /// it was seeded with ([`Self::seed_usage`]). One seeded with none, as a
    /// new session, reports none.
    pub(in crate::app::daemon_host::sessions) fn seed_spend(&self, spend: Spend) {
        let mut state = self.state();
        let Some(context) = &mut state.usage.context else {
            return;
        };
        context.cost_usd_micros = spend.cost_usd_micros;
        state.usage.tokens = spend.tokens;
        state.saved_usage = state.usage;
    }
}
