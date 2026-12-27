//! What mode work from a channel runs in: what the owner chose for the channel,
//! who asked, and what the machine can run.

use serde::{Deserialize, Serialize};

use super::{
    approvals::Work,
    ids::AccountId,
    record::{Channel, Discord},
    service::Refused,
};
use crate::{caller_context::ModeCap, permission::PermissionMode};

/// The mode the owner chose for work from a channel. Never Plan, in which none
/// starts. [`Discord::limit`] says whose work runs in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub(super) struct DefaultMode(PermissionMode);

impl DefaultMode {
    pub(super) fn new(mode: PermissionMode) -> Option<Self> {
        (mode != PermissionMode::Plan).then_some(Self(mode))
    }

    pub(super) fn get(self) -> PermissionMode {
        self.0
    }
}

impl Default for DefaultMode {
    fn default() -> Self {
        Self(PermissionMode::Auto)
    }
}

impl<'de> Deserialize<'de> for DefaultMode {
    /// One that can't be read, as of a newer Rho, is the default: it must not
    /// cost the whole record.
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let saved = serde_json::Value::deserialize(deserializer)?;
        let mode = serde_json::from_value(saved).ok();
        Ok(mode.and_then(Self::new).unwrap_or_default())
    }
}

/// The modes that sessions the private chat starts open in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Modes {
    /// What its person chose for them.
    pub(crate) chosen: Option<PermissionMode>,
    /// What this machine's settings say otherwise.
    pub(crate) otherwise: PermissionMode,
    /// Whether they can run in Auto on this machine.
    pub(crate) runs_auto: bool,
}

impl Modes {
    /// The mode of work held to Auto where its person's sessions open in
    /// `opens_in`: Auto, or Supervised where `runs_auto` is false. In Plan none
    /// starts.
    pub(crate) fn mode_of_work(opens_in: PermissionMode, runs_auto: bool) -> PermissionMode {
        match opens_in {
            PermissionMode::Plan => PermissionMode::Plan,
            PermissionMode::Supervised
            | PermissionMode::AllowEdits
            | PermissionMode::Auto
            | PermissionMode::Bypass => match runs_auto {
                true => PermissionMode::Auto,
                false => PermissionMode::Supervised,
            },
        }
    }

    /// The mode of new work that may run in `limit` at most, on a linked
    /// machine if that says `there` for it.
    pub(super) fn of_work(
        self,
        there: Option<PermissionMode>,
        limit: PermissionMode,
    ) -> PermissionMode {
        match there {
            _ if self.chosen == Some(PermissionMode::Plan) => PermissionMode::Plan,
            // An older Rho there doesn't say whether it has a classifier: in
            // Bypass that is open, and Auto is its word that it runs that.
            Some(there) => {
                let there = Self::mode_of_work(there, there == PermissionMode::Auto);
                ModeCap(there).lower(ModeCap(limit)).0
            }
            None => {
                let opens_in = self.chosen.unwrap_or(self.otherwise);
                match (Self::mode_of_work(opens_in, self.runs_auto), limit) {
                    (PermissionMode::Plan, _) => PermissionMode::Plan,
                    (auto_or_supervised, PermissionMode::Auto) => auto_or_supervised,
                    // Only Auto needs a classifier.
                    (_, limit) => limit,
                }
            }
        }
    }
}

impl Discord {
    /// The loosest mode that work `asker` wants in `channel` may run in now:
    /// more than Auto for the owner alone. Nothing else decides that.
    pub(super) fn limit(&self, channel: &Channel, asker: AccountId) -> PermissionMode {
        let chosen = ModeCap(channel.default_mode.get());
        match asker == self.owner.id {
            true => chosen.0,
            false => chosen.lower(ModeCap(PermissionMode::Auto)).0,
        }
    }

    /// Whether `work`, which `asker` wants, may still run in the mode it was
    /// asked for in.
    pub(super) fn check_mode(
        &self,
        channel: &Channel,
        asker: AccountId,
        work: &Work,
    ) -> Result<(), Refused> {
        match ModeCap(self.limit(channel, asker)).allows(work.mode) {
            true => Ok(()),
            false => Err(Refused::ModeChanged),
        }
    }
}

#[cfg(test)]
#[path = "modes_tests.rs"]
mod tests;
