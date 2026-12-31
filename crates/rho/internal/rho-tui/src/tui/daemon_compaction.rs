//! A daemon session's compactions as [`DaemonView`]s: each compaction's
//! status events, and a handoff's `handoff` event beside its compaction
//! (see [`SessionEvent::Handoff`](rho_protocol::SessionEvent::Handoff)).
//!
//! A handoff's compaction starts with the trigger `handoff`, and its card
//! opens on the `handoff` event right after, which names where the session
//! goes. A replay sends a saved handoff as its `handoff` event, then its
//! `completed`, with no start. A handoff that a `/handoff` prompt starts is
//! that turn's command, as a `/compact` prompt's compaction is: the turn's
//! `user_message` says so.

use rho_protocol::{CompactionId, CompactionStatus, CompactionTrigger, ContextHandoff};

use super::{
    daemon_events::DaemonView,
    handoff_display::{HandoffUiEnd, HandoffUiOutcome},
};
use rho_sessions::commands::{parse_command, CommandId};
use rho_sessions::presentation::compaction::{CompactionDisplayFacts, CompactionUiOutcome};

/// The compactions of the session the TUI follows.
#[derive(Default)]
pub(super) struct DaemonCompactions {
    /// The compaction under way, from its start until its end.
    live: Option<CompactionId>,
    /// The latest `handoff` event, under its compaction's id, until that
    /// compaction ends.
    handoff: Option<(CompactionId, ContextHandoff)>,
    /// Whether the turn under way's prompt is `/handoff`, until its handoff
    /// opens or the turn ends.
    handoff_prompted: bool,
}

impl DaemonCompactions {
    /// The turn under way's prompt is `text`, as its `user_message` shows it.
    pub(super) fn prompted(&mut self, text: &str) {
        let first_line = text.lines().next().unwrap_or_default();
        self.handoff_prompted = matches!(
            parse_command(first_line),
            Ok(Some(invocation)) if invocation.id == CommandId::Handoff
        );
    }

    /// The turn under way ended.
    pub(super) fn turn_ended(&mut self) {
        self.handoff_prompted = false;
    }

    /// What compaction `id` reaching `status` changes, `replayed` or live.
    pub(super) fn status(
        &mut self,
        id: CompactionId,
        status: CompactionStatus,
        replayed: bool,
    ) -> Vec<DaemonView> {
        if let CompactionStatus::Started { trigger } = status {
            self.live = Some(id);
            return match trigger {
                // Its `handoff` event, right after, opens the card.
                Some(CompactionTrigger::Handoff) => Vec::new(),
                trigger => vec![DaemonView::CompactionStarted {
                    command: trigger == Some(CompactionTrigger::Command),
                }],
            };
        }
        // Every status but `started` ends the compaction.
        self.live = None;
        let handoff = self
            .handoff
            .take_if(|(compaction, _)| *compaction == id)
            .map(|(_, handoff)| Box::new(handoff));
        let outcome = match (handoff, status) {
            (Some(handoff), CompactionStatus::Completed { counts }) => {
                let facts = CompactionDisplayFacts::from_wire(counts);
                return handoff_ended(handoff, HandoffUiOutcome::HandedOff(facts), replayed);
            }
            (Some(handoff), CompactionStatus::Cancelled) => {
                return handoff_ended(handoff, HandoffUiOutcome::Cancelled, replayed);
            }
            (Some(handoff), CompactionStatus::Failed { error }) => {
                let outcome = HandoffUiOutcome::Failed { detail: error };
                return handoff_ended(handoff, outcome, replayed);
            }
            (_, CompactionStatus::Completed { counts }) => {
                CompactionUiOutcome::from_facts(CompactionDisplayFacts::from_wire(counts))
            }
            (_, CompactionStatus::Cancelled) => CompactionUiOutcome::Cancelled,
            (_, CompactionStatus::Failed { error }) => CompactionUiOutcome::failed(error),
            // `Unknown`, or a status a newer daemon sends.
            _ => CompactionUiOutcome::Unchanged {
                detail: "compaction ended".into(),
            },
        };
        vec![DaemonView::CompactionEnded { outcome, replayed }]
    }

    /// What `handoff`, the latest `handoff` event of compaction
    /// `compaction`, changes: the card opens on the first one of the
    /// compaction under way. The one sent again with the summary, and a
    /// replay's, only wait for the compaction's end.
    pub(super) fn handoff(
        &mut self,
        compaction: CompactionId,
        handoff: ContextHandoff,
    ) -> Vec<DaemonView> {
        let first = self
            .handoff
            .as_ref()
            .is_none_or(|(seen, _)| *seen != compaction);
        let opens = first && self.live.as_ref() == Some(&compaction);
        let view = opens.then(|| DaemonView::HandoffStarted {
            command: std::mem::take(&mut self.handoff_prompted),
            handoff: Box::new(handoff.clone()),
        });
        self.handoff = Some((compaction, handoff));
        view.into_iter().collect()
    }
}

fn handoff_ended(
    handoff: Box<ContextHandoff>,
    outcome: HandoffUiOutcome,
    replayed: bool,
) -> Vec<DaemonView> {
    vec![DaemonView::HandoffEnded {
        end: HandoffUiEnd { handoff, outcome },
        replayed,
    }]
}

#[cfg(test)]
#[path = "daemon_compaction_tests.rs"]
mod tests;
