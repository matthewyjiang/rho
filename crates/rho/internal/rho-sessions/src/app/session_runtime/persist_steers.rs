//! The steers offered to a turn's run, as the turn's saves write them.

use std::collections::BTreeSet;

use rho_protocol::MessageOrigin;
use rho_sdk::{model::Message, SteeringId, UserInput};

use super::{TurnCheckpoint, TurnDisplay};
use crate::{
    app::peer_sessions::Receipt,
    session::tree::{DisplayMarks, MessageKey},
};

/// The steers offered to the run, each known by its place. A withdrawn one
/// that nothing keeps never matches a history row.
#[derive(Debug, Default)]
pub(super) struct Steers {
    offered: Vec<Steered>,
    /// Those the run said it applied, whether or not it is known yet which
    /// they are.
    pub(super) applied: BTreeSet<SteeringId>,
}

impl Steers {
    pub(super) fn push(&mut self, steered: Steered) {
        self.offered.push(steered);
    }

    pub(super) fn at(&self, at: usize) -> &Steered {
        &self.offered[at]
    }

    /// The first steer that `row` can be and no save wrote, nor the one under
    /// way, which writes those at `taken`: two may have the same words.
    pub(super) fn unwritten(&self, row: &Message, taken: &[usize]) -> Option<usize> {
        let mut steers = self.offered.iter().enumerate();
        let found = steers.find(|(at, steered)| {
            steered.row == SteerRow::Unwritten && steered.model == *row && !taken.contains(at)
        });
        found.map(|(at, _)| at)
    }

    /// Has `change` change the one kept under `key`, unless a save wrote it.
    fn change_kept(&mut self, key: &MessageKey, change: impl FnOnce(&mut Steered)) {
        let save = self.offered.iter_mut().find(|steered| {
            let save = steered.save.as_ref();
            save.is_some_and(|save| &save.key == key) && steered.row == SteerRow::Unwritten
        });
        if let Some(steered) = save {
            change(steered);
        }
    }

    /// A save wrote those at `places`. Returns the receipts of those the host tracks.
    pub(super) fn mark_written(&mut self, places: &[usize]) -> Vec<Receipt> {
        let mut saved = Vec::new();
        for &at in places {
            let steered = &mut self.offered[at];
            steered.row = SteerRow::Written;
            saved.extend(steered.save.as_ref().map(|save| save.saved.clone()));
        }
        saved
    }
}

/// A steer offered to the run.
#[derive(Debug)]
pub(super) struct Steered {
    /// The model's stamped copy, which the run appends to history.
    pub(super) model: Message,
    /// The row shown for it.
    pub(super) shown: Message,
    /// Who wrote it, when the person did not.
    pub(super) origin: Option<MessageOrigin>,
    pub(super) save: Option<SteerSave>,
    /// The id the run accepted it under, once a [`SteerSave`]'s host told.
    pub(super) id: Option<SteeringId>,
    pub(super) row: SteerRow,
}

/// What became of a steer's row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SteerRow {
    Unwritten,
    Written,
    /// Known only for a [`SteerSave`].
    Withdrawn,
}

/// What the host needs when a steer reaches the saved conversation.
#[derive(Clone)]
pub struct SteerSave {
    /// The full quote and action for a queued reply or reaction.
    pub about: Option<Box<rho_protocol::PromptAbout>>,
    /// What its row is saved under, which tells a later load that the
    /// conversation has it.
    pub key: MessageKey,
    /// Run once the row is saved, holding none of the session's locks.
    pub saved: Receipt,
}

impl Steered {
    pub(super) fn mark(&self, marks: &mut DisplayMarks, row: usize) -> Option<MessageKey> {
        if let Some(origin) = &self.origin {
            marks.origins.push((row, origin.clone()));
        }
        let save = self.save.as_ref()?;
        save.mark_about(marks, row);
        Some(save.key.clone())
    }
}

impl SteerSave {
    fn mark_about(&self, marks: &mut DisplayMarks, row: usize) {
        if let Some(about) = &self.about {
            marks.about.push((row, about.clone()));
        }
    }
}

impl std::fmt::Debug for SteerSave {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("SteerSave").field(&self.key).finish()
    }
}

impl TurnDisplay {
    /// Adds to a save's `rows` those of the tracked steers the run read that
    /// neither it nor an earlier save writes in its place, nor a later one,
    /// which has the rows `later`: a compaction took that place. A row under
    /// its key is all that tells a steer's host that the conversation has it.
    pub(super) fn add_read_steers(
        &self,
        rows: &mut Vec<Message>,
        marks: &mut DisplayMarks,
        written: &mut Vec<usize>,
        later: &[Message],
    ) {
        for (at, steered) in self.steered.offered.iter().enumerate() {
            let (Some(id), Some(save)) = (&steered.id, &steered.save) else {
                continue;
            };
            if steered.row == SteerRow::Unwritten
                && self.steered.applied.contains(id)
                && !written.contains(&at)
                && !later.contains(&steered.model)
            {
                save.mark_about(marks, rows.len());
                marks.keys.push((rows.len(), save.key.clone()));
                rows.push(steered.shown.clone());
                written.push(at);
            }
        }
    }
}

impl TurnCheckpoint {
    /// Records the row shown for a steer the run may apply as `model`, so
    /// saves write `shown` in place of the stamped copy, marked with
    /// `origin` when the person did not write it.
    pub(in crate::app::session_runtime) fn record_steer(
        &self,
        model: &UserInput,
        shown: &UserInput,
        origin: Option<MessageOrigin>,
        save: Option<SteerSave>,
    ) {
        self.0.lock_display().steered.push(Steered {
            model: Message::User(model.blocks().into()),
            shown: Message::User(shown.blocks().into()),
            origin,
            save,
            id: None,
            row: SteerRow::Unwritten,
        });
    }

    /// The run accepted the steer kept under `key` as `id`.
    pub(in crate::app::session_runtime) fn accept_kept(&self, key: &MessageKey, id: SteeringId) {
        self.0.lock_display().steered.change_kept(key, |steered| {
            steered.id = Some(id);
        });
    }

    /// The run applied the steers `ids` names.
    pub(in crate::app::session_runtime) fn steers_applied(&self, ids: &[SteeringId]) {
        let mut display = self.0.lock_display();
        display.steered.applied.extend(ids.iter().cloned());
    }

    /// The steer kept under `key` was withdrawn. Another with the same words
    /// must not be saved as it.
    pub(in crate::app::session_runtime) fn forget_kept(&self, key: &MessageKey) {
        self.0.lock_display().steered.change_kept(key, |steered| {
            steered.row = SteerRow::Withdrawn;
        });
    }
}
