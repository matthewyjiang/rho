//! Whether a turn stopped because the person stopped it in this terminal.

use rho_protocol::{JobState, TurnId};

use super::DaemonView;

/// The turn this terminal asked to stop, until one rests.
#[derive(Default)]
pub(super) struct AskedStop(Option<TurnId>);

impl AskedStop {
    pub(super) fn of(turn: Option<TurnId>) -> Self {
        Self(turn)
    }

    /// The view of `turn` resting in `state`, if this terminal asked it to:
    /// not of another turn, which followed the one asked unseen.
    pub(super) fn rested(&mut self, state: JobState, turn: Option<&TurnId>) -> Option<DaemonView> {
        if state.in_progress() {
            return None;
        }
        let asked = self.0.take()?;
        (matches!(state, JobState::Cancelled | JobState::Interrupted) && turn == Some(&asked))
            .then_some(DaemonView::StoppedHere)
    }
}
