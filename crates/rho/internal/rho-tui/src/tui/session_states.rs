//! The state of each of the daemon's sessions, read off the jobs of its
//! turns, and which of them call the person: the one place that decides it,
//! for the count above the message box, notifications and the window title.
//! It also says when the bot's private chat is listed, for the sessions list
//! and that count alike: of the bot's sessions only one that needs the person
//! is counted.
//!
//! Pure: `daemon_requests/calling_sessions.rs` reads the calls again on
//! each change of the followed jobs and sends them on only when they differ,
//! and `session_calls.rs` says what to do about them.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use rho_protocol::{Ask, InputRequest, JobKind, JobState, JobSummary, PromptedBy, SessionId};

use super::{daemon_job, UserWait};

/// What a session is doing, most urgent first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum SessionState {
    /// It waits for an answer only a person can give, or something on its
    /// surfaces waits for them.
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

/// The state of the session whose turns `job` runs. `ends_are_news` says
/// whether the person is to hear how they end.
pub(super) fn state_of(job: &JobSummary, ends_are_news: bool) -> SessionState {
    match turn_state(job, ends_are_news) {
        // What waits on its surfaces may be old, and would hide that the
        // session stopped.
        SessionState::Failed => SessionState::Failed,
        _ if job.waiting.is_some() => SessionState::NeedsYou,
        state => state,
    }
}

/// [`state_of`] the session, but for what waits on its surfaces.
fn turn_state(job: &JobSummary, ends_are_news: bool) -> SessionState {
    if job.waits_on_person() {
        return SessionState::NeedsYou;
    }
    let unseen = ends_are_news && job.seen.ended_unseen();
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

/// Whether the sessions list may show a session in `state`: any but the bot's
/// private chat, which `rho bot chat` opens and which is there only while it
/// waits on the person, who has to find it.
pub(super) fn is_listed(is_bot_chat: bool, state: SessionState) -> bool {
    !is_bot_chat || state == SessionState::NeedsYou
}

/// Whether another session, here or on a linked machine, or an agent there
/// started the session of `job`. Its starter reads how its turns end, so
/// only its asks call the person. Nobody else reads how those of a reopened
/// subagent's session end, though it has a parent.
pub(super) fn is_child(job: &JobSummary) -> bool {
    let started =
        job.parent.is_some() || job.parent_address.is_some() || job.started_by_machine.is_some();
    started && !daemon_job::is_reopened_subagent(job)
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
    /// Whether it is in the count above the message box: any but one of the
    /// bot's that doesn't need the person.
    pub(super) counted: bool,
    pub(super) call: Call,
    /// When the newest of what waits on its surfaces began to. It only goes
    /// up, also while nothing waits.
    pub(super) newest_at_ms: Option<u64>,
}

/// The sessions that need the person, by `calls`.
pub(super) fn asking<'a>(calls: impl IntoIterator<Item = &'a Calling>) -> HashSet<SessionId> {
    let needs_you = |calling: &&Calling| matches!(calling.call, Call::NeedsYou { .. });
    let calls = calls.into_iter().filter(needs_you);
    calls.map(|calling| calling.session.clone()).collect()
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
/// its turns end is theirs to hear, though it be a child. How a turn ends
/// that answers others, in a channel of the bot's, is not. A finished turn
/// calls alongside what waits on its session's surfaces.
pub(super) fn calling(
    jobs: &[JobSummary],
    open: Option<&SessionId>,
    is_bot_chat: impl Fn(&SessionId, &Path) -> bool,
) -> Vec<Calling> {
    newest_jobs(jobs)
        .flat_map(|(session, job)| {
            let ends_are_news = open == Some(session) || !is_child(job);
            let finished =
                job.waiting.is_some() && turn_state(job, ends_are_news) == SessionState::Done;
            [
                Some(state_of(job, ends_are_news)),
                finished.then_some(SessionState::Done),
            ]
            .into_iter()
            .flatten()
            .map(move |state| (session, job, state))
        })
        .filter_map(|(session, job, state)| {
            let call = call_of(job, state)?;
            let ended = !matches!(call, Call::NeedsYou { .. });
            let in_channel = job.bot_channel.is_some();
            if ended && in_channel && job.prompted_by != Some(PromptedBy::Person) {
                return None;
            }
            // So whatever is counted is listed.
            let is_bots = in_channel || is_bot_chat(session, &job.workspace);
            Some(Calling {
                session: session.clone(),
                name: daemon_job::titled(job)
                    .unwrap_or_else(|| rho_other_agents::paths::dir_name(job.project())),
                counted: is_listed(is_bots, state),
                call,
                newest_at_ms: job.waiting.map(|waiting| waiting.newest_at_ms),
            })
        })
        .collect()
}

/// How the session of `job`, which is in `state`, calls the person.
fn call_of(job: &JobSummary, state: SessionState) -> Option<Call> {
    let ended_at_ms = job.seen.turn_ended_at_ms;
    match state {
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
