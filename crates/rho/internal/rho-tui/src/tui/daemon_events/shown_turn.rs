//! The turn the TUI shows, and whether this terminal stopped it.

use rho_protocol::{JobState, TurnId};

use super::{DaemonView, TurnState};

#[derive(Default)]
pub(in crate::tui) struct ShownTurn {
    /// Whether the job's state, as last shown, has a turn under way.
    under_way: bool,
    /// That turn, when the daemon named it.
    id: Option<TurnId>,
    /// The turn this terminal asked to stop, until one rests.
    asked_stop: Option<TurnId>,
}

impl ShownTurn {
    /// The TUI shows `turn` in `state` from now on.
    pub(super) fn show(&mut self, state: &TurnState, turn: Option<&TurnId>) {
        self.under_way = match state {
            TurnState::Queued | TurnState::Running | TurnState::WaitingForInput => true,
            TurnState::Resting(..) => false,
        };
        self.id = turn.filter(|_| self.under_way).cloned();
    }

    pub(super) fn is_under_way(&self) -> bool {
        self.under_way
    }

    /// The turn under way, when the daemon named it.
    pub(in crate::tui) fn id(&self) -> Option<&TurnId> {
        self.id.as_ref()
    }

    /// This terminal asked the turn under way to stop.
    pub(in crate::tui) fn stop_asked(&mut self) {
        self.asked_stop.clone_from(&self.id);
    }

    /// This terminal no longer waits for a turn to stop.
    pub(in crate::tui) fn forget_stop(&mut self) {
        self.asked_stop = None;
    }

    /// The view of `turn` resting in `state`, if this terminal asked it to:
    /// not of another turn, which followed the one asked unseen.
    pub(super) fn rested(&mut self, state: JobState, turn: Option<&TurnId>) -> Option<DaemonView> {
        if state.in_progress() {
            return None;
        }
        let asked = self.asked_stop.take()?;
        (matches!(state, JobState::Cancelled | JobState::Interrupted) && turn == Some(&asked))
            .then_some(DaemonView::StoppedHere)
    }

    /// What a reset keeps: the turn stays on screen until the replay says what
    /// became of it, though the replay's history has none under way.
    pub(super) fn across_reset(&mut self) -> Self {
        Self {
            under_way: false,
            ..std::mem::take(self)
        }
    }
}
