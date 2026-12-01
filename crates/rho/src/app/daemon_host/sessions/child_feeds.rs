//! The event streams of the subagent and workflow agent node runs the
//! daemon's sessions start (#1668), so a client follows a run as it
//! follows a session: by observing the session the run writes, or for a run
//! on an external agent runtime, the one it is followed under.
//!
//! A run's stream is a [`Feed`] like a loaded session's, with one turn: the
//! run. It opens when the run opens its session, which may be long after
//! the run started, while it waits for capacity; an observe meanwhile is
//! refused as any other of a session a job writes, and the client asks
//! again. The stream carries the run's events as its child sends them,
//! the run's job states, and how the run ended, then closes. Nobody
//! attaches to it to prompt, steer, or answer: a run's questions go to its
//! parent session.
//!
//! Once a Rho run ends, an observe reads its session from its file. An
//! external runtime's run saves none, so its closed stream stays listed
//! instead, and an observe replays it, until the daemon stops or the
//! streams kept so outgrow [`KEPT_STREAM_BYTES`], which drops the oldest.

use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use rho_protocol::{
    self as wire, Cursor, DetachReason, SessionAttachResponse, Subscription, TurnOutcome,
};
use rho_sdk::SessionId;
use tokio::sync::watch;

use super::{attach_response, feed::Feed};
use crate::app::{daemon_host::jobs::JobState, subagent_pool::RunSession};

/// How many bytes of events the ended external runs' streams keep in all.
//
// Measured over the 573 subagent runs saved here in 9 days, Rho's (no
// external run was saved): a run's journal of the events it showed was
// 298 KB at the median, 1.14 MB at p99, and 3.1 MB at most, and the
// busiest day ran 100. This keeps a busy day of median runs about twice,
// and more than any one stream holds (`feed::REPLAY_BUFFER_BYTES`).
pub(super) const KEPT_STREAM_BYTES: usize = 64 * 1024 * 1024;

/// The streams of the runs under way, and of the external runs that
/// ended, by the session each writes or is followed under.
#[derive(Clone, Default)]
pub(in crate::app::daemon_host) struct ChildFeeds {
    runs: Arc<Mutex<Runs>>,
}

#[derive(Default)]
struct Runs {
    listed: HashMap<SessionId, Listed>,
    /// The ended runs whose streams stay listed, oldest first, with the
    /// bytes each keeps.
    kept: VecDeque<(SessionId, usize)>,
    kept_bytes: usize,
}

impl Runs {
    /// Keeps the stream of `session`'s ended run listed, which holds
    /// `bytes`, dropping the oldest kept ones past [`KEPT_STREAM_BYTES`].
    fn keep(&mut self, session: SessionId, bytes: usize) {
        self.kept.push_back((session, bytes));
        self.kept_bytes += bytes;
        while self.kept_bytes > KEPT_STREAM_BYTES {
            let Some((dropped, bytes)) = self.kept.pop_front() else {
                break;
            };
            self.kept_bytes -= bytes;
            self.listed.remove(&dropped);
            tracing::warn!(
                session = %dropped,
                budget = KEPT_STREAM_BYTES,
                asked = self.kept_bytes + bytes,
                "dropped an ended external run's events past the kept streams' budget; observing its session now fails"
            );
        }
    }
}

/// One run's stream as an observe finds it.
#[derive(Clone)]
struct Listed {
    workspace: PathBuf,
    /// The run's feed, once the run opened its session.
    feed: watch::Receiver<Option<Arc<Feed>>>,
    /// The session whose turns the run works for; `None` when the daemon
    /// knew none.
    owner: Option<SessionId>,
}

impl ChildFeeds {
    /// Lists the stream of a run about to write `session` in `workspace`,
    /// for the turns of session `owner`, whose job is in `state`. The
    /// stream is listed until the returned [`ChildStream`] drops, or for a
    /// [`RunSession::Followed`] one, which nothing saves, until the kept
    /// streams outgrow their budget, or until `owner` is deleted
    /// ([`Self::forget`]).
    pub(in crate::app::daemon_host) fn list(
        &self,
        session: RunSession,
        owner: Option<SessionId>,
        workspace: PathBuf,
        state: &JobState,
    ) -> ChildStream {
        let (feed, listed) = watch::channel(None);
        let mut runs = self.runs();
        // A kept stream is a followed run's, whose session no other run
        // shows under; one listed again would be dropped with it.
        debug_assert!(!runs.kept.iter().any(|(kept, _)| kept == session.id()));
        runs.listed.insert(
            session.id().clone(),
            Listed {
                workspace,
                feed: listed,
                owner,
            },
        );
        drop(runs);
        ChildStream {
            feeds: self.clone(),
            session,
            turn: wire::TurnId::new(uuid::Uuid::new_v4().hyphenated().to_string()),
            state: state.into(),
            feed,
        }
    }

    /// Subscribes a client to the stream of the run writing `session`,
    /// resuming after its cursor when the stream still can; a kept stream
    /// of an ended run replays, then detaches the client. `None` when no
    /// listed run writes `session`, or the run has not opened it yet: an
    /// observe never waits on a run, which may be queued for long.
    pub(super) fn attach(
        &self,
        session: &SessionId,
        after: Option<&Cursor>,
    ) -> Option<(SessionAttachResponse, Subscription)> {
        let listed = self.runs().listed.get(session)?.clone();
        let feed = listed.feed.borrow().clone()?;
        Some(attach_response(&listed.workspace, feed.attach(after)))
    }

    /// What `rho/job/list` reports of the run writing `session` from its
    /// stream; `None` when no run under way writes it, or the run has not
    /// opened it yet.
    pub(in crate::app::daemon_host) fn live(&self, session: &SessionId) -> Option<wire::JobLive> {
        let listed = self.runs().listed.get(session)?.clone();
        let feed = listed.feed.borrow().clone()?;
        Some(feed.live())
    }

    /// Takes off the list the streams of the runs that worked for
    /// `owners`, the sessions a delete removed: the kept ones, and those of
    /// runs still under way, which the delete stops, so none is kept once
    /// its run ends.
    pub(super) fn forget(&self, owners: &[SessionId]) {
        let mut runs = self.runs();
        let Runs {
            listed,
            kept,
            kept_bytes,
        } = &mut *runs;
        listed.retain(|_, listed| {
            !listed
                .owner
                .as_ref()
                .is_some_and(|owner| owners.contains(owner))
        });
        kept.retain(|(session, bytes)| {
            if listed.contains_key(session) {
                return true;
            }
            *kept_bytes -= bytes;
            false
        });
    }

    fn runs(&self) -> MutexGuard<'_, Runs> {
        // Entries are only inserted and removed whole, with their bytes.
        self.runs.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One run's stream, as the task that follows the run writes it. Dropping
/// it closes the stream and takes it off the list, or for an external run,
/// keeps it listed.
pub(in crate::app::daemon_host) struct ChildStream {
    feeds: ChildFeeds,
    session: RunSession,
    /// The stream's one turn: the run.
    turn: wire::TurnId,
    /// Where the run's job is, which the feed opens in.
    state: wire::JobState,
    feed: watch::Sender<Option<Arc<Feed>>>,
}

impl ChildStream {
    /// Opens the stream: the run opened its session, which runs with
    /// `options` as agent `agent`.
    pub(in crate::app::daemon_host) fn open(&self, options: wire::SessionOptions, agent: String) {
        self.feed.send_if_modified(|feed| {
            if feed.is_some() {
                return false;
            }
            *feed = Some(Arc::new(Feed::new(
                self.state,
                Some(self.turn.clone()),
                /*title*/ None,
                options,
                agent,
            )));
            true
        });
    }

    /// Sends `events` to the clients following the run. A run sends none
    /// before it opens its session.
    pub(in crate::app::daemon_host) fn publish(
        &self,
        events: impl IntoIterator<Item = wire::SessionEvent>,
    ) {
        if let Some(feed) = self.feed.borrow().as_ref() {
            feed.publish(events);
        }
    }

    /// Tells the clients following the run that its job is now in `state`.
    pub(in crate::app::daemon_host) fn moved(&mut self, state: &JobState) {
        self.state = state.into();
        self.publish([self.state_event()]);
    }

    /// Ends the run's turn as `outcome`, if it has one to tell, with its
    /// job in `state`, in one publish, as a session's turn ends.
    pub(in crate::app::daemon_host) fn end(
        &mut self,
        outcome: Option<TurnOutcome>,
        state: &JobState,
    ) {
        self.state = state.into();
        let ended = outcome.map(|outcome| wire::SessionEvent::TurnEnded {
            turn: self.turn.clone(),
            outcome,
        });
        self.publish(ended.into_iter().chain([self.state_event()]));
    }

    /// Tells the clients following the run its title is `title`, unless
    /// they know.
    pub(in crate::app::daemon_host) fn titled(&self, title: &str) {
        if let Some(feed) = self.feed.borrow().as_ref() {
            if feed.title().as_deref() != Some(title) {
                feed.publish([wire::SessionEvent::TitleChanged {
                    title: title.to_owned(),
                }]);
            }
        }
    }

    /// Detaches the clients following the run with `reason`, instead of
    /// the [`DetachReason::NotLoaded`] a dropped stream closes with.
    pub(in crate::app::daemon_host) fn close(&self, reason: DetachReason) {
        if let Some(feed) = self.feed.borrow().as_ref() {
            feed.close(reason);
        }
    }

    fn state_event(&self) -> wire::SessionEvent {
        wire::SessionEvent::State {
            state: self.state,
            turn: Some(self.turn.clone()),
        }
    }
}

impl Drop for ChildStream {
    fn drop(&mut self) {
        // The run's session is no longer written: an observe replays it,
        // as one of a saved session's, and detaches.
        self.close(DetachReason::NotLoaded);
        let mut runs = self.feeds.runs();
        // A workflow node that runs again writes the same session, and may
        // have listed its stream already.
        if !runs
            .listed
            .get(self.session.id())
            .is_some_and(|listed| listed.feed.same_channel(&self.feed.subscribe()))
        {
            return;
        }
        let kept = self
            .feed
            .borrow()
            .as_ref()
            .map(|feed| feed.buffered_bytes());
        match (&self.session, kept) {
            // Nothing else holds the run's events.
            (RunSession::Followed(session), Some(bytes)) => runs.keep(session.clone(), bytes),
            // Read from the session's file from here on; a run that never
            // opened its stream has nothing to show.
            (RunSession::Saved(session) | RunSession::Followed(session), _) => {
                runs.listed.remove(session);
            }
        }
    }
}

#[cfg(test)]
#[path = "child_feeds_tests.rs"]
mod tests;
