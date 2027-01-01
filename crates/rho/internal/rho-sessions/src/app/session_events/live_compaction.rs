//! How a compaction under way shows to clients: its start, and its end
//! under the id it started with.

use rho_protocol::{
    CompactionCounts, CompactionId, CompactionStatus, CompactionTrigger, ContextHandoff,
};
use rho_sdk::CompactionOutcome;

use super::LiveEvents;
use crate::app::session_events::WireEvent;

/// How a compaction ended, as [`LiveEvents::compaction_ended`] reports it. A
/// handoff's `handoff` event is sent again, now with the summary, right before
/// its completion, as a replay sends them.
pub enum CompactionEnd<'a> {
    Completed(&'a CompactionOutcome),
    /// A handoff that keeps the session on Rho's loop, or leaves it.
    HandedOff {
        outcome: &'a CompactionOutcome,
        handoff: ContextHandoff,
    },
    /// A handoff from an agent of another runtime, on whose context Rho's
    /// loop has yet to run a turn.
    TakenOver {
        counts: CompactionCounts,
        handoff: ContextHandoff,
    },
    Cancelled,
    /// Failed with this error, which clients see: never a provider's raw
    /// text, which may echo a credential.
    Failed(String),
}

impl LiveEvents {
    /// A compaction starting: the run's automatic one, or one a host runs
    /// between turns, such as `/compact`, which emits no run events.
    pub fn compaction_started(&mut self, trigger: CompactionTrigger) -> Vec<WireEvent> {
        let id = fresh_compaction_id();
        self.compaction = Some(id.clone());
        // Called outside [`Self::map`] too: a compaction ends any message.
        self.messages.interrupt();
        vec![WireEvent::Compaction {
            id,
            status: CompactionStatus::Started {
                trigger: Some(trigger),
            },
        }]
    }

    /// A handoff starting: its compaction's start, then what it moves the
    /// session between, under the same id, so a client can say where the
    /// session goes while the summary is written.
    pub fn handoff_started(&mut self, handoff: ContextHandoff) -> Vec<WireEvent> {
        let mut events = self.compaction_started(CompactionTrigger::Handoff);
        if let Some(compaction) = self.compaction.clone() {
            events.push(WireEvent::Handoff {
                compaction,
                handoff: Box::new(handoff),
            });
        }
        events
    }

    /// The compaction under way ending as `end`, under the id it started
    /// with; a cancel or failure with no compaction under way reports
    /// nothing.
    pub fn compaction_ended(&mut self, end: CompactionEnd<'_>) -> Vec<WireEvent> {
        // The whole context's fill, as `/context` counts it: the outcome's
        // own token counts leave out the tool schemas.
        let counted = |outcome: &CompactionOutcome| {
            let tokens = outcome.context_estimate().tokens();
            (crate::compaction::outcome_counts(outcome), Some(tokens))
        };
        let ((counts, tokens), handoff) = match end {
            CompactionEnd::Completed(outcome) => (counted(outcome), None),
            CompactionEnd::HandedOff { outcome, handoff } => (counted(outcome), Some(handoff)),
            CompactionEnd::TakenOver { counts, handoff } => ((counts, None), Some(handoff)),
            CompactionEnd::Cancelled => {
                return self.compaction_stopped(CompactionStatus::Cancelled)
            }
            CompactionEnd::Failed(error) => {
                return self.compaction_stopped(CompactionStatus::Failed { error })
            }
        };
        // A completion whose start was not seen still gets an id.
        let id = self.compaction.take().unwrap_or_else(fresh_compaction_id);
        // Called outside [`Self::map`] too: a compaction ends any message.
        self.messages.interrupt();
        let handoff = handoff.map(|handoff| WireEvent::Handoff {
            compaction: id.clone(),
            handoff: Box::new(handoff),
        });
        let completed = WireEvent::Compaction {
            id,
            status: CompactionStatus::Completed { counts },
        };
        let fill = tokens.map(|tokens| self.fill(tokens));
        handoff.into_iter().chain([completed]).chain(fill).collect()
    }

    /// The compaction under way ending as `status`, a cancel or failure;
    /// nothing when none is under way.
    fn compaction_stopped(&mut self, status: CompactionStatus) -> Vec<WireEvent> {
        let Some(id) = self.compaction.take() else {
            return Vec::new();
        };
        self.messages.interrupt();
        vec![WireEvent::Compaction { id, status }]
    }
}

/// Each live compaction gets a fresh random id: clients may keep a
/// session's events across daemon restarts, and an id that restarts per
/// process would update an earlier card. A replayed compaction's derives
/// from its saved node instead.
fn fresh_compaction_id() -> CompactionId {
    CompactionId::new(format!("compaction-{}", uuid::Uuid::new_v4()))
}
