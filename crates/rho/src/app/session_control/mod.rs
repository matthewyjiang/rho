//! The session-control core: what an agent may do to the daemon's sessions,
//! under one policy, whichever front end asks. `rho mcp serve`
//! (`app::mcp_server`) and the native `sessions` tool's control actions
//! (`tools::sessions::control`) are thin adapters over it (#1714).
//!
//! [`SessionControl`] serves eight actions ([`Action`]): `list`, `read`,
//! `new`, `prompt`, `steer`, `cancel`, `wait`, and `answer`. Each call
//! carries its [`Caller`]: the transport's [`Grant`], narrowed by the scope of the
//! session that calls, and that session's depth (`crate::caller_context`).
//! The core enforces it: the access the action needs, the workspaces the
//! grant reaches, the nesting depth a start reaches ([`Caller::max_depth`]),
//! and how many sessions each holder may have running
//! ([`Limits::max_sessions`]). Every refusal names its budget, its limit,
//! and the value asked for ([`Refusal`]). A session the core starts runs
//! with the caller's context one level deeper, so the limits follow it
//! down: the core names that context as the request's grant, and the daemon
//! records it on the session's job and writes the session's environment
//! from it (#1780). A session the core prompts keeps its own depth, where it
//! sits among the sessions that started it, and runs the turn with no more
//! scope than its own and the caller's both allow. A
//! session a caller starts from a session of its own, as the native
//! `sessions` tool's callers do, records the job writing that session as its
//! parent, and its turns wait for capacity in the daemon-wide agent budget
//! as subagent runs do (#1714). `new` may ask the daemon to open the session
//! in a git worktree of its own (#1673); a session in a worktree counts as
//! in the workspace the worktree was added from as well as its own, for the
//! grant and `list`'s filter.
//!
//! No action answers a session's approvals or plan approvals: a turn that
//! asks waits for a person, and `wait` reports it waiting for input. The
//! one input an action answers is a question: `answer`, which `wait`'s
//! `inputs` name the question for (see [`answer`]). A calling session
//! answers only the questions of sessions it started; an agent outside any
//! session, as an MCP client of `rho mcp serve` is, answers those of any
//! session its grant may drive, as it may prompt or steer them. The daemon
//! holds the core to the rest. Its connections declare an agent's role
//! ([`ConnectAs::Agent`]), which the daemon refuses `rho/session/answer`
//! and `rho/session/hold` from (#1780); the answering methods open to an
//! agent, `rho/session/answer_question` and
//! `rho/session/answer_question_by_agent`, take only a question's answers,
//! never for a question only the user may answer, as an MCP server's
//! elicitation is, and the first takes them only from the session whose
//! job started the asker's.
//!
//! The daemon is reached as [`Reach`] allows: `rho mcp serve` starts it
//! when none runs, as any client does, and the native tool reaches only one
//! already running. Requests share one connection; `read` and `wait` observe on a
//! connection of their own, so calls on the same session never replace each
//! other's attachment. Observing never loads a session, so reading one
//! never starts its MCP servers at the reader's nesting depth.
//!
//! Front ends that follow a session beyond one `wait`, as `rho mcp serve`'s
//! webhook watches do, check the caller as `wait` does
//! ([`SessionControl::check_follow`]) and keep a [`Follow`], which reports
//! each new reason the session is done and why the daemon ended it. Their
//! checks on nobody's call, as before a webhook POST, reach only a daemon
//! already running ([`DaemonUse::RunningOnly`]), so they never start one a
//! person stopped.
//!
//! A call may go to a linked machine instead (`docs/mesh.md`): `new` and
//! `list` name it by `machine`, and the other actions by a qualified
//! session id, `<machine>:<id>`, as results name another machine's
//! sessions. One router turns the name into this machine's daemon or the
//! other's over the live link (see [`router`]), with a typed error at once
//! when the link is down, and every action sends through what it returns.
//! The policy applies the same way there: the caller's grant goes down one
//! level deeper to a session it starts, which the other machine narrows to
//! what it lets this machine do, stamped with this machine as its origin,
//! so that session and its descendants use sessions on their own machine
//! only. Each holder's session cap counts the sessions it drives on every
//! machine, and the peer-conversation tripwire counts the hops its session
//! sends to another machine where they are sent.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use futures_util::future::join_all;
use rho_protocol::{
    methods::{JobList, SessionCancel, SessionPromptQueried, SessionSteerQueried},
    ClientEnvironment, ClientError, ContentBlock, DaemonId, ErrorCode, JobKind, JobListParams,
    JobState, JobSummary, SessionAddress, SessionCancelParams, SessionId, SessionPromptParams,
    SessionPromptQuery, SessionSteerParams, SessionSteerQuery,
};
use serde::Serialize;
use serde_json::Value;

use super::{
    daemon_cli::Unreachable,
    daemon_client::{Daemon, DaemonError},
};
use crate::{
    app::{
        mesh::{
            addressed::Addressed,
            reach::{HopCount, MeshReach},
        },
        peer_sessions::Registration,
    },
    daemon::ConnectAs,
};

mod answer;
mod catalog;
mod check;
mod dispatch;
mod follow;
mod list;
mod new;
mod params;
mod policy;
mod router;
mod transcript;

pub(crate) use super::daemon_cli::Reach;
use check::CheckedCall;
pub(crate) use check::{ActedOn, Checked};
use dispatch::json;
pub(crate) use dispatch::{parse_arguments, schema_of};
use follow::Via;
pub(crate) use follow::{Connect, Follow, FollowEnd, Followed, NewsKey};
use params::{
    AnswerParams, CancelParams, ListParams, NewParams, PromptParams, ReadParams, SteerParams,
    WaitParams,
};
pub(crate) use params::{
    AnswerResult, CancelResult, ListResult, NewResult, PromptResult, ReadResult, SteerResult,
    Titled, WaitResult, MAX_WAIT_SECS,
};
pub(crate) use policy::{
    Action, Caller, Grant, Holder, Limits, Refusal, DAEMON_MAX_SESSIONS, DEFAULT_MAX_SESSIONS,
};
pub(crate) use router::MachineError;
use router::{Reached, Routed, Sender, Target};

/// Why an action failed. Its `Display` is what the caller sees.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ControlError {
    #[error(transparent)]
    Refused(#[from] Refusal),
    /// The session is neither one the daemon has a job for nor a saved one.
    #[error("no session {0} is known to the rho daemon")]
    UnknownSession(SessionId),
    /// The call's arguments are not ones the action takes.
    #[error("{0}")]
    Invalid(String),
    /// A steer reached a session whose turn takes no input: none runs, or
    /// it is starting, ending, or running a command.
    #[error("session {0} has no running turn to steer; `prompt` starts one")]
    NotSteerable(SessionId),
    /// The daemon refused a prompt that would take a peer conversation past
    /// its budget; `message` names the sessions, the limit, the hops asked
    /// and the setting.
    #[error("could not prompt {session}: {message}")]
    PeerConversationLimit { session: SessionId, message: String },
    /// The call names a machine it cannot go to now.
    #[error(transparent)]
    Machine(#[from] MachineError),
    #[error(transparent)]
    Daemon(#[from] DaemonError),
}

impl ControlError {
    /// Whether the session is one the daemon does not know: the core found
    /// no job or saved session for it, or the daemon answered that no
    /// saved session has its id, as it does once the session was deleted.
    pub(crate) fn is_unknown_session(&self) -> bool {
        match self {
            Self::UnknownSession(_) => true,
            Self::Daemon(DaemonError::Request(ClientError::Rpc { error, .. })) => {
                error.code == rho_protocol::ErrorCode::SessionNotFound.code()
            }
            Self::Refused(_)
            | Self::Invalid(_)
            | Self::NotSteerable(_)
            | Self::PeerConversationLimit { .. }
            | Self::Machine(_)
            | Self::Daemon(_) => false,
        }
    }
}

/// The protocol error code of a request `error` reports, when the daemon
/// refused it.
fn error_code(error: &ControlError) -> Option<ErrorCode> {
    match error {
        ControlError::Daemon(DaemonError::Request(error)) => error.error_code(),
        _ => None,
    }
}

impl From<ClientError> for ControlError {
    fn from(error: ClientError) -> Self {
        Self::Daemon(error.into())
    }
}

impl From<Unreachable> for ControlError {
    fn from(error: Unreachable) -> Self {
        Self::Daemon(error.into())
    }
}

/// Which daemon a check outside the actions asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DaemonUse {
    /// The daemon as this core reaches it, which may start one: for a
    /// caller's call.
    Call,
    /// Only a daemon already running: for a check nobody's call asked for,
    /// as before a webhook POST, which must not start one a person stopped.
    RunningOnly,
}

/// The core. One per process; every caller shares it.
pub(crate) struct SessionControl {
    daemon: Daemon,
    /// How `daemon`, and the connections `read` and `wait` open, reach it.
    reach: Reach,
    /// The daemon only while it runs, for checks no call asked for
    /// ([`DaemonUse::RunningOnly`]) by a core that may start one. Made on
    /// first use; a core that reaches only a running daemon uses `daemon`.
    running: OnceLock<Daemon>,
    limits: Limits,
    /// The sessions each holder started or prompted, on any machine, which
    /// its session cap counts while their turns run.
    driven: Mutex<HashMap<Holder, HashSet<Addressed>>>,
    /// Each holder's admission lock, held from its cap's check until the
    /// turn it admits started, so two of its calls cannot both take its
    /// last slot. Holders do not wait on each other.
    admission: Mutex<HashMap<Holder, Arc<tokio::sync::Mutex<()>>>>,
}

impl SessionControl {
    /// A core that reaches the daemon as `reach` allows.
    pub(crate) fn new(limits: Limits, reach: Reach) -> Self {
        Self {
            daemon: Daemon::reaching(reach, ConnectAs::Agent),
            reach,
            running: OnceLock::new(),
            limits,
            driven: Mutex::default(),
            admission: Mutex::default(),
        }
    }

    /// Runs a checked call: admits a start or prompt under the per-holder
    /// session cap, then acts, and returns its result as JSON.
    pub(crate) async fn run(
        &self,
        caller: &Caller,
        checked: Checked,
    ) -> Result<Value, ControlError> {
        match checked.call {
            CheckedCall::List(params) => json(self.list(caller, params).await?),
            CheckedCall::Read { params, at } => {
                let read = self.read(caller, &at, params).await?;
                self.titled(caller, &at, read).await
            }
            CheckedCall::New {
                params,
                target,
                workspace,
            } => json(self.new_session(caller, params, target, workspace).await?),
            CheckedCall::Prompt { params, at } => {
                let prompted = self.prompt(caller, &at, params).await?;
                self.titled(caller, &at, prompted).await
            }
            CheckedCall::Steer { params, at } => {
                let steered = self.steer(caller, &at, params).await?;
                self.titled(caller, &at, steered).await
            }
            CheckedCall::Cancel { at } => {
                let cancelled = self.cancel(caller, &at).await?;
                self.titled(caller, &at, cancelled).await
            }
            CheckedCall::Wait { params, at } => {
                let waited = self.wait(caller, &at, params).await?;
                self.titled(caller, &at, waited).await
            }
            CheckedCall::Answer {
                at,
                request,
                answer,
                by,
            } => {
                let answered = self.answer(caller, &at, request, answer, by).await?;
                self.titled(caller, &at, answered).await
            }
        }
    }

    /// `result` of an action on the session `at` names, as JSON, with the
    /// session's title as it is now.
    async fn titled(
        &self,
        caller: &Caller,
        at: &Routed,
        result: impl Serialize,
    ) -> Result<Value, ControlError> {
        let title = self.title_now(caller, at).await;
        json(Titled { result, title })
    }

    /// The title now of the session `at` names: the one its daemon follows
    /// while it has the session loaded, else the saved one, as `list` gives
    /// it; `None` before its first title. A lookup that fails costs the
    /// title, not the call. What it hears of a remote child of this
    /// machine's sessions, it records.
    async fn title_now(&self, caller: &Caller, at: &Routed) -> Option<String> {
        let session = &at.session;
        let looked_up = async {
            let reached = self.reached(caller, &at.target)?;
            let jobs = jobs_of(&reached).await?;
            let job = jobs
                .into_iter()
                .find(|job| job.session.as_ref() == Some(session));
            let state = job.as_ref().map(|job| job.state);
            let title = match job {
                Some(JobSummary {
                    live: Some(live), ..
                }) => live.title,
                Some(job) => catalog::titles(&reached, [(session, job.workspace.as_path())])
                    .await?
                    .remove(session),
                None => catalog::scan(&reached, /*cwd*/ None, |saved| {
                    (&saved.session == session).then_some(saved.title)
                })
                .await?
                .flatten(),
            };
            reached.heard(session, title.clone(), state);
            Ok::<_, ControlError>(title)
        };
        match looked_up.await {
            Ok(title) => title,
            Err(error) => {
                tracing::warn!(%error, session = %at.shown(), "could not look up the session's title; answering without it");
                None
            }
        }
    }

    /// A window of the session's transcript as text, its turn in progress
    /// included.
    async fn read(
        &self,
        caller: &Caller,
        at: &Routed,
        params: ReadParams,
    ) -> Result<ReadResult, ControlError> {
        let window = params.window()?;
        let reached = self.reached(caller, &at.target)?;
        let text = follow::transcript(Via::of(&reached, self.reach), &at.session).await?;
        Ok(ReadResult::window(at.shown(), &text, window))
    }

    /// Starts a turn on a session that has none in progress.
    async fn prompt(
        &self,
        caller: &Caller,
        at: &Routed,
        params: PromptParams,
    ) -> Result<PromptResult, ControlError> {
        let content = prompt_content(&params.prompt)?;
        let _admitted = self.admit(caller, Some(at)).await?;
        let reached = self.reached(caller, &at.target)?;
        self.start_turn(caller, at, &reached, content).await?;
        Ok(PromptResult {
            session: at.shown(),
        })
    }

    /// Stages text for the running turn's next model request, as sent by
    /// the calling session. The daemon answers as soon as the turn staged
    /// it, and refuses at once a session with no turn taking input.
    async fn steer(
        &self,
        caller: &Caller,
        at: &Routed,
        params: SteerParams,
    ) -> Result<SteerResult, ControlError> {
        let reached = self.reached(caller, &at.target)?;
        let mut query = SessionSteerQuery::from(SessionSteerParams {
            session: at.session.clone(),
            text: params.prompt,
        });
        match reached.sender(caller) {
            Sender::Here(from) => query.from = from,
            Sender::There(from) => query = query.sent_from(from),
            // The other machine takes it as this machine's: it names no
            // session there to tell of the turn.
            Sender::Machine { .. } | Sender::Nobody => {}
        }
        let steered = reached
            .request::<SessionSteerQueried>(&query)
            .await
            .map_err(|error| match error_code(&error) {
                Some(ErrorCode::NotSteerable) => ControlError::NotSteerable(at.shown()),
                _ => error,
            })?;
        Ok(SteerResult {
            id: steered.id,
            session: at.shown(),
        })
    }

    /// Cancels the session's turn in progress, if any.
    async fn cancel(&self, caller: &Caller, at: &Routed) -> Result<CancelResult, ControlError> {
        self.reached(caller, &at.target)?
            .request::<SessionCancel>(&SessionCancelParams {
                session: at.session.clone(),
            })
            .await?;
        Ok(CancelResult {
            session: at.shown(),
        })
    }

    /// Waits up to the call's timeout for the session to settle or ask for
    /// input, then reports where it is, with a cursor the next `wait`
    /// resumes from.
    async fn wait(
        &self,
        caller: &Caller,
        at: &Routed,
        params: WaitParams,
    ) -> Result<WaitResult, ControlError> {
        let timeout = params.timeout()?;
        let after = params.cursor()?;
        let reached = self.reached(caller, &at.target)?;
        let via = Via::of(&reached, self.reach_for(caller.daemon));
        let waited = follow::wait(via, at.session.clone(), after, timeout).await?;
        let mut waited = placed(&reached, waited).await;
        waited.session = at.shown();
        Ok(waited)
    }

    /// Checks that `caller` may follow `session` as `wait` does: read
    /// access, a session the daemon knows, in a workspace the grant reaches,
    /// asking the daemon as `used` says.
    pub(crate) async fn check_follow(
        &self,
        caller: &Caller,
        session: &SessionId,
        used: DaemonUse,
    ) -> Result<(), ControlError> {
        caller.grant.permit(Action::Wait)?;
        reach_session_on(&Reached::Local(self.daemon_for(used)), caller, session)
            .await
            .map(drop)
    }

    /// How this core reaches its daemon for a check `used` so asks.
    fn reach_for(&self, used: DaemonUse) -> Reach {
        match used {
            DaemonUse::Call => self.reach,
            DaemonUse::RunningOnly => Reach::Running,
        }
    }

    /// The daemon a check `used` so asks.
    fn daemon_for(&self, used: DaemonUse) -> &Daemon {
        match (used, self.reach) {
            (DaemonUse::Call, Reach::StartIfNeeded | Reach::Running)
            | (DaemonUse::RunningOnly, Reach::Running) => &self.daemon,
            (DaemonUse::RunningOnly, Reach::StartIfNeeded) => self
                .running
                .get_or_init(|| Daemon::reaching(Reach::Running, ConnectAs::Agent)),
        }
    }

    /// Where `session` is now, as a `wait` with no timeout reports it.
    /// Check the caller with [`Self::check_follow`] first.
    pub(crate) async fn now(&self, session: &SessionId) -> Result<WaitResult, ControlError> {
        let local = Reached::Local(&self.daemon);
        now_on(&local, self.reach, session).await
    }

    /// Where the session `at` names is now, as [`Self::now`] says.
    async fn now_at(&self, caller: &Caller, at: &Routed) -> Result<WaitResult, ControlError> {
        let reached = self.reached(caller, &at.target)?;
        now_on(&reached, self.reach_for(caller.daemon), &at.session).await
    }

    /// Follows `session` from its start, reaching the daemon as `connect`
    /// says; [`Connect::Reach`] with this core's own reach may start one.
    /// Check the caller with [`Self::check_follow`] first.
    pub(crate) async fn follow(
        &self,
        session: &SessionId,
        connect: Connect,
    ) -> Result<Follow, ControlError> {
        Follow::open(Via::Own(connect), session.clone(), None).await
    }

    /// How this core reaches the daemon.
    pub(crate) fn reach(&self) -> Reach {
        self.reach
    }

    /// Prompts the session `at` names on `reached`, as sent by the calling
    /// session, and counts it toward the holder's session cap. A caller the
    /// daemon tells of its turns registers a prompt of this machine's
    /// session first, so the turn it starts, and only that turn, tells the
    /// caller; the registration goes once the daemon answered, so a refused
    /// prompt leaves nothing behind (see `app::peer_sessions`). A prompt of
    /// another machine's session is held to the calling session's
    /// peer-conversation budget here, where it is sent, and counted once
    /// that machine took it; a caller told of its turns expects the turn's
    /// notice before it is sent, and withdraws it should that machine not
    /// start the turn (see `mesh::expected`), and this machine keeps that
    /// the calling session asked it, so that notice is taken when it comes
    /// (see `mesh::received`).
    async fn start_turn(
        &self,
        caller: &Caller,
        at: &Routed,
        reached: &Reached<'_>,
        content: Vec<ContentBlock>,
    ) -> Result<(), ControlError> {
        let addressed = at.addressed();
        // An id no session has, as an empty one, starts no turn that would
        // claim it.
        let registration = match (&caller.told, &addressed) {
            (Some(inbox), Some(here @ Addressed::Here(_))) => Some(inbox.register(here.clone())),
            _ => None,
        };
        let hop = remote_hop(caller, at, reached)?;
        // That machine's notice of the turn's end is kept here only for a
        // session that asked the turn of it (see `mesh::received`).
        if let (Reached::Peer { reach, .. }, Some(from), Some(to)) =
            (reached, &caller.session, at.address())
        {
            reach.received.prompting(from, &to).map_err(|error| {
                ControlError::Invalid(format!(
                    "could not prompt {}: could not keep that this session awaits its turn: {error:#}",
                    at.shown()
                ))
            })?;
        }
        let expecting = Expecting::new(caller, at, reached);
        let environment = reached.environment_for(caller);
        let mut query = SessionPromptQuery::from(SessionPromptParams {
            author: rho_protocol::PromptAuthor::Person,
            session: at.session.clone(),
            content,
            timeout_ms: None,
            environment,
            // The daemon takes only its scope, keeping the session at its own
            // depth; an older daemon still reads the depth.
            // NEXT_MAJOR(rho-protocol): send only the scope once a prompt's grant has no depth.
            grant: Some(caller.child_context().into()),
            idempotency_key: registration.as_ref().map(Registration::key),
        });
        match reached.sender(caller) {
            Sender::Here(from) => query.from = from,
            Sender::There(from) => query = query.sent_from(from),
            // The other machine takes it as this machine's: it names no
            // session there to tell of the turn.
            Sender::Machine { .. } | Sender::Nobody => {}
        }
        // Unbounded but by the link: a prompt may reopen its session first,
        // which may wait on its MCP servers, and a turn the far machine
        // starts after a timeout here would go uncounted.
        reached
            .request_unbounded::<SessionPromptQueried>(&query)
            .await
            .map_err(|error| match (error_code(&error), &error) {
                (
                    Some(ErrorCode::PeerConversationLimit),
                    ControlError::Daemon(DaemonError::Request(ClientError::Rpc { error, .. })),
                ) => ControlError::PeerConversationLimit {
                    session: at.shown(),
                    message: error.message.clone(),
                },
                _ => error,
            })?;
        drop(registration);
        if let Some(expecting) = expecting {
            expecting.started();
        }
        if let Some(count) = hop {
            count();
        }
        if let Some(addressed) = addressed {
            self.driven
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(caller.grant.holder.clone())
                .or_default()
                .insert(addressed);
        }
        Ok(())
    }

    /// Checks the session cap for a turn the holder starts on the session
    /// `adding` names, or on a new one. The guard admits the turn until
    /// dropped: the holder's other starts wait for it, so two cannot both
    /// take its last slot. A session it drives on another machine counts
    /// while that machine lists its turn running, and while that machine
    /// cannot be asked.
    async fn admit(
        &self,
        caller: &Caller,
        adding: Option<&Routed>,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>, ControlError> {
        let holder = &caller.grant.holder;
        let lock = {
            let mut admission = self
                .admission
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            // A lock only this map holds guards nothing.
            admission.retain(|_, lock| Arc::strong_count(lock) > 1);
            Arc::clone(admission.entry(holder.clone()).or_default())
        };
        let admitted = lock.lock_owned().await;
        let mine: HashSet<Addressed> = self
            .driven
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(holder)
            .cloned()
            .unwrap_or_default();
        let running = self.running_of(caller, &mine).await?;
        let mut driven = self.driven.lock().unwrap_or_else(PoisonError::into_inner);
        // Only the holder's own sessions: its admission lock keeps its own
        // starts out of `running`'s blind spot, but another holder may have
        // started a turn since that `running` does not show yet. A holder's
        // ended sessions so wait for its next admission to leave, at most
        // `max_sessions` of them.
        let mine = driven.get_mut(holder).map(|mine| {
            mine.retain(|session| running.contains(session));
            &*mine
        });
        // A session whose turn already runs starts no new one: the daemon
        // refuses that prompt itself.
        let adds = adding.is_none_or(|at| {
            at.addressed()
                .is_none_or(|session| mine.is_none_or(|mine| !mine.contains(&session)))
        });
        let asked = u32::try_from(mine.map_or(0, HashSet::len))
            .unwrap_or(u32::MAX)
            .saturating_add(u32::from(adds));
        let limit = self.limits.max_sessions;
        if adds && asked > limit {
            return Err(Refusal::Sessions {
                holder: holder.clone(),
                limit,
                asked,
            }
            .into());
        }
        Ok(admitted)
    }

    /// Which of `driven` still run a turn: this machine's as its job list
    /// says, another machine's as that machine's says, or all of a machine
    /// that cannot be asked now, which so keep counting. A machine no
    /// longer linked runs none of them, as none can be driven again.
    async fn running_of(
        &self,
        caller: &Caller,
        driven: &HashSet<Addressed>,
    ) -> Result<HashSet<Addressed>, ControlError> {
        let in_progress = |jobs: Vec<JobSummary>| -> HashSet<SessionId> {
            jobs.into_iter()
                .filter(|job| job.state.in_progress())
                .filter_map(|job| job.session)
                .collect()
        };
        let here = in_progress(self.jobs().await?);
        let machines: HashSet<&DaemonId> = driven
            .iter()
            .filter_map(|session| match session {
                Addressed::There(address) => Some(&address.machine),
                Addressed::Here(_) => None,
            })
            .collect();
        // At once, so one slow machine holds the admission up for one
        // `PEER_TIMEOUT` at most.
        let there: HashMap<&DaemonId, Option<HashSet<SessionId>>> =
            join_all(machines.into_iter().map(async |machine| {
                let running = self.running_on(caller, machine).await.map(in_progress);
                (machine, running)
            }))
            .await
            .into_iter()
            .collect();
        Ok(driven
            .iter()
            .filter(|session| match session {
                Addressed::Here(id) => here.contains(&SessionId::new(id.as_str())),
                Addressed::There(SessionAddress { machine, session }) => there
                    .get(machine)
                    .and_then(Option::as_ref)
                    .is_none_or(|running| running.contains(session)),
            })
            .cloned()
            .collect())
    }

    /// Linked machine `machine`'s jobs, none once it is no longer linked,
    /// or `None` while it cannot be asked.
    async fn running_on(&self, caller: &Caller, machine: &DaemonId) -> Option<Vec<JobSummary>> {
        let Some(peer) = MeshReach::get()?.links.find(machine.as_str()) else {
            return Some(Vec::new());
        };
        let reached = self.reached(caller, &Target::Peer(peer)).ok()?;
        jobs_of(&reached).await.ok()
    }

    /// The workspace of the session `at` names, which must be one its
    /// daemon knows, in the caller's grant's workspaces. A session in a
    /// worktree is in them when its project is.
    async fn reach_session(&self, caller: &Caller, at: &Routed) -> Result<PathBuf, ControlError> {
        let reached = self.reached(caller, &at.target)?;
        reach_session_on(&reached, caller, &at.session).await
    }

    async fn jobs(&self) -> Result<Vec<JobSummary>, ControlError> {
        jobs_of(&Reached::Local(&self.daemon)).await
    }

    /// The environment a session `caller` starts or prompts runs with: the
    /// caller's, with its context one level deeper in place of any the
    /// caller's environment carries. The daemon writes the same variables
    /// from the grant the request names; they are set here too because a
    /// daemon of a build before the grant reports the same protocol version
    /// until the beta and ignores the field, and would otherwise run the
    /// session with the caller's own context.
    fn child_environment(caller: &Caller) -> ClientEnvironment {
        caller
            .environment
            .iter()
            .filter(|(name, _)| !crate::caller_context::ENV_NAMES.contains(name))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .chain(
                caller
                    .child_context()
                    .env()
                    .into_iter()
                    .map(|(name, value)| (name.to_owned(), value)),
            )
            .collect()
    }
}

/// The hop the calling session's prompt of the session `at` names on
/// `reached`, another machine's, is of their conversation, checked before
/// it is sent: refused past the calling session's budget; what counts it
/// once sent, or `None` for a prompt that is no hop.
fn remote_hop(
    caller: &Caller,
    at: &Routed,
    reached: &Reached<'_>,
) -> Result<Option<HopCount>, ControlError> {
    let (Reached::Peer { reach, .. }, Some(from), Some(to)) =
        (reached, &caller.session, at.address())
    else {
        return Ok(None);
    };
    reach
        .hops
        .check(from, &to)
        .map_err(|message| ControlError::PeerConversationLimit {
            session: at.shown(),
            message,
        })
}

/// A turn of another machine's session that the calling session expects to
/// hear of, from just before the prompt that starts it is sent: withdrawn
/// once dropped, unless the turn started.
struct Expecting {
    reach: &'static MeshReach,
    starter: SessionId,
    address: SessionAddress,
    started: bool,
}

impl Expecting {
    /// What `caller` expects of the turn its prompt is about to start in
    /// the session `at` names, on `reached`: nothing for a session of this
    /// machine's, or for a caller not told of its turns.
    fn new(caller: &Caller, at: &Routed, reached: &Reached<'_>) -> Option<Self> {
        let (Reached::Peer { reach, .. }, Some(inbox), Some(starter), Some(address)) =
            (reached, &caller.told, &caller.session, at.address())
        else {
            return None;
        };
        reach.expected.expect(starter, inbox, &address);
        Some(Self {
            reach,
            starter: starter.clone(),
            address,
            started: false,
        })
    }

    /// The turn started: the expectation stands until its notice comes.
    fn started(mut self) {
        self.started = true;
    }
}

impl Drop for Expecting {
    fn drop(&mut self) {
        if !self.started {
            self.reach.expected.fulfil(&self.starter, &self.address);
        }
    }
}

/// [`SessionControl::reach_session`], asking `daemon`.
async fn reach_session_on(
    daemon: &Reached<'_>,
    caller: &Caller,
    session: &SessionId,
) -> Result<PathBuf, ControlError> {
    let place = place_of(daemon, session).await?;
    if !caller.grant.scope.workspaces.allows(&place.project) {
        caller.grant.reach(&place.workspace)?;
    }
    Ok(place.workspace)
}

/// Where `session` works: its job's workspace and project, or, for a
/// saved session no daemon has run, the catalog's workspace.
async fn place_of(daemon: &Reached<'_>, session: &SessionId) -> Result<Place, ControlError> {
    let jobs = jobs_of(daemon).await?;
    if let Some(job) = jobs
        .iter()
        .find(|job| job.session.as_ref() == Some(session))
    {
        return Ok(Place {
            workspace: job.workspace.clone(),
            project: job.project().to_path_buf(),
        });
    }
    catalog::scan(daemon, /*cwd*/ None, |saved| {
        (&saved.session == session).then(|| Place {
            workspace: saved.cwd.clone(),
            project: saved.cwd,
        })
    })
    .await?
    .ok_or_else(|| {
        let shown = Routed {
            target: daemon.target(),
            session: session.clone(),
        };
        ControlError::UnknownSession(shown.shown())
    })
}

/// Where `session` of `daemon` is now, as a `wait` with no timeout reports
/// it, observing this machine's as `reach` reaches it.
async fn now_on(
    daemon: &Reached<'_>,
    reach: Reach,
    session: &SessionId,
) -> Result<WaitResult, ControlError> {
    let via = Via::of(daemon, reach);
    let waited = follow::wait(via, session.clone(), None, std::time::Duration::ZERO).await?;
    Ok(placed(daemon, waited).await)
}

/// `waited`, with its turn's place in line while it is `queued`, which the
/// daemon's job list knows and the session's events do not. A list that
/// fails leaves the place out rather than failing the wait.
async fn placed(daemon: &Reached<'_>, mut waited: WaitResult) -> WaitResult {
    if waited.state != JobState::Queued {
        return waited;
    }
    match jobs_of(daemon).await {
        Ok(jobs) => waited.queue = session_job(jobs, &waited.session).and_then(|job| job.queue),
        Err(error) => {
            tracing::warn!(%error, session = %waited.session, "could not read a queued turn's place; waiting without it");
        }
    }
    waited
}

/// The job that writes `session`.
fn session_job(jobs: Vec<JobSummary>, session: &SessionId) -> Option<JobSummary> {
    jobs.into_iter()
        .find(|job| job.kind == JobKind::Session && job.session.as_ref() == Some(session))
}

async fn jobs_of(daemon: &Reached<'_>) -> Result<Vec<JobSummary>, ControlError> {
    Ok(daemon.request::<JobList>(&JobListParams {}).await?.jobs)
}

/// Where a session works: its workspace, and the project it works for,
/// which for a session in a worktree is the workspace the worktree was
/// added from (`JobSummary::project`).
struct Place {
    workspace: PathBuf,
    project: PathBuf,
}

/// The workspaces `job` counts as in, for the grant and `list`'s filter: its
/// own and its project.
fn workspaces_of(job: &JobSummary) -> [&Path; 2] {
    [job.workspace.as_path(), job.project()]
}

/// `path`, which must be absolute: a workspace another machine resolves.
fn absolute(path: &Path) -> Result<&Path, ControlError> {
    if !path.is_absolute() {
        return Err(ControlError::Invalid(format!(
            "workspace {} is not an absolute path",
            path.display()
        )));
    }
    Ok(path)
}

/// `path` resolved through symlinks, as the daemon records workspaces.
fn canonical(path: &Path) -> Result<PathBuf, ControlError> {
    match absolute(path)?.canonicalize() {
        Ok(resolved) if resolved.is_dir() => Ok(resolved),
        Ok(_) => Err(ControlError::Invalid(format!(
            "workspace {} is not a directory",
            path.display()
        ))),
        Err(error) => Err(ControlError::Invalid(format!(
            "workspace {}: {error}",
            path.display()
        ))),
    }
}

fn prompt_content(text: &str) -> Result<Vec<ContentBlock>, ControlError> {
    if text.trim().is_empty() {
        return Err(ControlError::Invalid("the prompt is empty".into()));
    }
    Ok(vec![ContentBlock::Text {
        text: text.to_owned(),
    }])
}
