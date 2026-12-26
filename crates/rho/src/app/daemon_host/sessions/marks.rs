//! Session marks over the socket (`rho/session/mark`), and the one the
//! daemon sets itself: a session is marked done when the last of the pull
//! requests linked to it merges, watched or not. For a session in a
//! worktree of its own, the pull request of its branch is one once a lookup
//! found it open, or merged when it opened after the worktree was added
//! (see `crate::app::pull_requests`' poller).
//!
//! A mark is saved with the session, beside its title (see
//! `crate::session`'s `mark`), so it needs no loaded session, and
//! `rho/session/list_detailed` reports it. A change tells a loaded session's
//! attached clients, as a rename does.
//!
//! Only the daemon reads a session's linked pull requests with no one
//! asking. The session is marked done at once, as the poll that read the
//! last merge ends ([`Sessions::mark_merged_done`]), which stands while
//! no turn follows; a daemon that stops between the read and the mark
//! never makes it. When the pull request was watched, a turn then tells
//! the agent of the merge, and the session is marked again as that turn
//! ends ([`turn_ended`]): its saves moved the session's `updated_at` past
//! the first mark, and clients read a session as done only while
//! `updated_at` is not after it. A prompt the person sends later moves
//! `updated_at` past the mark again, which clients read as active; the
//! mark stays, and the turn of such a prompt marks nothing, also when it
//! is the one to tell the agent news that waited. A prompt another
//! session's agent sends through session control, as a lead's "merged,
//! clean up" is, is not the person turning to the session: its turn marks
//! a finished session done again as it ends (see [`turn_ended`]).
//!
//! A merge that leaves another linked pull request unmerged, open or
//! closed, marks nothing either time: the session's work is not over, and
//! a session marked done by mistake is hidden, which is worse than one
//! left listed. The one exception is a pull request the daemon linked for
//! the session's branch that closed without merging, which the branch's
//! next pull request replaces. Neither does a pull request first read after
//! it merged, as one linked for reference, but for the pull request of the
//! branch of the session's own worktree that opened after the worktree was
//! added: the session's own work, which may open and merge while no client
//! lists the session to look its branch up. Nor does a merge while a job the session
//! started is still queued, running, or waiting for input, as a session
//! it started for a pull request not yet opened, or one it starts in the
//! turn that tells it of the merge: that work is the session's too.
//! Nothing marks the session when that job ends; it stays listed until
//! the person or a later merge settles it. A background task of its own,
//! as a build its agent waits for, holds the mark back only until the turn
//! that takes the task's result ends
//! ([`LoadedSession::waits_for_own_work`]); a service, as a dev server,
//! holds nothing. Past that, [`finished`] is the whole rule.
//!
//! A session that reports to the session that started it (see
//! `app::starter_report`), as an orchestrator does, settles on what it
//! reports too, since its work may link no pull request of its own: an
//! orchestrator merges its workers' with `gh`. Its mark follows what its
//! turns tell its starter (see `peer_wake`). A turn that reports `done`
//! marks it done just after the turn's end is told, unless a pull request
//! linked to it is left unmerged, open or closed, after a lookup of its own
//! worktree's branch. The report is its own word that its work is over, so
//! a job it started still in progress, as a worker's turn that tells that
//! worker of its merge, holds nothing back. A turn that tells its starter
//! anything else, another kind of report or an end it could not report
//! from, as a failure, makes it active again: its done mark is cleared, so
//! a client that reads the mark alone sees it too. A turn that tells
//! nothing, as a CI round or a lead's "merged, clean up" does, keeps a
//! session that read as finished finished, as a session-control prompt's
//! turn does any session's ([`Remark::StillDone`]), unless the person
//! prompted it. So does a turn that ended before it began, which saved
//! nothing and whose prompt's answer alone tells its end, and one the
//! daemon's stop cut short: the daemon stopping is no word of the
//! session's. The mark is saved with the session, so it needs nothing of
//! the report across a daemon restart.

use rho_protocol::{self as wire, ErrorCode, RpcError};
use rho_sdk::{CancellationToken, SessionId};

use super::{
    acp_tools::ServedTools,
    engine::Engine,
    pull_request_wake::AtTurnEnd,
    pull_requests::worktree_of,
    reopen::{not_found, parse_session},
    store::store_blocking,
    LoadedSession, Sessions, TurnSlot,
};
use crate::{
    app::{
        daemon_host::jobs::{TurnEnd, WorkLeft},
        peer_sessions::PeerTurnEnd,
        pull_requests::{
            checkout::{Checkout, Worktree},
            unix_ms, AllMerged, PullRequestInbox,
        },
        starter_report::{ReportKind, StarterReport},
    },
    session::{MarkChange, NewMark, Session as StoredSession, SessionMark},
};

fn working_elsewhere(parent: &rho_sdk::SessionId) -> bool {
    crate::app::mesh::reach::MeshReach::get()
        .is_some_and(|reach| reach.children.working_for(parent))
}

impl Sessions {
    /// Saves or clears a session's mark, then tells the clients attached
    /// to it, if the daemon has it loaded.
    pub(in crate::app::daemon_host) async fn mark(
        &self,
        params: wire::SessionMarkParams,
    ) -> Result<wire::SessionMarkResponse, RpcError> {
        let id = parse_session(&params.session)?;
        let asked = params.mark.map(new_mark).transpose()?;
        let change = self
            .change_saved_mark(&id, move |_, now| asked.map(|mark| mark.at(now)))
            .await?
            .ok_or_else(|| not_found(&id))?;
        self.tell_mark(&id, change);
        Ok(wire::SessionMarkResponse::new(
            change.after.map(mark_to_wire),
        ))
    }

    /// Marks done each session whose linked pull requests have all merged,
    /// as [`finished`] says, until the daemon starts stopping: a merge
    /// it read before that is marked first. Not a session that started a
    /// job still in progress, which nothing marks once that job ends. One
    /// that a background task of its own will wake is marked as the turn
    /// that takes the task's result ends ([`turn_ended`]).
    pub(super) async fn mark_merged_done(&self) {
        let Some(mut merged) = self.pull_requests.service().take_all_merged() else {
            return;
        };
        loop {
            let AllMerged { session, at } = tokio::select! {
                biased;
                Some(merged) = merged.recv() => merged,
                () = self.stopping.cancelled() => return,
                else => return,
            };
            // The bot's chat lasts, whatever work it did.
            if self.jobs.session_started_in_progress(&session)
                || working_elsewhere(&session)
                || self.bots.all().iter().any(|bot| bot.is_chat(&session))
            {
                continue;
            }
            if self.own_work_will_wake(&session).await {
                self.pull_requests.service().hold_merge(&session, at);
                continue;
            }
            let merged_at = at / 1000;
            let change =
                self.change_saved_mark(&session, move |mark, now| finished(mark, merged_at, now));
            match change.await {
                Ok(Some(change)) => self.tell_mark(&session, change),
                // Deleted since, or it never saved a turn.
                Ok(None) => {}
                Err(error) => tracing::warn!(
                    %session,
                    %error,
                    "could not mark a session done for its merged pull request"
                ),
            }
        }
    }

    /// Whether a turn is still to come that takes the result of session
    /// `id`'s own background work, also of a task an earlier daemon lost.
    async fn own_work_will_wake(&self, id: &SessionId) -> bool {
        let loaded = self.loaded().get(id).cloned();
        loaded.is_some_and(|session| session.waits_for_own_work())
            || self.wakes_for_lost_task(id).await
    }

    /// Replaces the mark of the session saved under `id`, loaded or not,
    /// with what `change` makes of the one it has and of the time now on
    /// the session store's clock; `None` when nothing is saved under `id`.
    async fn change_saved_mark(
        &self,
        id: &SessionId,
        change: impl FnOnce(Option<SessionMark>, u64) -> Option<SessionMark> + Send + 'static,
    ) -> Result<Option<MarkChange>, RpcError> {
        let (rho_home, id) = (self.rho_home.clone(), id.clone());
        store_blocking("save the session's mark", move || {
            StoredSession::change_mark_of(&rho_home, id.as_str(), change)
        })
        .await
    }

    /// Tells the clients attached to session `id`, if it is loaded, the
    /// mark `change` left, if it changed it.
    fn tell_mark(&self, id: &SessionId, change: MarkChange) {
        let loaded = self.loaded().get(id).cloned();
        if let Some(session) = loaded {
            tell_mark(&session, change);
        }
    }
}

impl LoadedSession {
    /// Whether the session's own background work still runs, or its result
    /// waits for a turn that is due.
    fn waits_for_own_work(&self) -> bool {
        match self.background.left() {
            WorkLeft::Running => true,
            WorkLeft::Untaken => !self.wake_given_up(),
            WorkLeft::Nothing => false,
        }
    }
}

/// What a turn's end reads and changes of the session it ends, whatever
/// runs it.
#[derive(Clone, Copy)]
pub(super) struct Marked<'a> {
    /// The session's file, once it is saved.
    file: Option<&'a StoredSession>,
    /// Where the session's turns mark their reports, when it reports to its
    /// starter.
    report: Option<&'a StarterReport>,
    /// The news of the pull requests the session watches, when its tools
    /// hold an inbox.
    pull_requests: Option<&'a PullRequestInbox>,
}

impl<'a> Marked<'a> {
    pub(super) fn of(engine: &'a Engine) -> Self {
        match engine {
            Engine::Rho(runtime) => Self {
                file: runtime.saved_file(),
                report: runtime.starter_report(),
                pull_requests: runtime.tools().pull_requests(),
            },
            Engine::Acp(turns) => Self {
                file: Some(turns.file()),
                report: turns.served().and_then(ServedTools::report),
                pull_requests: turns
                    .served()
                    .and_then(|served| served.set().pull_requests()),
            },
        }
    }
}

/// Who sent a prompt, which decides whether its turn's end marks the
/// session (see [`turn_ended`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Sender {
    /// A prompt with no grant that limits it: the person's, through a
    /// client, or an outside agent's, whose marks are alike. Who is behind
    /// the turn is [`rho_protocol::PromptedBy`]'s to say.
    Person,
    /// Another session's agent through session control, as a lead's
    /// `sessions` tool does: a prompt whose grant limits it (see `grant`).
    SessionControl,
}

/// What started a turn, which decides whether its end marks the session
/// (see [`turn_ended`]). Each `done_since` is the session's `updated_at`
/// (unix seconds) as the turn began: a done mark at or after it read as
/// finished then, or came since.
#[derive(Clone, Copy, Debug)]
pub(super) enum TurnOrigin {
    /// The daemon, to tell the agent what waited for it. `done_since` is
    /// read only for a session that reports to its starter, the one a turn
    /// of the daemon's can keep finished; `None` for any other.
    Daemon { done_since: Option<u64> },
    /// A [`Sender::Person`] prompt sent at `at`, in unix milliseconds.
    Person { at: u64 },
    /// A prompt sent through session control.
    SessionControl { done_since: u64 },
}

impl TurnOrigin {
    /// The origin of the turn of a prompt `sender` sent at `at` (unix
    /// milliseconds), as it begins on the session `marked`, before the
    /// prompt saves anything.
    pub(super) fn prompt(
        session: &LoadedSession,
        marked: Marked<'_>,
        sender: Sender,
        at: u64,
    ) -> Self {
        match sender {
            Sender::Person => Self::Person { at },
            Sender::SessionControl => Self::SessionControl {
                done_since: done_since(session, marked, at),
            },
        }
    }

    /// The origin of a turn the daemon starts on the session `marked` at
    /// `at` (unix milliseconds), as it begins.
    pub(super) fn daemon(session: &LoadedSession, marked: Marked<'_>, at: u64) -> Self {
        Self::Daemon {
            done_since: marked.report.map(|_| done_since(session, marked, at)),
        }
    }

    /// How the end of this turn marks the session again, given when rho
    /// found the merge the turn `told` the agent of, if it told one (unix
    /// milliseconds), and, for a session that reports to its starter, what
    /// the turn `said` to it; `None` for not at all. See [`turn_ended`].
    fn remark(self, told: Option<u64>, said: Option<Said>) -> Option<Remark> {
        // What a reporting session tells its starter decides first.
        match said {
            Some(Said::Done { at }) => return Some(Remark::ReportedDone { at }),
            Some(Said::Other) => return Some(Remark::Reopened),
            Some(Said::Nothing) | None => {}
        }
        let after_merge = |merged_at: u64| Remark::AfterMerge {
            merged_at: merged_at / 1000,
        };
        match (self, told) {
            // The merge came while the prompt's turn ran.
            (Self::Person { at }, Some(merged_at)) if at <= merged_at => {
                Some(after_merge(merged_at))
            }
            (Self::Person { .. }, _) | (Self::Daemon { done_since: None }, None) => None,
            (Self::Daemon { .. } | Self::SessionControl { .. }, Some(merged_at)) => {
                Some(after_merge(merged_at))
            }
            // Not the person turning to the session: a reporting session's
            // silent turn, or a session-control prompt's.
            (
                Self::Daemon {
                    done_since: Some(done_since),
                },
                None,
            )
            | (Self::SessionControl { done_since }, None) => Some(Remark::StillDone { done_since }),
        }
    }
}

/// The `updated_at` of `session`, `marked`, as a turn begins, before it saves
/// anything; when it cannot be read, which is logged, `at` (unix
/// milliseconds), so only a mark made since counts.
fn done_since(session: &LoadedSession, marked: Marked<'_>, at: u64) -> u64 {
    let updated_at = marked
        .file
        .map_or(Ok(None), StoredSession::listed_updated_at);
    let updated_at = updated_at.unwrap_or_else(|error| {
        tracing::warn!(
            session = %session.id,
            error = format!("{error:#}"),
            "could not read when a session was last active as its turn began"
        );
        None
    });
    updated_at.unwrap_or(at / 1000)
}

/// How a turn ended, as its end is about to be told.
pub(super) struct TurnClose<'a> {
    pub(super) end: &'a TurnEnd,
    pub(super) outcome: Option<&'a wire::TurnOutcome>,
    /// Whether the turn began: one that ends before it did saved nothing,
    /// and only its prompt's answer tells its end (see `DaemonView`).
    pub(super) began: bool,
}

/// What a turn of a session that reports to its starter told it as it
/// ended (see `peer_wake`), which the session's mark follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Said {
    /// It reported its work done, as its turn ended at `at` (unix seconds).
    Done { at: u64 },
    /// Nothing of the session's: it answered without a report, ended before
    /// it began, or the daemon's stop cut it short.
    Nothing,
    /// Anything else: another kind of report, one left blank, or an end it
    /// could not report from, as a failure or a content filter's stop, which
    /// leaves its starter to decide.
    Other,
}

impl Said {
    /// What a turn that ended as `close` says, `report` the last it made,
    /// told the session's starter, at `at` (unix seconds).
    fn of(close: &TurnClose<'_>, report: Option<ReportKind>, at: u64) -> Self {
        if !close.began {
            return Self::Nothing;
        }
        match super::peer_wake::turn_end(close.end, close.outcome, report) {
            PeerTurnEnd::Answered { report, stop, .. } => match report {
                Some(ReportKind::Done) => Self::Done { at },
                None if stop == wire::AnswerStop::Refusal => Self::Other,
                None => Self::Nothing,
                Some(ReportKind::NeedsDecision | ReportKind::Blocked) => Self::Other,
            },
            PeerTurnEnd::Interrupted => Self::Nothing,
            PeerTurnEnd::StepLimit { .. }
            | PeerTurnEnd::Failed { .. }
            | PeerTurnEnd::Cancelled
            | PeerTurnEnd::TimedOut { .. } => Self::Other,
        }
    }
}

/// Call as `session`'s turn, which `origin` started, ended as
/// `close` says, after its last save and before its end is told. A turn
/// that told the agent a watched pull request merged, and leaves the
/// session with every linked pull request merged, marks it done again, as
/// [`finished`] says: at or after the `updated_at` the turn leaves, so
/// clients read the session as done once the turn is over. Not the turn of
/// a person's prompt sent since rho found the merge, as when the news
/// waited for one: the person turned to the session again, so it stays
/// active.
///
/// A prompt sent through session control is not the person turning to the
/// session again, as a lead telling a child its pull request merged and to
/// clean up is not: its turn keeps a session finished that read finished as
/// it began, or that was marked done while it ran. For such a session
/// alone, as its mark says now, this returns a [`Settle`] to settle once
/// the turn's end is told. Neither marks a session that leaves a job it
/// started still in progress, as one the turn started on hearing of the
/// merge; nothing marks the session once that job ends. A turn that told of
/// the merge while a background task of the session's own runs leaves the
/// marking to the turn that takes the task's result.
///
/// Nothing settles a session of the machine's bot, which lasts.
///
/// A session that reports to its starter settles on what the turn told it
/// first, as the module says: a `done` report returns a [`Settle`], and
/// anything else told clears a done mark now.
pub(super) fn turn_ended(
    session: &LoadedSession,
    marked: Marked<'_>,
    origin: TurnOrigin,
    close: &TurnClose<'_>,
) -> Option<Settle> {
    if session.bot.is_some() {
        return None;
    }
    // What this turn cut short as it started. A person's prompt drops it,
    // and any other turn that settles nothing itself takes it over, unless
    // it leaves work of the session's in progress.
    let unsettled = cut_short(session);
    if !close.began && unsettled.is_some() {
        return unsettled;
    }
    let unsettled = unsettled.filter(|_| {
        !session.jobs.session_started_in_progress(&session.id) && !working_elsewhere(&session.id)
    });
    let told = marked
        .pull_requests
        .and_then(PullRequestInbox::take_merge_told);
    let said = marked.report.map(|report| match close.outcome {
        // Its starter is told that the report it called for is missing.
        Some(wire::TurnOutcome::Answered { text, .. })
            if report.is_writing() && text.trim().is_empty() =>
        {
            Said::Other
        }
        _ => Said::of(close, report.last(), unix_ms() / 1000),
    });
    let over = match said {
        Some(_) => WorkOver::Reported,
        None => WorkOver::Merged,
    };
    let Some(remark) = origin.remark(told, said) else {
        return match origin {
            TurnOrigin::Person { .. } => None,
            TurnOrigin::Daemon { .. } | TurnOrigin::SessionControl { .. } => unsettled,
        };
    };
    match remark {
        remark @ Remark::Reopened => {
            remark_saved(session, marked, remark);
            None
        }
        // The session's own word that its work is over.
        Remark::ReportedDone { at } => Some(Settle::ReportedDone { at }),
        _ if session.jobs.session_started_in_progress(&session.id)
            || working_elsewhere(&session.id) =>
        {
            None
        }
        remark @ Remark::AfterMerge { .. } => {
            match (marked.pull_requests, told) {
                (Some(inbox), Some(merged_at)) if session.waits_for_own_work() => {
                    inbox.hold_merge(merged_at);
                }
                _ => remark_saved(session, marked, remark),
            }
            None
        }
        Remark::StillDone { done_since } => {
            let mark = marked.file.map_or(Ok(None), StoredSession::listed_mark);
            let mark = mark.unwrap_or_else(|error| {
                tracing::warn!(
                    session = %session.id,
                    error = format!("{error:#}"),
                    "could not read a session's mark as its turn ended"
                );
                None
            });
            match mark {
                Some(SessionMark::Done { at }) if at >= done_since => {
                    Some(Settle::StillDone { done_since, over })
                }
                _ => unsettled,
            }
        }
    }
}

/// Takes what `session`'s current turn cut short as it started: the end of
/// the turn before, not settled yet.
pub(super) fn cut_short(session: &LoadedSession) -> Option<Settle> {
    session.turn().settling.take().map(|cut| cut.settle)
}

/// A turn's end that leaves the session done while its work is over, which
/// [`Settling::run`] marks once that end is told.
#[derive(Clone, Copy)]
pub(super) enum Settle {
    /// [`Remark::StillDone`], while its work is over as `over` says.
    StillDone { done_since: u64, over: WorkOver },
    /// [`Remark::ReportedDone`], while no linked pull request is left
    /// unmerged ([`WorkOver::Reported`]).
    ReportedDone { at: u64 },
}

/// What says a session's work is over as a turn's end settles it.
#[derive(Clone, Copy, Debug)]
pub(super) enum WorkOver {
    /// Its linked pull requests: they all merged, and one has.
    Merged,
    /// Its own report to its starter that it is done: none of its linked
    /// pull requests, if it has any, is left unmerged.
    Reported,
}

impl Settle {
    /// Begins settling a turn's end on `session`. Call before that end is
    /// told, which lets the next turn start and end this.
    pub(super) fn begin(self, session: &LoadedSession) -> Settling {
        let settling = Settling {
            settle: self,
            ended: CancellationToken::new(),
        };
        session.turn().settling = Some(settling.clone());
        settling
    }
}

/// A [`Settle`] under way, which keeps the session loaded. One in the turn
/// slot that has `ended` was cut short by the turn that started since.
#[derive(Clone)]
pub(super) struct Settling {
    settle: Settle,
    pub(super) ended: CancellationToken,
}

impl Settling {
    /// Marks `session` as [`Settle`] says while its work is still over
    /// ([`work_over`]): a lead that gives a finished worker new work that
    /// opens a pull request leaves it active until that one merges. Call
    /// without the runtime's lock, since the lookup that takes waits for the
    /// forge. The session's next turn ends it, so no prompt sent meanwhile
    /// is marked done, and so do its unload and the daemon's stop.
    pub(super) async fn run(
        self,
        session: &LoadedSession,
        pull_requests: &AtTurnEnd,
        stopping: &CancellationToken,
    ) {
        let (remark, over) = match self.settle {
            Settle::StillDone { done_since, over } => (Remark::StillDone { done_since }, over),
            Settle::ReportedDone { at } => (Remark::ReportedDone { at }, WorkOver::Reported),
        };
        let marking = async {
            if !work_over(session, pull_requests, over).await {
                return;
            }
            let engine = session.engine.lock().await;
            // Held until the mark is saved: a turn starts under it, so none
            // starts between the look and the mark.
            let _turn = session.turn();
            if let (false, Some(engine)) = (self.ended.is_cancelled(), &*engine) {
                remark_saved(session, Marked::of(engine), remark);
            }
        };
        tokio::select! {
            biased;
            () = self.ended.cancelled() => {}
            () = stopping.cancelled() => {}
            () = marking => {}
        }
        let mut turn = session.turn();
        // One cut short stays for the end of the turn that did it.
        if !self.ended.is_cancelled() {
            turn.settling = None;
            self.ended.cancel();
        }
    }
}

impl TurnSlot {
    /// Whether the last turn's end is still being settled.
    pub(super) fn is_settling(&self) -> bool {
        (self.settling.as_ref()).is_some_and(|settling| !settling.ended.is_cancelled())
    }

    /// Cuts the settling of the last turn's end short, if it is under way.
    pub(super) fn end_settling(&self) {
        if let Some(settling) = &self.settling {
            settling.ended.cancel();
        }
    }
}

/// Marks the saved session again as `remark` says, telling its clients.
fn remark_saved(session: &LoadedSession, marked: Marked<'_>, remark: Remark) {
    let changed = marked
        .file
        .map(|file| file.change_mark(|mark, now| remark.mark(mark, now)))
        .transpose();
    match changed {
        Ok(Some(change)) => tell_mark(session, change),
        // It keeps no file.
        Ok(None) => {}
        Err(error) => tracing::warn!(
            session = %session.id,
            error = format!("{error:#}"),
            "could not mark a session again as its turn ended"
        ),
    }
}

/// Whether `session`'s work is over as `over` says, by its linked pull
/// requests as the daemon's `pull_requests` keep them as a turn ends:
/// first, for a session in a worktree of its own, or a folder of them, a
/// lookup of its branch now links a pull request the turn opened there, as a
/// worker's `gh pr create` does, which no client may have listed it for. Read
/// from the service, not the session's tools: a session a lead opens through
/// session control has no inbox there, as its client asked for no idle wake.
/// When not every branch could be read, or the forge didn't answer for one, a
/// pull request may be missing, so the work is not known to be over.
async fn work_over(session: &LoadedSession, pull_requests: &AtTurnEnd, over: WorkOver) -> bool {
    let service = &pull_requests.service;
    let inbox = service.inbox(&session.id, &session.workspace);
    let own = session
        .jobs
        .session_worktrees(std::slice::from_ref(&session.id))
        .pop()
        .flatten();
    let worktree = worktree_of(&session.workspace, own.as_ref());
    if let Worktree::Own { .. } = worktree {
        let (forges, workspace) = (service.forges(), &session.workspace);
        let found = pull_requests.folder_repos.look(forges, workspace).await;
        let looked = found.checkout(forges, workspace, worktree).await;
        let left_out = matches!(looked.checkout, Checkout::Repos { left_out: 1.., .. });
        let now = unix_ms();
        let answered = inbox.look_up_own_branches(looked.checkout, now).await;
        if looked.cut_short.is_some() || left_out || !answered {
            tracing::info!(session = %session.id, "left a session's mark as its turn ended: not every branch it is on could be read");
            return false;
        }
    }
    match over {
        WorkOver::Merged => inbox.all_merged(),
        WorkOver::Reported => inbox.none_unmerged(),
    }
}

/// How [`turn_ended`] marks the session again; every time is unix seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Remark {
    /// The turn told of a merge rho found at `merged_at`: [`finished`].
    AfterMerge { merged_at: u64 },
    /// The turn of a session-control prompt, as [`TurnOrigin::SessionControl`]
    /// says, or one that told the starter of a reporting session nothing,
    /// unless the person prompted it, that left the session's work over: a
    /// session still marked done at or after `done_since`, which read as
    /// finished as the turn began or was marked done since, as when rho
    /// found its merge while the turn ran, is done as of the turn's end.
    /// Any other mark stands, a pin or a restore the person made while the
    /// turn ran included.
    StillDone { done_since: u64 },
    /// The turn reported the session's work done as it ended at `at`:
    /// [`finished`].
    ReportedDone { at: u64 },
    /// The turn told the starter of a reporting session something else,
    /// which it decides on: a session marked done is active again. Any
    /// other mark stands.
    Reopened,
}

impl Remark {
    /// The mark a session with `mark` gets at `now`.
    fn mark(self, mark: Option<SessionMark>, now: u64) -> Option<SessionMark> {
        match (self, mark) {
            (Self::AfterMerge { merged_at: at } | Self::ReportedDone { at }, _) => {
                finished(mark, at, now)
            }
            (Self::StillDone { done_since }, Some(SessionMark::Done { at }))
                if at >= done_since =>
            {
                Some(SessionMark::Done { at: now })
            }
            (Self::StillDone { .. }, _) => mark,
            (Self::Reopened, Some(SessionMark::Done { .. })) => None,
            (Self::Reopened, _) => mark,
        }
    }
}

/// The mark of a session whose work rho found over at `finished_at`, as
/// its last unmerged pull request merged or it reported done, as of `now`,
/// both unix seconds, given the `mark` it has: done as of `now`, unless the
/// person set it apart. A pinned session stays pinned, and a snoozed one
/// snoozed until its snooze ends. One the person put back on the active
/// list since stays there, so the second marking, at the end of the turn
/// that tells the agent of a merge, does not undo a restore made while
/// that turn ran.
fn finished(mark: Option<SessionMark>, finished_at: u64, now: u64) -> Option<SessionMark> {
    match mark {
        Some(SessionMark::Pinned { .. }) => mark,
        Some(SessionMark::Snoozed { until }) if until > now => mark,
        Some(SessionMark::Kept { at }) if at >= finished_at => mark,
        None
        | Some(SessionMark::Done { .. } | SessionMark::Snoozed { .. } | SessionMark::Kept { .. }) => {
            Some(SessionMark::Done { at: now })
        }
    }
}

/// Tells `session`'s attached clients the mark `change` left, if it
/// changed it.
fn tell_mark(session: &LoadedSession, change: MarkChange) {
    if change.before != change.after {
        session.feed.publish([wire::SessionEvent::MarkChanged {
            mark: change.after.map(mark_to_wire),
        }]);
    }
}

/// The mark `rho/session/mark` asks for, which the store stamps.
fn new_mark(mark: wire::NewSessionMark) -> Result<NewMark, RpcError> {
    match mark {
        wire::NewSessionMark::Done => Ok(NewMark::Done),
        wire::NewSessionMark::Snoozed { until } => Ok(NewMark::Snoozed { until }),
        wire::NewSessionMark::Pinned => Ok(NewMark::Pinned),
        wire::NewSessionMark::Kept => Ok(NewMark::Kept),
        // Unreachable: this build's protocol crate decoded it, so it knows
        // every kind; the enum is non-exhaustive for clients.
        _ => Err(RpcError::new(
            ErrorCode::InvalidParams,
            "this daemon does not know that kind of mark",
        )),
    }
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
