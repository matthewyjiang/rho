//! The pull requests of sessions a view lists, and when to ask for them. The
//! TUI does not follow these sessions, so no event says that one changed.

use crate::tui::daemon_failure::ask;
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use rho_protocol::{
    methods::SessionPullRequestList, SessionId, SessionPullRequestListParams, SessionPullRequests,
};

use super::{pull_request_set::is_looking, pull_requests::LOOKING_EVERY};
use rho_daemon_link::daemon_client::Daemon;

#[derive(Debug)]
pub(super) struct ListedPullRequests {
    /// How long an answer is good for.
    every: Duration,
    pub(super) sets: HashMap<SessionId, SessionPullRequests>,
    /// Those the daemon last left out of its answer.
    left_out: HashSet<SessionId>,
    /// When each session was last asked for.
    asked: HashMap<SessionId, Instant>,
    /// Those whose set changed since, or is not read yet.
    again: HashSet<SessionId>,
}

/// What the daemon answered for the sessions asked for.
#[derive(Debug, Default)]
pub(super) struct Answered {
    pub(super) sets: HashMap<SessionId, SessionPullRequests>,
    /// Those it left out, as it does a deleted one, and one it could not
    /// look up just then.
    pub(super) left_out: Vec<SessionId>,
    /// Those that could not be read, and why.
    pub(super) unread: Vec<SessionId>,
    pub(super) why: Option<String>,
}

/// Reads the pull requests of `sessions`, which the daemon then keeps read
/// for ten minutes.
pub(super) async fn read(daemon: &Daemon, sessions: Vec<SessionId>) -> Answered {
    let mut answered = Answered::default();
    for sessions in sessions.chunks(SessionPullRequestListParams::MAX_SESSIONS) {
        let params = SessionPullRequestListParams::new(sessions.to_vec());
        match ask::<SessionPullRequestList>(daemon, &params).await {
            Ok(listed) => {
                let sets: HashMap<_, _> = listed
                    .sessions
                    .into_iter()
                    .map(|listed| (listed.session, listed.pull_requests))
                    .collect();
                let left_out = sessions.iter().filter(|id| !sets.contains_key(id));
                answered.left_out.extend(left_out.cloned());
                answered.sets.extend(sets);
            }
            Err(error) => {
                answered.unread.extend_from_slice(sessions);
                answered.why = Some(error.to_string());
            }
        }
    }
    answered
}

impl ListedPullRequests {
    /// None read yet. Each is asked for again after `every`, which is to be
    /// well within the ten minutes the daemon keeps reading it for.
    pub(super) fn new(every: Duration) -> Self {
        Self {
            every,
            sets: HashMap::new(),
            left_out: HashSet::new(),
            asked: HashMap::new(),
            again: HashSet::new(),
        }
    }

    /// Which of the `listed` sessions to ask for at `now`: those never asked
    /// for, those asked for too long ago, and those owed again. The daemon
    /// runs `git` for each, so no more than these.
    pub(super) fn due<'a>(
        &mut self,
        listed: impl Iterator<Item = &'a SessionId>,
        now: Instant,
    ) -> Vec<SessionId> {
        let due: Vec<SessionId> = listed
            .filter(|&id| {
                self.asked.get(id).is_none_or(|&asked| {
                    let rested = now.duration_since(asked);
                    rested >= self.every || (rested >= LOOKING_EVERY && self.again.contains(id))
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

    /// Asks for all of them at once, in place of an ask dropped unanswered.
    pub(super) fn ask_again(&mut self) {
        self.asked.clear();
    }

    /// Takes an answer. What the daemon still reads for the first time is
    /// asked for again.
    pub(super) fn answered(&mut self, answered: Answered) {
        let loading = answered.sets.iter().filter(|(_, set)| is_loading(set));
        self.again.extend(loading.map(|(id, _)| id.clone()));
        self.again.extend(answered.unread);
        // One left out keeps what is known of it: it may only have been
        // unreadable.
        self.left_out.extend(answered.left_out);
        self.sets.extend(answered.sets);
    }

    /// Whether the daemon never had anything to say of `session`.
    pub(super) fn is_missing(&self, session: &SessionId) -> bool {
        self.left_out.contains(session) && !self.sets.contains_key(session)
    }
}

/// Whether the daemon still reads something of `set` for the first time.
fn is_loading(set: &SessionPullRequests) -> bool {
    let mut linked = set.linked.iter();
    is_looking(set) || linked.any(|link| link.summary.is_none() && link.trouble.is_none())
}

#[cfg(test)]
#[path = "listed_pull_requests_tests.rs"]
mod tests;
