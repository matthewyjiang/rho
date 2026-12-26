//! The daemon client side of `rho attach`: names the session, follows its
//! events, hands text mode's terminal what it answers and steers with, and
//! turns how the turn ended into the process's exit.
//!
//! A subagent or workflow agent node run is followed by the session it
//! writes, which the client observes rather than attaches to (#1668): the
//! run's questions go to its parent session, so there is nothing to answer
//! or steer here.

use std::{
    io::{self, IsTerminal as _},
    path::Path,
};

use rho_protocol::{
    methods::{JobList, SessionAttachQueried, SessionObserve},
    Client, ClientError, Cursor, DaemonNotification, DetachReason, ErrorCode, JobId, JobKind,
    JobListParams, JobState, JobSummary, ModelOptions, Replay, SessionAttachParams,
    SessionAttachQuery, SessionAttachResponse, SessionEvent, SessionId, SessionObserveParams,
    SessionSetup,
};

use super::{
    follow::{Ending, Follow},
    terminal::{Line, Lines, Terminal},
    text::TextView,
};
use crate::{
    app::{
        automation::{self, AutomationExit},
        automation_protocol::{JsonlStream, TerminalReason},
        daemon_client,
        shutdown_signal::ShutdownSignals,
    },
    cli::{AttachInput, AttachOutput},
    daemon::{self, ConnectAs, Connection},
};

pub(in crate::app) async fn run(
    id: &str,
    output: AttachOutput,
    input: AttachInput,
) -> anyhow::Result<()> {
    let mut view = View::new(output);
    let exit = attach(id, &mut view, Lines::of(input)).await;
    Ok(view.end(exit)?)
}

/// Where `rho attach` writes the session's events.
enum View {
    Text(TextView),
    Jsonl(JsonlStream),
}

impl View {
    fn new(output: AttachOutput) -> Self {
        match output {
            AttachOutput::Text => Self::Text(TextView::terminal()),
            AttachOutput::Jsonl => Self::Jsonl(JsonlStream::stdout()),
        }
    }

    /// The terminal that tells and answers the session's input requests:
    /// text output's; JSONL readers answer through the protocol. None for
    /// a run, which asks its parent session.
    fn terminal(&self, target: &Target, lines: Lines) -> Result<Option<Terminal>, AutomationExit> {
        match (self, target) {
            (Self::Text(_), Target::Session(_)) => Terminal::open(lines).map(Some),
            (Self::Text(_), Target::Run { .. }) | (Self::Jsonl(_), _) => Ok(None),
        }
    }

    /// Starts the output for `session`, which runs in `workspace`.
    fn started(&mut self, session: &SessionId, workspace: &Path) -> Result<(), AutomationExit> {
        match self {
            Self::Text(_) => Ok(()),
            Self::Jsonl(stream) => {
                stream.run_started(session.as_str(), workspace);
                automation::stream_written(stream)
            }
        }
    }

    /// Starts the output over for a reset replay.
    fn restart(&mut self) -> Result<(), AutomationExit> {
        match self {
            Self::Text(view) => view.restart().map_err(automation::write_failed),
            // JSONL readers see the replay's events as they come.
            Self::Jsonl(_) => Ok(()),
        }
    }

    fn show(&mut self, event: &SessionEvent) -> Result<(), AutomationExit> {
        match self {
            Self::Text(view) => view.show(event).map_err(automation::write_failed),
            Self::Jsonl(stream) => {
                stream.event(event);
                automation::stream_written(stream)
            }
        }
    }

    /// Ends the output as the attachment ended with `exit`, and returns the
    /// exit, unless the output could not be written.
    fn end(&mut self, exit: Result<(), AutomationExit>) -> Result<(), AutomationExit> {
        match self {
            Self::Text(view) => {
                // An ending without `turn_ended`, such as a detach, can stop
                // mid-reply; a terminal that cannot take the newline either
                // already failed the output or ends here anyway.
                let _ = view.finish();
                exit
            }
            Self::Jsonl(stream) => automation::end_stream(stream, exit),
        }
    }
}

/// Follows the session `id` names until its turn ends, writing its events
/// to `view`, and returns the exit that end makes. A signal detaches at any
/// point before that end, connecting included.
async fn attach(id: &str, view: &mut View, lines: Lines) -> Result<(), AutomationExit> {
    let mut signals = ShutdownSignals::install().map_err(|error| {
        AutomationExit::other(format!("could not install signal handlers: {error}"))
    })?;
    let followed = tokio::select! {
        followed = follow(id, view, lines) => followed?,
        signal = signals.recv() => {
            let signal =
                signal.map_err(|error| AutomationExit::other(format!("could not wait for signals: {error}")))?;
            return Err(AutomationExit::new(
                signal.exit_code(),
                TerminalReason::Detached,
                format!("detached on {signal}; the turn runs on in the daemon"),
            ));
        }
    };
    let Some(Followed {
        client,
        target,
        ending,
        model,
    }) = followed
    else {
        return Ok(());
    };
    // The person saw the session, whose output reached the end of its turn,
    // unless it went to a file or a pipe. A run is its parent session's to
    // read, so it is never listed as unread.
    if let (Target::Session(session), Ending::Turn(_), true) =
        (target, &ending, io::stdout().is_terminal())
    {
        // The turn is over: a signal only ends the wait for the daemon.
        tokio::select! {
            () = daemon_client::mark_seen(&client, session) => {}
            _ = signals.recv() => {}
        }
    }
    ended(ending).map_err(|exit| exit.naming_login(&model.current.provider, &model.auth))
}

/// What [`follow`] followed to an end.
struct Followed {
    client: Client,
    target: Target,
    ending: Ending,
    /// The model the session was on as it was attached. A turn that ended
    /// before may have run on another, which its end does not say.
    model: ModelOptions,
}

/// Follows what `id` names until its turn ends. `None` for a run that
/// completed with no turn's end to follow.
async fn follow(
    id: &str,
    view: &mut View,
    lines: Lines,
) -> Result<Option<Followed>, AutomationExit> {
    let paths = daemon::DaemonPaths::of_this_process()
        .map_err(|error| AutomationExit::other(format!("{error:#}")))?;
    let Connection {
        client,
        mut notifications,
        ..
    } = daemon::connect(&paths, ConnectAs::Frontend.hello())
        .await
        .map_err(|error| AutomationExit::other(format!("{error:#}")))?;
    let jobs = client
        .request::<JobList>(&JobListParams {})
        .await
        .map_err(|error| {
            AutomationExit::other(format!("could not list the daemon's jobs: {error}"))
        })?
        .jobs;
    let target = resolve(&jobs, id)?;
    let session = target.session().clone();
    let response = loop {
        match (request_attach(&client, &target, None).await, &target) {
            (Ok(response), _) => break response,
            (Err(refused), Target::Run { job, .. }) => {
                // A run that ended before it opened its session, as one
                // cancelled while queued, left nothing to follow or replay.
                if let Some(end) = run_end(&client, job).await? {
                    return end.map(|()| None);
                }
                // A run still waiting for capacity, or opening its session,
                // has no stream yet: the daemon says another job writes
                // the session.
                if refused.error_code() != Some(ErrorCode::SessionBusy) {
                    return Err(attach_refused(&target, &refused));
                }
                tokio::time::sleep(RUN_OPEN_POLL).await;
            }
            (Err(refused), Target::Session(_)) => return Err(attach_refused(&target, &refused)),
        }
    };
    view.started(&session, &response.workspace)?;
    let model = response.options.model.clone();
    let (mut follow, ending) = Follow::attached(&response);
    if let Some(ending) = ending {
        return Ok(Some(Followed {
            client,
            target,
            ending,
            model,
        }));
    }
    let mut terminal = view.terminal(&target, lines)?;
    // The response's open requests, held until its replay is written, so a
    // prompt follows the conversation it belongs to; lines wait with them.
    let mut pending = Some(response);
    loop {
        if let Some(terminal) = terminal.as_mut().filter(|_| !follow.replaying()) {
            if let Some(response) = pending.take() {
                terminal.attached(&response.inputs, response.replay)?;
            }
        }
        let ending = tokio::select! {
            notification = notifications.recv() => match notification {
                None => return Err(AutomationExit::other("lost the connection to the rho daemon")),
                Some(DaemonNotification::SessionEvent(params))
                    if params.session == session =>
                {
                    view.show(&params.event)?;
                    // A replayed event is history the attach response's open
                    // requests already account for.
                    if let Some(terminal) = terminal.as_mut().filter(|_| !follow.replaying()) {
                        terminal.event(&params.event)?;
                    }
                    follow.observe(params.seq, &params.event)
                }
                Some(DaemonNotification::SessionDetached(params))
                    if params.session == session =>
                {
                    match params.reason {
                        // Resumes after the last event seen, or starts over
                        // when the daemon no longer buffers it, as it no
                        // longer does for a session it unloaded.
                        DetachReason::Lagged => {
                            let response =
                                request_attach(&client, &target, follow.cursor())
                                    .await
                                    .map_err(|refused| attach_refused(&target, &refused))?;
                            if response.replay == Replay::Reset {
                                view.restart()?;
                            }
                            let ending = follow.reattached(&response);
                            pending = Some(response);
                            ending
                        }
                        // A restart interrupts the turn as a stop does; an
                        // upgrade waits for it to end first, by when this
                        // has ended too.
                        DetachReason::DaemonStopping | DetachReason::Restarting => {
                            Some(Ending::Interrupted)
                        }
                        DetachReason::Deleted => {
                            return Err(AutomationExit::other("the session was deleted"))
                        }
                        // The run ended before this followed it: what came
                        // was its session as saved, with no turn's end.
                        DetachReason::NotLoaded => match &target {
                            Target::Run { job, .. } => {
                                let end = run_end(&client, job).await?.unwrap_or_else(|| {
                                    Err(AutomationExit::other(
                                        "the rho daemon detached this client",
                                    ))
                                });
                                return end.map(|()| None);
                            }
                            Target::Session(_) => {
                                return Err(AutomationExit::other(
                                    "the rho daemon detached this client",
                                ))
                            }
                        },
                        // `DetachReason` is non-exhaustive.
                        _ => return Err(AutomationExit::other("the rho daemon detached this client")),
                    }
                }
                // Another session's, or a notification a newer daemon sends.
                Some(_) => None,
            },
            typed = next_line(&mut terminal), if pending.is_none() => {
                let (terminal, line) = typed?;
                terminal.line(&client, &session, &line).await?;
                None
            }
        };
        if let Some(ending) = ending {
            return Ok(Some(Followed {
                client,
                target,
                ending,
                model,
            }));
        }
    }
}

/// The next line typed at `terminal`, with it; never ready without one.
async fn next_line(
    terminal: &mut Option<Terminal>,
) -> Result<(&mut Terminal, Line), AutomationExit> {
    match terminal {
        Some(terminal) => {
            let line = terminal.next_line().await?;
            Ok((terminal, line))
        }
        None => std::future::pending().await,
    }
}

/// What `rho attach` follows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    /// A session, attached to: its requests are answered and its turn
    /// steered from here.
    Session(SessionId),
    /// Subagent job `job`'s run, observed by the `session` it writes.
    Run { job: JobId, session: SessionId },
}

impl Target {
    fn session(&self) -> &SessionId {
        match self {
            Self::Session(session) | Self::Run { session, .. } => session,
        }
    }
}

/// How often `rho attach` asks again for the stream of a run that has not
/// opened its session yet.
//
// The cadence the TUI lists the daemon's jobs at while a run shows
// (`RAIL_POLL` in `tui/daemon_jobs.rs`); each ask is one job list and one
// refused observe.
const RUN_OPEN_POLL: std::time::Duration = std::time::Duration::from_millis(500);

async fn request_attach(
    client: &Client,
    target: &Target,
    after: Option<&Cursor>,
) -> Result<SessionAttachResponse, ClientError> {
    match target {
        Target::Session(session) => {
            let params = SessionAttachParams {
                session: session.clone(),
                after: after.cloned(),
                // Only a session the attach reopens takes it (#1659).
                environment: rho_protocol::ClientEnvironment::of_this_process(),
                setup: SessionSetup::default(),
            };
            // It prints no warning, so it opens no session that has one.
            let query = SessionAttachQuery::from(params).unattended();
            let answer = client.request::<SessionAttachQueried>(&query).await?;
            Ok(answer.response)
        }
        Target::Run { session, .. } => {
            let params = SessionObserveParams {
                session: session.clone(),
                after: after.cloned(),
            };
            client.request::<SessionObserve>(&params).await
        }
    }
}

fn attach_refused(target: &Target, refused: &ClientError) -> AutomationExit {
    AutomationExit::other(format!(
        "could not attach to session {}: {refused}",
        target.session()
    ))
}

/// The exit for a run that had ended by the time it was followed, by where
/// its job `job` stands; `None` while the run is still under way.
async fn run_end(
    client: &Client,
    job: &JobId,
) -> Result<Option<Result<(), AutomationExit>>, AutomationExit> {
    let jobs = client
        .request::<JobList>(&JobListParams {})
        .await
        .map_err(|error| {
            AutomationExit::other(format!("could not list the daemon's jobs: {error}"))
        })?
        .jobs;
    let ended = |how: &str| Some(Err(AutomationExit::other(format!("job {job}'s run {how}"))));
    Ok(match jobs.iter().find(|listed| &listed.id == job) {
        Some(listed) if listed.state.in_progress() => None,
        Some(JobSummary {
            state: JobState::Completed,
            ..
        }) => Some(Ok(())),
        Some(JobSummary {
            state: JobState::Cancelled,
            ..
        }) => ended("was cancelled"),
        Some(JobSummary {
            error: Some(error), ..
        }) => ended(&format!("failed: {error}")),
        Some(_) | None => ended("ended without completing"),
    })
}

/// What `id` names: a session job's id, or a session id, for its session;
/// a subagent job's id, or the id of the session its run writes, for the
/// run. A session no job of the daemon's ran, such as one the TUI saved, is
/// named by its own id, and the daemon reopens it (#1661). A session id
/// several jobs wrote names the one under way, else the last listed. A run
/// on another runtime that an earlier daemon listed with no session, and a
/// workflow run's drive, which has no events of its own, only its agent
/// nodes' runs, are refused, naming the session they run in.
fn resolve(jobs: &[JobSummary], id: &str) -> Result<Target, AutomationExit> {
    // A workflow node that runs again writes its session under another job.
    // The one under way is the session's; with none under way, the last
    // listed, which is the latest unless two began in the same second.
    let wrote = |job: &&JobSummary| job.session.as_ref().is_some_and(|s| s.as_str() == id);
    let named = jobs.iter().find(|job| job.id.as_str() == id).or_else(|| {
        let under_way = jobs
            .iter()
            .filter(wrote)
            .find(|job| job.state.in_progress());
        under_way.or_else(|| jobs.iter().rev().find(wrote))
    });
    let Some(job) = named else {
        return Ok(Target::Session(SessionId::new(id)));
    };
    let why = match (job.kind, &job.session) {
        (JobKind::Session, Some(session)) => return Ok(Target::Session(session.clone())),
        (JobKind::Session, None) => {
            return Err(AutomationExit::other(format!(
                "session job {} has no session",
                job.id
            )))
        }
        (JobKind::Subagent, Some(session)) => {
            // The session's stream is that of the run writing it now.
            let writing = jobs.iter().find(|other| {
                other.id != job.id
                    && other.session.as_ref() == Some(session)
                    && other.state.in_progress()
            });
            if let Some(writing) = writing {
                return Err(AutomationExit::other(format!(
                    "job {} ended, and job {} now runs in the same session; attach to that one",
                    job.id, writing.id
                )));
            }
            return Ok(Target::Run {
                job: job.id.clone(),
                session: session.clone(),
            });
        }
        (JobKind::Subagent, None) => {
            "is a subagent run on another runtime, which keeps no rho session to follow"
        }
        (JobKind::Workflow, _) => "drives a workflow run, whose events are its agent nodes' jobs'",
        // `JobKind` is non-exhaustive.
        _ => {
            return Err(AutomationExit::other(format!(
                "job {} is of a kind this rho cannot attach to",
                job.id
            )))
        }
    };
    let place = match session_of(jobs, job) {
        Some(session) => format!("; it runs in session {session}"),
        None => String::new(),
    };
    Err(AutomationExit::other(format!(
        "job {} {why}{place}",
        job.id
    )))
}

/// The session `job` runs in: its nearest session job ancestor's.
fn session_of<'a>(jobs: &'a [JobSummary], job: &JobSummary) -> Option<&'a SessionId> {
    let mut parent = job.parent.as_ref()?;
    // Each step goes up one job, so a chain is never longer than the list,
    // even one a confused daemon made circular.
    for _ in 0..jobs.len() {
        let ancestor = jobs.iter().find(|job| &job.id == parent)?;
        if ancestor.kind == JobKind::Session {
            return ancestor.session.as_ref();
        }
        parent = ancestor.parent.as_ref()?;
    }
    None
}

/// The exit an attachment that ended as `ending` makes.
fn ended(ending: Ending) -> Result<(), AutomationExit> {
    match ending {
        Ending::Turn(outcome) => automation::outcome_exit(&outcome),
        Ending::Interrupted => Err(AutomationExit::new(
            1,
            TerminalReason::Interrupted,
            "the rho daemon stopped before the turn ended",
        )),
        Ending::Unreported => Err(AutomationExit::other(
            "the rho daemon's replay ended after the turn without saying how it ended",
        )),
    }
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
