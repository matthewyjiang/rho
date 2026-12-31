//! How this daemon's sessions and a linked machine's tell each other how
//! the turns each started in the other's ended (`docs/mesh.md`), through
//! the daemon's reach into its links (`mesh::reach`).
//!
//! Sending: a turn here that another machine's session started or
//! prompted owes it the notice of its end, which the turn's job keeps, as
//! for a starter here (see `peer_wake`). As the turn ends, and as the daemon
//! starts, for a turn a restart interrupted, the daemon hands each such
//! notice to that machine's outbox, and the job stops keeping it
//! ([`LoadedSession::hand_over_remote`], [`Sessions::hand_over_remote`]).
//! So does each report a session made to another machine's session, ahead of
//! the end of the turn that made it, and the word a session that reports to another machine's session
//! owes it once it stopped without a report, and a question it asks that
//! that session may answer ([`LoadedSession::tell_remote_questions`]).
//!
//! Receiving: the notices another machine sends are kept on disk before it
//! hears they were (`mesh::received`), and each goes into the inbox of the
//! session it is for, as a notice from this machine does, if that session
//! is loaded to hear, else as it loads ([`Sessions::tell_kept_for`]). It
//! goes from disk once a turn took it. Each also updates the remote child
//! it is of, as last heard of.
//!
//! Unlinking: when this machine and another are unlinked, on either side,
//! each session here that started a session there still at work, or awaits
//! a turn there, is told once that nothing more will be heard of it, and
//! the remote children there are marked detached ([`Sessions::machine_gone`]).

use std::{collections::BTreeMap, sync::Arc};

use rho_protocol::{
    self as wire, DaemonIdentity, ErrorCode, JobState, MeshNotice, MeshNoticeEvent, MeshReport,
    RpcError, SessionAddress,
};

use super::{
    super::jobs::{Delivered, JobId, JobRegistry, StoppedWord, UntoldEnd, UntoldReport, Word},
    LoadedSession, Sessions,
};
use crate::app::mesh::{
    children::{ChildStarter, Heard},
    outbox::{Outbox, Owed},
    reach::MeshReach,
    received::{Kept, Told},
};
use rho_sessions::app::session_address::Addressed;
use rho_sessions::app::{
    peer_sessions::{
        FromMachine, PeerEvent, PeerInbox, PeerNotice, PeerTurnEnd, Receipt, Stop, Unlinker,
    },
    starter_report::ReportKind,
};

impl LoadedSession {
    /// Hands what the session's job owes other machines' sessions to their
    /// outboxes: each report it made, the end of its last turn, to the
    /// session that started or prompted it, and the stop of a session that
    /// reports to one and stopped without its report. Call once the job
    /// recorded the end or the stop.
    pub(super) fn hand_over_remote(&self) {
        let Some(reach) = MeshReach::get() else {
            return;
        };
        if let Some(starter) = self.peer_wake.reports_to() {
            let reports = self.jobs.untold_reports(&self.job, starter);
            hand_over_reports(&self.jobs, &reach.outbox, reports);
        }
        let ends = self.jobs.remote_ends(&self.job);
        hand_over_ends(
            &self.jobs,
            &reach.outbox,
            ends,
            /*stops*/ BTreeMap::new(),
        );
        let Some(owed) = self.jobs.word_of(&self.job) else {
            return;
        };
        let (Some(to), Word::Stopped { .. }) = (owed.starter.clone().into_remote(), &owed.word)
        else {
            return;
        };
        if let Some(stopped) = self.jobs.stop_word(&self.job, &owed.starter) {
            hand_over_stop(&self.jobs, &reach.outbox, &to, stopped);
        }
    }

    /// Tells the session of another machine's that started this one's turn
    /// under way, if it may answer them, of the questions `asked`, each a
    /// request and what it asks: one that did not start this session may
    /// not. Clients still show each as the person's, as a request names its
    /// holder only by a session of this machine.
    pub(super) fn tell_remote_questions(&self, asked: &[(wire::InputRequestId, String)]) {
        if asked.is_empty() {
            return;
        }
        let Some(reach) = MeshReach::get() else {
            return;
        };
        let Some(starter) = self.jobs.starter_of(&self.job) else {
            return;
        };
        let Addressed::There(to) = &starter else {
            return;
        };
        if self.jobs.may_answer_from(&self.job, &starter).is_err() {
            return;
        }
        let about = wire::SessionId::new(self.id.as_str());
        for (request, ask) in asked {
            let owed = Owed {
                key: format!("ask/{about}/{request}"),
                to: to.session.clone(),
                about: about.clone(),
                name: self.feed.name(),
                event: MeshNoticeEvent::WaitingForInput {
                    request: *request,
                    ask: ask.clone(),
                },
            };
            // Nothing else keeps a question: one the outbox refuses is
            // dropped, which it logs.
            reach.outbox.append(&to.machine, owed, || {});
        }
    }
}

impl Sessions {
    /// Hands every notice the jobs owe other machines' sessions to their
    /// outboxes, as the daemon starts: the reports it could not hand over
    /// before it ended; the ends of turns a restart
    /// interrupted, or that ended before the daemon could hand them over,
    /// but those that will continue and tell of their own end; and the stop
    /// of each session that reports to one, which the daemon's end stopped,
    /// as for a starter here that loads (see `peer_wake`).
    pub(in crate::app::daemon_host) fn hand_over_remote(&self) {
        let Some(reach) = MeshReach::get() else {
            return;
        };
        let loaded: Vec<rho_sdk::SessionId> = self.loaded().keys().cloned().collect();
        let continues = |session: &rho_sdk::SessionId| self.goes_on(session);
        let elsewhere = |to: &Addressed| to.local().is_none();
        let reports = self.jobs.all_untold_reports(elsewhere);
        hand_over_reports(&self.jobs, &reach.outbox, reports);
        let ends = self.jobs.all_remote_ends(continues);
        let news_reopens = self.news_reopens();
        let wakes = |session: &rho_sdk::SessionId| {
            loaded.contains(session) || continues(session) || news_reopens(session)
        };
        let stops = remote_stops(&self.jobs, wakes);
        hand_over_ends(&self.jobs, &reach.outbox, ends, stops);
    }

    /// Hands the end of job `job`'s last turn to the outbox of the machine
    /// it is owed on, if any.
    pub(super) fn hand_over_end(&self, job: &JobId) {
        if let Some(reach) = MeshReach::get() {
            let ends = self.jobs.remote_ends(job);
            hand_over_ends(
                &self.jobs,
                &reach.outbox,
                ends,
                /*stops*/ BTreeMap::new(),
            );
        }
    }

    /// Keeps the notices linked machine `machine` sent of its sessions, then
    /// tells each to the session here it is for: how far this machine took
    /// `machine`'s notices.
    pub(in crate::app::daemon_host) fn receive_notices(
        &self,
        machine: &DaemonIdentity,
        notices: Vec<MeshNotice>,
    ) -> Result<u64, RpcError> {
        let reach = MeshReach::get().ok_or_else(|| {
            RpcError::new(
                ErrorCode::InternalError,
                "this daemon keeps no links to take notices on",
            )
        })?;
        let (through, kept) = reach.received.take(machine, notices).map_err(|error| {
            RpcError::new(
                ErrorCode::InternalError,
                format!("could not keep {}'s notices: {error:#}", machine.name),
            )
        })?;
        for kept in kept {
            if let Told::Event { event } = &kept.told {
                let address = SessionAddress::new(machine.id.clone(), kept.about.clone());
                let heard = Heard {
                    machine: Some(machine.name.clone()),
                    title: kept.name.clone(),
                    state: heard_state(event),
                };
                reach.children.heard(&address, heard);
            }
            self.tell_kept(reach, kept);
        }
        Ok(through)
    }

    /// Tells `starter`, a session just loaded, each notice of another
    /// machine's sessions kept for it. Call where it is told of the turns
    /// of this machine's it started (see `peer_wake`).
    pub(super) fn tell_kept_for(&self, starter: &LoadedSession, inbox: &PeerInbox) {
        let Some(reach) = MeshReach::get() else {
            return;
        };
        let to = wire::SessionId::new(starter.id.as_str());
        for kept in reach.received.kept_for(&to) {
            tell_kept_into(reach, inbox, kept);
        }
    }

    /// Linked machine `machine` is gone, as `by` unlinked the two: the
    /// highest of its notices taken here is forgotten, each remote child
    /// there is marked detached, and each session here that started one
    /// still at work there, or awaits a turn there, is told so once.
    pub(in crate::app::daemon_host) fn machine_gone(&self, machine: &DaemonIdentity, by: Unlinker) {
        let Some(reach) = MeshReach::get() else {
            return;
        };
        reach.received.forget(&machine.id);
        // A holder's children are marked too; with no session here to tell,
        // its outside agent learns it from its next call there.
        let mut told: Vec<(wire::SessionId, SessionAddress, Option<String>)> = reach
            .children
            .detach(&machine.id)
            .into_iter()
            .filter(|child| child.state.is_none_or(|state| !state.ended()))
            .filter_map(|child| match child.starter {
                ChildStarter::Session { parent, .. } => Some((parent, child.address, child.title)),
                ChildStarter::Holder { .. } => None,
            })
            .collect();
        for (starter, address) in reach.expected.of_machine(&machine.id) {
            if !told
                .iter()
                .any(|(told, at, _)| *told == starter && *at == address)
            {
                told.push((starter, address, None));
            }
        }
        if !told.is_empty() {
            tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::remote_notices", machine = %machine.name, daemon = %machine.id, ?by, sessions = told.len(), "telling the sessions here whose sessions on an unlinked machine are heard of no more");
        }
        for (starter, address, name) in told {
            if let Some(kept) = reach
                .received
                .detached(machine, starter, address.session, name, by)
            {
                self.tell_kept(reach, kept);
            }
        }
        // Once each session awaiting one was told, so none settles first.
        reach.expected.machine_gone(&machine.id);
    }

    /// Tells `kept` to the session here it is for, if that session is
    /// loaded to hear; else it is told as the session loads.
    fn tell_kept(&self, reach: &MeshReach, kept: Kept) {
        let Ok(to) = rho_sdk::SessionId::from_string(kept.to.as_str()) else {
            tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::remote_notices", machine = %kept.machine.name, to = %kept.to, "dropped a linked machine's notice for no session this machine could have");
            reach.received.delivered(kept.id);
            return;
        };
        let starter = self.loaded().get(&to).cloned();
        if let Some(inbox) = starter
            .as_ref()
            .and_then(|starter| starter.peer_wake.inbox())
        {
            tell_kept_into(reach, inbox, kept);
        }
    }
}

/// Tells `kept` into `inbox`, the inbox of the session it is for: once a
/// turn takes it, it goes from disk. A notice that ends the turn it is of,
/// or the work, fulfils what that session expected of it.
fn tell_kept_into(reach: &MeshReach, inbox: &PeerInbox, kept: Kept) {
    let Some(notice) = peer_notice(&kept) else {
        tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::remote_notices", machine = %kept.machine.name, "dropped a linked machine's notice of a kind this rho does not know");
        reach.received.delivered(kept.id);
        return;
    };
    let received = reach.received.clone();
    let id = kept.id;
    inbox.tell_from_machine(notice, Receipt::new(move || received.delivered(id)));
    let ends = match &kept.told {
        Told::Event { event } => !matches!(event, MeshNoticeEvent::WaitingForInput { .. }),
        Told::Detached { .. } => true,
    };
    if ends {
        let address = SessionAddress::new(kept.machine.id.clone(), kept.about.clone());
        reach.expected.fulfil(&kept.to, &address);
    }
}

/// Hands each of `reports` that goes to another machine's session to that
/// machine's outbox, letting go of it on its job as it is kept there.
fn hand_over_reports(jobs: &Arc<JobRegistry>, outbox: &Outbox, reports: Vec<UntoldReport>) {
    for untold in reports {
        let Some(to) = untold.starter.into_remote() else {
            continue;
        };
        let delivered = Delivered::Report(untold.report.id.clone());
        let owed = Owed {
            key: format!("report/{}/{}", untold.report.id, to.session),
            to: to.session.clone(),
            about: wire::SessionId::new(untold.session.as_str()),
            name: untold.title,
            event: mesh_event(PeerTurnEnd::reported(untold.report)),
        };
        outbox.append(&to.machine, owed, || {
            jobs.delivered(&untold.job, &delivered);
        });
    }
}

/// Each reporting job owes at most one starter word of its stop.
fn remote_stops(
    jobs: &JobRegistry,
    wakes: impl Fn(&rho_sdk::SessionId) -> bool,
) -> BTreeMap<JobId, (SessionAddress, StoppedWord)> {
    let mut stops = BTreeMap::new();
    for to in jobs.remote_reported_to() {
        let starter = Addressed::There(to.clone());
        for stopped in jobs.stop_words(&starter, &wakes) {
            stops.insert(stopped.job.clone(), (to.clone(), stopped));
        }
    }
    stops
}

/// Hands over the ends, then any stops they didn't already tell.
fn hand_over_ends(
    jobs: &Arc<JobRegistry>,
    outbox: &Outbox,
    ends: Vec<(SessionAddress, UntoldEnd)>,
    mut stops: BTreeMap<JobId, (SessionAddress, StoppedWord)>,
) {
    for (to, end) in ends {
        let mut owed = Owed {
            key: format!("end/{}/{}/{}", end.job, end.turn, to.session),
            to: to.session.clone(),
            about: wire::SessionId::new(end.session.as_str()),
            name: end.title.clone(),
            event: mesh_event(end.peer_end()),
        };
        let starter = Addressed::There(to.clone());
        let delivered = Delivered::End {
            turn: end.turn,
            starter: starter.clone(),
        };
        // Losing the daemon mid-turn can leave both the end and a reporting
        // child's stop. Tell one: the stop where it names a question the child
        // still waits on, as for a starter here (`Sessions::tell_untold`).
        // Keep the end key until both receipts are durable so a restart
        // between them retries the same outbox entry.
        let also_stopped = matches!(owed.event, MeshNoticeEvent::Interrupted)
            && stops.get(&end.job).is_some_and(|(starter, stopped)| {
                *starter == to && matches!(stopped.stop, Stop::Interrupted | Stop::Asking { .. })
            });
        if also_stopped {
            let stopped = stops.remove(&end.job).map(|(_, stopped)| stopped.stop);
            if let Some(Stop::Asking { ask }) = stopped {
                owed.event = MeshNoticeEvent::StoppedAsking { ask };
            }
        }
        outbox.append(&to.machine, owed, || {
            if also_stopped {
                jobs.delivered(&end.job, &Delivered::Stopped { starter });
            }
            jobs.delivered(&end.job, &delivered);
        });
    }
    for (to, stopped) in stops.into_values() {
        hand_over_stop(jobs, outbox, &to, stopped);
    }
}

/// Hands `stopped`, a session that reports to `to`, of another machine's,
/// and stopped without its report, to that machine's outbox, letting go of
/// it on its job as it is kept there.
fn hand_over_stop(
    jobs: &Arc<JobRegistry>,
    outbox: &Outbox,
    to: &SessionAddress,
    stopped: StoppedWord,
) {
    let event = match stopped.stop {
        Stop::Unreported { answer } => MeshNoticeEvent::Unreported { answer },
        // An older machine knows no other word for the second.
        Stop::Interrupted | Stop::Held => MeshNoticeEvent::Interrupted,
        Stop::Asking { ask } => MeshNoticeEvent::StoppedAsking { ask },
    };
    let owed = Owed {
        key: format!("stop/{}/{}", stopped.job, to.session),
        to: to.session.clone(),
        about: wire::SessionId::new(stopped.session.as_str()),
        name: stopped.title,
        event,
    };
    let delivered = Delivered::Stopped {
        starter: Addressed::There(to.clone()),
    };
    outbox.append(&to.machine, owed, || {
        jobs.delivered(&stopped.job, &delivered);
    });
}

/// How a turn's end reads to another machine.
fn mesh_event(end: PeerTurnEnd) -> MeshNoticeEvent {
    match end {
        PeerTurnEnd::Answered {
            answer,
            stop,
            report,
        } => MeshNoticeEvent::Answered {
            answer,
            stop,
            report: report.map(|kind| match kind {
                ReportKind::Done => MeshReport::Done,
                ReportKind::NeedsDecision => MeshReport::NeedsDecision,
                ReportKind::Blocked => MeshReport::Blocked,
            }),
        },
        PeerTurnEnd::StepLimit { reply } => MeshNoticeEvent::StepLimit { reply },
        PeerTurnEnd::Failed { error } => MeshNoticeEvent::Failed { error },
        PeerTurnEnd::Cancelled => MeshNoticeEvent::Cancelled,
        PeerTurnEnd::TimedOut { timeout_ms } => MeshNoticeEvent::TimedOut { timeout_ms },
        PeerTurnEnd::Interrupted => MeshNoticeEvent::Interrupted,
    }
}

/// The notice `kept` tells, as an inbox holds it; `None` for a kind this
/// rho does not know.
fn peer_notice(kept: &Kept) -> Option<PeerNotice> {
    let event = match &kept.told {
        Told::Event { event } => peer_event(event)?,
        Told::Detached { by } => PeerEvent::Detached { by: *by },
    };
    Some(PeerNotice {
        session: Addressed::There(SessionAddress::new(
            kept.machine.id.clone(),
            kept.about.clone(),
        )),
        from: Some(FromMachine {
            name: kept.machine.name.clone(),
            kept: kept.id,
        }),
        name: kept.name.clone(),
        event,
    })
}

/// What another machine's notice tells, as this machine's notices do.
fn peer_event(event: &MeshNoticeEvent) -> Option<PeerEvent> {
    let ended = |end| Some(PeerEvent::TurnEnded(end));
    match event.clone() {
        MeshNoticeEvent::Answered {
            answer,
            stop,
            report,
        } => ended(PeerTurnEnd::Answered {
            answer,
            stop,
            report: report.and_then(|report| match report {
                MeshReport::Done => Some(ReportKind::Done),
                MeshReport::NeedsDecision => Some(ReportKind::NeedsDecision),
                MeshReport::Blocked => Some(ReportKind::Blocked),
                // A kind a newer rho adds reads as no report.
                _ => None,
            }),
        }),
        MeshNoticeEvent::StepLimit { reply } => ended(PeerTurnEnd::StepLimit { reply }),
        MeshNoticeEvent::Failed { error } => ended(PeerTurnEnd::Failed { error }),
        MeshNoticeEvent::Cancelled => ended(PeerTurnEnd::Cancelled),
        MeshNoticeEvent::TimedOut { timeout_ms } => ended(PeerTurnEnd::TimedOut { timeout_ms }),
        MeshNoticeEvent::Interrupted => ended(PeerTurnEnd::Interrupted),
        MeshNoticeEvent::WaitingForInput { request, ask } => Some(PeerEvent::WaitingForInput {
            request,
            ask,
            passed_up: None,
        }),
        MeshNoticeEvent::Unreported { answer } => Some(PeerEvent::Unreported { answer }),
        MeshNoticeEvent::StoppedAsking { ask } => Some(PeerEvent::StoppedAsking { ask }),
        // `Unknown`, or a kind a newer protocol adds (`MeshNoticeEvent` is
        // non-exhaustive).
        _ => None,
    }
}

/// The job state a notice leaves its session in, as last heard.
fn heard_state(event: &MeshNoticeEvent) -> Option<JobState> {
    match event {
        MeshNoticeEvent::Answered { .. }
        | MeshNoticeEvent::StepLimit { .. }
        | MeshNoticeEvent::Unreported { .. } => Some(JobState::Completed),
        MeshNoticeEvent::Failed { .. } => Some(JobState::Failed),
        MeshNoticeEvent::Cancelled => Some(JobState::Cancelled),
        MeshNoticeEvent::TimedOut { .. } => Some(JobState::TimedOut),
        MeshNoticeEvent::Interrupted | MeshNoticeEvent::StoppedAsking { .. } => {
            Some(JobState::Interrupted)
        }
        MeshNoticeEvent::WaitingForInput { .. } => Some(JobState::WaitingForInput),
        _ => None,
    }
}

#[cfg(test)]
#[path = "remote_notices_tests.rs"]
mod tests;
