//! The state of each of the daemon's sessions, read off the jobs of its
//! turns, and which of them call the person: the one place that decides it,
//! for the count above the message box, notifications and the window title.
//!
//! Pure: `daemon_requests/calling_sessions.rs` reads the calls again on
//! each change of the followed jobs and sends them on only when they differ,
//! and `session_calls.rs` says what to do about them.

use std::collections::HashMap;

use rho_protocol::{Ask, InputRequest, JobKind, JobState, JobSummary, PromptedBy, SessionId};

use super::{daemon_job, UserWait};

/// What a session is doing, most urgent first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum SessionState {
    /// It waits for an answer only a person can give.
    NeedsYou,
    /// Its last turn failed or timed out, and nobody saw the session since.
    Failed,
    /// Its last turn finished, and nobody saw the session since.
    Done,
    Working,
    Queued,
    /// At rest until its pull request has news. The jobs do not say so: the
    /// sessions list adds it.
    Watching,
    /// At rest, with nothing new to say.
    None,
}

/// The state of the session whose turns `job` runs.
pub(super) fn state_of(job: &JobSummary) -> SessionState {
    if job.waits_on_person() {
        return SessionState::NeedsYou;
    }
    let unseen = job.seen.ended_unseen();
    match job.state {
        JobState::Running | JobState::WaitingForInput => SessionState::Working,
        JobState::Queued => SessionState::Queued,
        JobState::Failed | JobState::TimedOut if unseen => SessionState::Failed,
        JobState::Completed if unseen => SessionState::Done,
        // A cancelled turn was stopped by someone who knows.
        JobState::Idle
        | JobState::Completed
        | JobState::Failed
        | JobState::Cancelled
        | JobState::TimedOut
        | JobState::Interrupted
        | JobState::Unknown => SessionState::None,
        // `JobState` is non-exhaustive.
        _ => SessionState::None,
    }
}

/// Whether another session, here or on a linked machine, or an agent there
/// started the session of `job`. Its starter reads how its turns end, so
/// only its asks call the person.
pub(super) fn is_child(job: &JobSummary) -> bool {
    job.parent.is_some() || job.parent_address.is_some() || job.started_by_machine.is_some()
}

/// The newest job of each session among `jobs`, oldest first as the daemon
/// lists them: the one that says the session's state.
pub(super) fn newest_jobs(jobs: &[JobSummary]) -> impl Iterator<Item = (&SessionId, &JobSummary)> {
    let of_session = |job: &JobSummary| job.kind == JobKind::Session;
    let mut newest = HashMap::new();
    for (at, job) in jobs.iter().enumerate().filter(|(_, job)| of_session(job)) {
        newest.insert(job.session.as_ref(), at);
    }
    jobs.iter().enumerate().filter_map(move |(at, job)| {
        let session = job.session.as_ref()?;
        (of_session(job) && newest.get(&Some(session)) == Some(&at)).then_some((session, job))
    })
}

/// A session that calls the person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Calling {
    pub(super) session: SessionId,
    /// Its title, or the folder it works in until it has one.
    pub(super) name: String,
    pub(super) call: Call,
}

/// Why a session calls, and what tells one call from the next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Call {
    NeedsYou {
        /// The open requests that are the person's, by id. A question
        /// another session held joins them with an older id than theirs.
        requests: Vec<u64>,
        /// What the newest of them waits for.
        wait: UserWait,
    },
    Failed {
        ended_at_ms: u64,
    },
    Done {
        ended_at_ms: u64,
        /// Whether a person waits on the turn, or its daemon does not say.
        for_person: bool,
    },
}

/// The sessions among `jobs` that call the person, who has `open` open: how
/// its turns end is theirs to hear, though it be a child. A session that is not
/// loaded and whose turn ended calls only while `saved` says its files are
/// there: the daemon keeps the job of a deleted session.
pub(super) fn calling(
    jobs: &[JobSummary],
    open: Option<&SessionId>,
    mut saved: impl FnMut(&SessionId) -> bool,
) -> Vec<Calling> {
    newest_jobs(jobs)
        .filter_map(|(session, job)| {
            let call = call_of(job)?;
            let ended = !matches!(call, Call::NeedsYou { .. });
            if ended && is_child(job) && open != Some(session) {
                return None;
            }
            if ended && job.live.is_none() && !saved(session) {
                return None;
            }
            Some(Calling {
                session: session.clone(),
                name: daemon_job::titled(job)
                    .unwrap_or_else(|| crate::paths::dir_name(job.project())),
                call,
            })
        })
        .collect()
}

fn call_of(job: &JobSummary) -> Option<Call> {
    let ended_at_ms = job.seen.turn_ended_at_ms;
    match state_of(job) {
        SessionState::NeedsYou => {
            let open: Vec<_> = job
                .live
                .iter()
                .flat_map(|live| &live.inputs)
                .filter(|input| input.for_person())
                .collect();
            Some(Call::NeedsYou {
                requests: open.iter().map(|input| input.id.0).collect(),
                wait: open
                    .last()
                    .map_or(UserWait::Questionnaire, |input| wait_of(input)),
            })
        }
        SessionState::Failed => Some(Call::Failed {
            ended_at_ms: ended_at_ms?,
        }),
        SessionState::Done => Some(Call::Done {
            ended_at_ms: ended_at_ms?,
            for_person: match job.prompted_by {
                Some(PromptedBy::Agent | PromptedBy::Rho) => false,
                // `PromptedBy` is non-exhaustive; one not known says nothing.
                Some(_) | None => true,
            },
        }),
        SessionState::Working
        | SessionState::Queued
        | SessionState::Watching
        | SessionState::None => None,
    }
}

fn wait_of(input: &InputRequest) -> UserWait {
    match input.ask {
        Ask::Approval(_) | Ask::PlanApproval(_) => UserWait::Approval,
        Ask::Secret(_) | Ask::SessionSecret(_) => UserWait::Secret,
        Ask::Question(_) | Ask::Unknown => UserWait::Questionnaire,
        // `Ask` is non-exhaustive.
        _ => UserWait::Questionnaire,
    }
}

#[cfg(test)]
#[path = "session_states_tests.rs"]
mod tests;
