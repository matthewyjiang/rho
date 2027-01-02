//! Session marks and places over the socket (`rho/session/mark`,
//! `rho/session/place`), and the `done` the daemon shows for a session whose work is over.
//!
//! The mark a person sets is saved with the session, beside its title (see
//! `rho_sessions::session`'s `mark`), so it needs no loaded session. The daemon
//! saves none of its own: each time a session is listed, or something that
//! may finish it changes, it works out when the work was over from what the
//! session's job and pull request record keep ([`Work::finished_at`]), and
//! shows it done as [`SessionMark::shown`] says. So no turn has to come for a
//! session to be done, and a later daemon says the same.
//!
//! A turn's end records only how it left the work ([`turn_ended`]). A merge
//! is found by the pull request poller, watched or not, and for a session in
//! a worktree of its own a pull request of its branch is linked once a
//! lookup finds it (see `crate::app::pull_requests`' poller).

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

use rho_protocol::{self as wire, ErrorCode, RpcError};
use rho_sdk::{CancellationToken, SessionId};

use super::{
    engine::Engine,
    pull_request_wake::AtTurnEnd,
    pull_requests::worktree_of,
    reopen::{not_found, parse_session},
    store::store_blocking,
    Held, LoadedSession, Sessions,
};
use crate::app::daemon_host::jobs::{JobId, JobListing, JobRegistry, JobState, Left, TurnEnd};
use rho_pull_requests::{
    checkout::{Checkout, Worktree},
    LINKED_POLL,
};
use rho_sessions::app::served_tools::ServedTools;
use rho_sessions::app::session_address::Addressed;
use rho_sessions::{
    app::{
        peer_sessions::PeerTurnEnd,
        starter_report::{ReportKind, StarterReport},
        unix_ms,
    },
    session::{Arranged, NewMark, Session as StoredSession, SessionMark},
};

impl Sessions {
    /// Saves or clears a session's mark, then tells the clients attached
    /// to it, if the daemon has it loaded.
    pub(in crate::app::daemon_host) async fn mark(
        &self,
        params: wire::SessionMarkParams,
    ) -> Result<wire::SessionMarkResponse, RpcError> {
        if let (Some(wire::NewSessionMark::DoneBy { by }), None) = (&params.mark, &params.place) {
            return self
                .done_by(&params.session, Addressed::Here(parse_session(by)?))
                .await;
        }
        self.save_mark(&parse_session(&params.session)?, params.mark, params.place)
            .await
    }

    pub(in crate::app::daemon_host) async fn done_by(
        &self,
        session: &wire::SessionId,
        by: Addressed,
    ) -> Result<wire::SessionMarkResponse, RpcError> {
        // Keep an unloaded session closed, and exclude a turn start on a
        // loaded one from the activity check through the store's timestamp.
        let id = parse_session(session)?;
        let _reopening = self.reopening.lock(&id).await;
        let loaded = self.loaded().get(&id).cloned();
        let job = match &loaded {
            Some(session) => Some(session.job.clone()),
            None => self.job_writing(&id),
        };
        let Some(job) = job.filter(|job| self.jobs.under_starter(job, &by)) else {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "you can only mark a session you started or one started under it as done",
            ));
        };
        let _held = loaded.as_ref().map(Held::mark).transpose()?;
        let job = self.jobs.get(&job).ok_or_else(|| not_found(&id))?;
        if job.state == JobState::WaitingForInput || job.waits_for_answer() {
            return Err(RpcError::new(
                ErrorCode::SessionBusy,
                "the session is waiting for an answer",
            ));
        }
        if job.state.in_progress() || self.queues.waits(&id) {
            return Err(RpcError::new(
                ErrorCode::SessionBusy,
                "the session is still running or has a message waiting",
            ));
        }
        self.save_mark(&id, Some(wire::NewSessionMark::Done), None)
            .await
    }

    async fn save_mark(
        &self,
        id: &SessionId,
        mark: Option<wire::NewSessionMark>,
        place: Option<wire::Place>,
    ) -> Result<wire::SessionMarkResponse, RpcError> {
        let _telling = self.telling_marks.lock(id).await;
        // Clearing the mark of a finished session puts it back.
        let asked = match new_mark(mark, place)? {
            None => self.finished_at(id).map(|_| NewMark::Kept),
            asked => asked,
        };
        let (rho_home, saved) = (self.rho_home.clone(), id.clone());
        let change = store_blocking("save the session's mark", move || {
            StoredSession::arrange(&rho_home, saved.as_str(), |before, now| match asked {
                Some(mark) => mark.on(before, now),
                None => Arranged {
                    mark: None,
                    ..before
                },
            })
        });
        let change = change.await?.ok_or_else(|| not_found(id))?;
        if change.before != change.after {
            self.tell_mark(id, change.after.mark.clone());
        }
        Ok(wire::SessionMarkResponse::new(
            change.after.mark.map(mark_to_wire),
        ))
    }

    /// Saves where a person put a session. Its clients hear of the move as of
    /// a change to its mark, which has them list the sessions again.
    pub(in crate::app::daemon_host) async fn place(
        &self,
        params: wire::SessionPlaceParams,
    ) -> Result<wire::SessionPlaceResponse, RpcError> {
        let id = parse_session(&params.session)?;
        let (rho_home, saved) = (self.rho_home.clone(), id.clone());
        let change = store_blocking("save the session's place", move || {
            StoredSession::arrange(&rho_home, saved.as_str(), |before, _| Arranged {
                place: Some(params.place),
                ..before
            })
        });
        let change = change.await?.ok_or_else(|| not_found(&id))?;
        if change.before != change.after {
            self.tell_shown(&id, self.finished_at(&id)).await;
        }
        Ok(wire::SessionPlaceResponse::default())
    }

    /// When session `id`'s work was over, in unix milliseconds, if it is.
    pub(super) fn finished_at(&self, id: &SessionId) -> Option<u64> {
        let [listing] = self.listing_of([id.as_str()]).try_into().ok()?;
        listing.finished_at
    }

    /// What the jobs say of each session `ids` names for a session list, in
    /// order, and when its work was over.
    pub(super) fn listing_of<'a>(
        &self,
        ids: impl IntoIterator<Item = &'a str> + Clone,
    ) -> Vec<Listing> {
        let standings = self.pull_requests.service().standings();
        let listed = self.jobs.listing_of(ids.clone());
        // The bot's sessions last, whatever work they did or watched.
        let bots = self.bots.all();
        let lasts = |id: &SessionId| {
            bots.iter()
                .any(|bot| bot.is_chat(id) || bot.has_session(id.as_str()))
        };
        ids.into_iter()
            .zip(listed)
            .map(|(id, job)| {
                let finished_at = SessionId::from_string(id).ok().and_then(|id| {
                    let mut work = job.work;
                    work.started_runs |= self.runs_on(&id);
                    work.waits |= self.queues.waits(&id);
                    let standing = standings.get(&id).copied().unwrap_or_default();
                    let finished_at = work.finished_at(standing)?;
                    (!lasts(&id)).then_some(finished_at)
                });
                Listing { job, finished_at }
            })
            .collect()
    }

    /// Whether session `id` waits on work no job of this daemon's says.
    fn runs_on(&self, id: &SessionId) -> bool {
        // Copied out, so the daemon-wide map is not held while its work is read.
        let loaded = self.loaded().get(id).cloned();
        let here = loaded.is_some_and(|session| session.background.runs());
        here || self.background_history.lost_in_restart(id)
            || crate::app::mesh::reach::MeshReach::get()
                .is_some_and(|reach| reach.children.working_for(id))
    }

    /// Tells a loaded session's clients as its work is over, or no longer
    /// is, until the daemon starts stopping, and those who follow the jobs as
    /// that of one not loaded changes. Only the session of a job that moved is
    /// looked at.
    pub(super) async fn tell_finished(&self) {
        let Some(mut moves) = self.jobs.take_work_moves() else {
            return;
        };
        let mut told: HashMap<SessionId, (Option<u64>, Option<u64>)> = HashMap::new();
        loop {
            let first = tokio::select! {
                () = self.stopping.cancelled() => return,
                Some(first) = moves.recv() => first,
                else => return,
            };
            let mut moved = HashSet::from([first]);
            moved.extend(std::iter::from_fn(|| moves.try_recv().ok()));
            // Most are of sessions at work. Only for one that may be done are
            // all jobs gone over, which turns that start or save wait for.
            let standings = self.pull_requests.service().standings();
            let (mut open, mut may_be_over) = (Vec::new(), Vec::new());
            for job in &moved {
                let session = self.jobs.may_be_over(job, &standings);
                // Not an earlier job of a session that is loaded.
                let current = |id: &SessionId| {
                    let loaded = self.loaded();
                    loaded.get(id).is_none_or(|session| session.job == *job)
                };
                match session.filter(|(id, _)| current(id)) {
                    Some((id, true)) => may_be_over.push(id),
                    Some((id, false)) => open.push((id, Listing::default())),
                    None => {}
                }
            }
            let mut unloaded = false;
            let listings = self.listing_of(may_be_over.iter().map(SessionId::as_str));
            for (id, listing) in std::iter::zip(may_be_over, listings).chain(open) {
                // A turn's saves outdate the `done` told before it.
                let ended = listing.job.seen.turn_ended_at_ms;
                let done = (listing.finished_at, listing.finished_at.and(ended));
                let before = told.insert(id.clone(), done);
                if !self.loaded().contains_key(&id) {
                    // Untold, a list may show it as it was before this daemon.
                    unloaded |= before != Some(done);
                } else if before.unwrap_or_default() != done {
                    self.tell_shown(&id, listing.finished_at).await;
                }
            }
            if unloaded {
                self.tell_lists_changed();
            }
        }
    }

    /// Tells the clients of session `id`, finished at `finished_at` if it is,
    /// the mark it shows.
    async fn tell_shown(&self, id: &SessionId, finished_at: Option<u64>) {
        let _telling = self.telling_marks.lock(id).await;
        let (rho_home, saved) = (self.rho_home.clone(), id.clone());
        let shown = store_blocking("read the session's mark", move || {
            StoredSession::shown_mark(&rho_home, saved.as_str(), finished_at)
        });
        match shown.await {
            Ok(mark) => self.tell_mark(id, mark),
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::marks", session = %id, %error, "could not tell a session's clients its mark");
            }
        }
    }

    /// Tells the clients attached to session `id`, if it is loaded, that its
    /// mark is `mark`, and those who follow the jobs to list the sessions
    /// again.
    fn tell_mark(&self, id: &SessionId, mark: Option<SessionMark>) {
        let loaded = self.loaded().get(id).cloned();
        if let Some(session) = loaded {
            session.feed.publish([wire::SessionEvent::MarkChanged {
                mark: mark.map(mark_to_wire),
            }]);
        }
        self.tell_lists_changed();
    }

    /// As [`lists_changed`].
    pub(super) fn tell_lists_changed(&self) {
        if let Some(children) = self.remote_children.get() {
            children.lists_changed();
        }
    }
}

/// What a session list says of a session beside its saved summary.
#[derive(Default)]
pub(super) struct Listing {
    pub(super) job: JobListing,
    /// When its work was over, in unix milliseconds, if it is.
    pub(super) finished_at: Option<u64>,
}

/// Who sent a prompt, as [`super::peer_hops`] counts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Sender {
    /// A prompt with no grant that limits it: the person's, through a
    /// client, or an outside agent's.
    Person,
    /// Another session's agent through session control, as a lead's
    /// `sessions` tool does: a prompt whose grant limits it (see `grant`).
    SessionControl,
}

/// How a turn ended, as its end is about to be told.
pub(super) struct TurnClose<'a> {
    pub(super) end: &'a TurnEnd,
    pub(super) outcome: Option<&'a wire::TurnOutcome>,
    /// Whether the turn began: one that ends before it did saved nothing,
    /// and only its prompt's answer tells its end (see `DaemonView`).
    pub(super) began: bool,
}

/// How a turn that ended as `close` says, `report` the last it made, left
/// its session's work; `None` for one that did not answer, or began
/// nothing. One that was refused or ran out of steps asks its starter for
/// something, so it says nothing in a session that `reports` to none.
fn left(close: &TurnClose<'_>, report: Option<ReportKind>, reports: bool) -> Option<Left> {
    let stopped = if reports { Left::Asked } else { Left::AsItWas };
    if !close.began {
        return None;
    }
    match super::peer_wake::turn_end(close.end, close.outcome, report) {
        PeerTurnEnd::Answered { report, stop, .. } => Some(match report {
            Some(ReportKind::Done) => Left::Done,
            Some(ReportKind::NeedsDecision | ReportKind::Blocked) => Left::Asked,
            None if stop == wire::AnswerStop::Refusal => stopped,
            None => Left::AsItWas,
        }),
        PeerTurnEnd::StepLimit { .. } => Some(stopped),
        // The job's record says so itself.
        PeerTurnEnd::Failed { .. }
        | PeerTurnEnd::Cancelled
        | PeerTurnEnd::TimedOut { .. }
        | PeerTurnEnd::Interrupted => None,
    }
}

/// Records how `session`'s turn, which ended as `close` says on `engine`,
/// left its work. Call before the end is told. Returns when, for
/// [`OwnBranches::read`] once it was.
pub(super) fn turn_ended(
    session: &LoadedSession,
    engine: &Engine,
    close: &TurnClose<'_>,
) -> Option<u64> {
    let report = match engine {
        Engine::Rho(runtime) => runtime.starter_report(),
        Engine::Acp(turns) => turns.served().and_then(ServedTools::report),
    };
    let blank = matches!(close.outcome, Some(wire::TurnOutcome::Answered { text, .. })
        if report.is_some_and(StarterReport::is_writing) && text.trim().is_empty());
    let reports = session.peer_wake.reports_to().is_some();
    let left = match left(close, report.and_then(StarterReport::last), reports)? {
        // Its starter is told that the report it called for is missing.
        _ if blank => Left::Asked,
        left => left,
    };
    session.jobs.work_left(&session.job, left)
}

/// What looks up the branches a session has of its own. Not the session,
/// which an unload frees while the forge is yet to answer.
pub(super) struct OwnBranches {
    session: SessionId,
    workspace: PathBuf,
    job: JobId,
    jobs: Arc<JobRegistry>,
    /// Whether the session reports to a starter.
    reports: bool,
    pull_requests: AtTurnEnd,
}

impl OwnBranches {
    pub(super) fn of(session: &LoadedSession, pull_requests: AtTurnEnd) -> Self {
        Self {
            session: session.id.clone(),
            workspace: session.workspace.clone(),
            job: session.job.clone(),
            jobs: Arc::clone(&session.jobs),
            reports: session.peer_wake.reports_to().is_some(),
            pull_requests,
        }
    }

    /// Looks them up after the session's turn that ended at `ended`, as a
    /// pull request the turn opened leaves its work open, though no client
    /// may have listed the session to find it. Until each is answered for,
    /// the session does not show as finished before that turn, so this asks
    /// again, unless a later turn's end does: first after [`LINKED_POLL`],
    /// then after twice as long each time, since some never are, as in a
    /// folder git cannot read.
    pub(super) async fn read(self, ended: u64, stopping: CancellationToken) {
        let read = async {
            let mut wait = LINKED_POLL;
            while !self.answered().await {
                tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::marks", session = %self.session, again_in = ?wait, "a finished session stays active: not every branch it is on could be read");
                tokio::time::sleep(wait).await;
                if !self.jobs.branches_unread(&self.job, ended) {
                    return;
                }
                wait = wait.saturating_mul(2);
            }
            self.jobs.branches_read(&self.job, ended);
        };
        tokio::select! {
            () = read => {}
            () = stopping.cancelled() => {}
        }
    }

    /// Whether the forge answered for each, if the session's work may be
    /// over.
    async fn answered(&self) -> bool {
        let service = &self.pull_requests.service;
        let own = self
            .jobs
            .session_worktrees(std::slice::from_ref(&self.session))
            .pop()
            .flatten();
        let worktree = worktree_of(&self.workspace, own.as_ref());
        let standing = service.standing(&self.session);
        let may_be_over = standing.all_merged_at.is_some() || (self.reports && !standing.unmerged);
        if worktree == Worktree::Shared || !may_be_over {
            return true;
        }
        let (forges, workspace) = (service.forges(), &self.workspace);
        let found = self
            .pull_requests
            .folder_repos
            .look(forges, workspace)
            .await;
        let looked = found.checkout(forges, workspace, worktree).await;
        let left_out = matches!(looked.checkout, Checkout::Repos { left_out: 1.., .. });
        let inbox = service.inbox(&self.session, workspace);
        let answered = inbox.look_up_own_branches(looked.checkout, unix_ms()).await;
        looked.cut_short.is_none() && !left_out && answered
    }
}

/// Tells those who follow the jobs to list the sessions again.
pub(super) fn lists_changed() {
    if let Some(reach) = crate::app::mesh::reach::MeshReach::get() {
        reach.children.lists_changed();
    }
}

/// The mark `rho/session/mark` asks for, which the store stamps.
/// It takes a place only with a pin: [`Sessions::place`] moves any session.
fn new_mark(
    mark: Option<wire::NewSessionMark>,
    place: Option<wire::Place>,
) -> Result<Option<NewMark>, RpcError> {
    let refuse = |why: &str| Err(RpcError::new(ErrorCode::InvalidParams, why));
    let mark = match (mark, place) {
        (Some(wire::NewSessionMark::Pinned), None) => NewMark::Pinned,
        (Some(wire::NewSessionMark::Pinned), Some(place)) => NewMark::PinnedAt(place),
        (_, Some(_)) => {
            return refuse("this call takes a `place` only with the mark `pinned`: move the session with rho/session/place")
        }
        (None, None) => return Ok(None),
        (Some(wire::NewSessionMark::Done), None) => NewMark::Done,
        (Some(wire::NewSessionMark::Snoozed { until }), None) => NewMark::Snoozed { until },
        (Some(wire::NewSessionMark::Kept), None) => NewMark::Kept,
        // Unreachable: this build's protocol crate decoded it, so it knows
        // every kind; the enum is non-exhaustive for clients.
        (Some(_), None) => return refuse("this daemon does not know that kind of mark"),
    };
    Ok(Some(mark))
}

/// `mark` as `rho/session/list_detailed` and `mark_changed` send it.
pub(super) fn mark_to_wire(mark: SessionMark) -> wire::SessionMark {
    match mark {
        SessionMark::Done { at } => wire::SessionMark::Done { at },
        SessionMark::Snoozed { until } => wire::SessionMark::Snoozed { until },
        SessionMark::Pinned { at } => wire::SessionMark::Pinned { at },
        SessionMark::Kept { at } => wire::SessionMark::Kept { at },
    }
}

#[cfg(test)]
#[path = "marks_tests.rs"]
mod tests;
