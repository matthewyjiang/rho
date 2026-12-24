//! The pull requests of the sessions listed, and when to ask for them. The
//! TUI does not follow these sessions, so no event says that one changed.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use rho_protocol::{BranchLookup, SessionId, SessionPullRequests};

use crate::tui::pull_requests::LOOKING_EVERY;

/// Half of the ten minutes the daemon keeps reading listed pull requests
/// for, so one late request does not stop the reads (`rho-protocol`,
/// `methods/pull_request.rs`).
const EVERY: Duration = Duration::from_secs(300);

#[derive(Default)]
pub(super) struct ListedPullRequests {
    pub(super) sets: HashMap<SessionId, SessionPullRequests>,
    /// When each session was last asked for.
    asked: HashMap<SessionId, Instant>,
    /// Those whose set changed since, or is not read yet.
    again: HashSet<SessionId>,
}

impl ListedPullRequests {
    /// Which of the `listed` sessions to ask for at `now`: those never asked
    /// for, those the daemon would soon stop reading, and those owed again.
    /// The daemon runs `git` for each, so no more than these.
    pub(super) fn due<'a>(
        &mut self,
        listed: impl Iterator<Item = &'a SessionId>,
        now: Instant,
    ) -> Vec<SessionId> {
        let due: Vec<SessionId> = listed
            .filter(|&id| {
                self.asked.get(id).is_none_or(|&asked| {
                    let rested = now.duration_since(asked);
                    rested >= EVERY || (rested >= LOOKING_EVERY && self.again.contains(id))
                })
            })
            .cloned()
            .collect();
        for id in &due {
            self.again.remove(id);
            self.asked.insert(id.clone(), now);
        }
        due
    }

    /// `sessions` changed, or could not be read, so their sets may be old.
    pub(super) fn owe(&mut self, sessions: impl IntoIterator<Item = SessionId>) {
        self.again.extend(sessions);
    }

    /// Takes an answer. A branch still being looked up is asked for again.
    pub(super) fn answered(&mut self, sets: HashMap<SessionId, SessionPullRequests>) {
        let looking = sets.iter().filter(|(_, set)| {
            set.branch.as_ref().is_some_and(|branch| {
                branch.lookup == BranchLookup::Looking && branch.trouble.is_none()
            })
        });
        self.again.extend(looking.map(|(id, _)| id.clone()));
        self.sets.extend(sets);
    }
}

#[cfg(test)]
#[path = "pull_requests_tests.rs"]
mod tests;
