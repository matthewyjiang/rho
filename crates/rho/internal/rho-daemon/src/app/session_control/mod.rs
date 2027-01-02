//! The session-control core: what an agent may do to the daemon's sessions,
//! under one policy, whichever front end asks. `rho mcp serve`
//! (`app::mcp_server`) and the native `sessions` tool's control actions
//! (`tools::sessions::control`) are thin adapters over it (#1714).
//!
//! [`SessionControl`] serves eight actions ([`Action`]): `list`, `read`,
//! `new`, `prompt`, `steer`, `cancel`, `wait`, and `answer`. Each call
//! carries its [`Caller`]: the transport's [`Grant`], narrowed by the scope of the
//! session that calls, and that session's depth (`rho_sessions::caller_context`).
//! The core enforces it: the access the action needs, the workspaces the
//! grant reaches, the nesting depth a start reaches ([`Limits::max_depth`]),
//! and how many sessions each holder may have running
//! ([`Limits::max_sessions`]), each call held to the limits its front end
//! sets. Every refusal names its budget, its limit,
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
//! A process runs one core ([`shared`]), which reaches only a daemon
//! already running: a call never starts one. In the daemon, it serves both
//! its sessions' `sessions` tool and `rho mcp serve`, which sends every
//! call to the daemon (`rho/session_control/act`, [`FrontEnds`]), so one table
//! counts each holder's sessions, whichever front end made its calls.
//! Requests share one connection; `read` and `wait` observe on a
//! connection of their own, so calls on the same session never replace each
//! other's attachment. Observing never loads a session, so reading one
//! never starts its MCP servers at the reader's nesting depth.
//!
//! Front ends that follow a session beyond one `wait`, as `rho mcp serve`'s
//! webhook watches do, check the caller as `wait` does, then keep a
//! [`Follow`] of their own, which reports each new reason the session is
//! done and why the daemon ended it.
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
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
    },
};

use futures_util::future::join_all;
use rho_protocol::{
    methods::{SessionCancel, SessionPromptQueried},
    ClientEnvironment, ClientError, ContentBlock, ControlFailureKind, DaemonId, ErrorCode, JobKind,
    JobState, JobSummary, SessionAddress, SessionCancelParams, SessionId, SessionPromptParams,
    SessionPromptQuery,
};
use serde::Serialize;
use serde_json::Value;

use crate::app::mesh::{
    reach::{HopCount, MeshReach},
    supervisor::LinkUnavailable,
};
use rho_daemon_link::daemon::ConnectAs;
use rho_daemon_link::daemon_client::{Daemon, DaemonError};
use rho_daemon_link::daemon_connect::Unreachable;
use rho_sessions::app::session_address::Addressed;
use rho_sessions::{
    app::peer_sessions::Registration,
    session::command::{
        params::{
            self, AnswerParams, AnswerResult, ListParams, NamedSessionParams, NamedSessionResult,
            NewParams, PromptParams, PromptResult, PromptedTurn, ReadParams, ReadResult,
            SteerParams, SteerResult, Titled, WaitParams, WaitResult,
        },
        Action, News, Ran,
    },
};

mod act;
mod answer;
mod catalog;
mod check;
mod delivery;
mod driven;
mod evidence;
mod follow;
mod lead_folder;
mod list;
mod new;
mod prompt;
mod read;
mod router;
mod transcript;

pub(crate) use act::{FrontEnds, OutsideCaller, OutsideGrant};
use check::CheckedCall;
pub(crate) use check::{ActedOn, Checked};
pub(crate) use delivery::{messaged, unanswered};
pub(crate) use evidence::{Covered, HistoryOn};
use follow::Via;
pub(crate) use follow::{look, Connect, Follow, FollowEnd, Followed, Look, NewsKey};
pub(crate) use lead_folder::{serve_lead_folders, LeadFolders};
pub(crate) use rho_daemon_link::daemon_connect::Reach;
use rho_sessions::app::session_policy::{Caller, Grant, Holder, Limits, MachineReach, Refusal};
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
    /// rho could not make a lead's folder.
    #[error("could not make the lead's folder: {0}")]
    Folder(String),
    /// A steer reached a session whose turn takes no input: none runs, or
    /// it is starting, ending, or running a command.
    #[error("session {0} has no running turn to steer; `prompt` starts one")]
    NotSteerable(SessionId),
    /// Neither a prompt nor a steer got `session` to take a message, which
    /// so was not sent; `why` is the daemon's last refusal of the prompt.
    #[error("the message was not sent: session {session} is busy ({why}) and no turn of it took the message, as while one starts, is queued, or runs a command, or when the message is itself a command; `wait` for it, then prompt again")]
    NotTaken { session: SessionId, why: String },
    /// `session` was sent a message, and no answer says whether it took it;
    /// `why` is what failed, and `kind` its kind.
    #[error("whether session {session} got the message is unknown: {why}; it may have arrived, so look with `read` or `wait` before sending it again")]
    MaybeSent {
        session: SessionId,
        why: String,
        kind: ControlFailureKind,
    },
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
    /// The daemon was asked to end while a linked machine kept a read
    /// waiting ([`router::unless_ending`]). A call that changes something
    /// fails so only for a read before it was sent, so trying again is safe.
    #[error("the daemon you are connected to is stopping; try again")]
    Stopping,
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
            | Self::Folder(_)
            | Self::NotSteerable(_)
            | Self::NotTaken { .. }
            | Self::MaybeSent { .. }
            | Self::PeerConversationLimit { .. }
            | Self::Machine(_)
            | Self::Daemon(_)
            | Self::Stopping => false,
        }
    }

    /// What kind of failure it is, as `rho/session_control/act` tells a
    /// front end: whether it lasts, and whether it is a refusal.
    pub(crate) fn kind(&self) -> ControlFailureKind {
        if self.is_unknown_session() {
            return ControlFailureKind::UnknownSession;
        }
        match self {
            Self::Refused(_) => ControlFailureKind::Refused,
            Self::UnknownSession(_) => ControlFailureKind::UnknownSession,
            Self::Invalid(_) => ControlFailureKind::Invalid,
            Self::NotSteerable(_) | Self::NotTaken { .. } => ControlFailureKind::NotSteerable,
            Self::MaybeSent { kind, .. } => *kind,
            Self::PeerConversationLimit { .. } => ControlFailureKind::PeerConversationLimit,
            Self::Machine(
                MachineError::NoLinks { .. }
                | MachineError::Unknown { .. }
                | MachineError::Origin { .. }
                | MachineError::Folders { .. }
                | MachineError::Token { .. }
                | MachineError::NoStarter { .. }
                | MachineError::NoHistory { .. },
            ) => ControlFailureKind::MachineRefused,
            Self::Machine(MachineError::Unavailable(link)) => match link {
                // It stays so until a person links the machines again.
                LinkUnavailable::Unlinked { .. } | LinkUnavailable::NotLinked(_) => {
                    ControlFailureKind::MachineRefused
                }
                LinkUnavailable::Connecting { .. }
                | LinkUnavailable::NotDialed { .. }
                | LinkUnavailable::Asleep { .. }
                | LinkUnavailable::Stopped { .. }
                | LinkUnavailable::Away { .. }
                | LinkUnavailable::Unreachable { .. }
                | LinkUnavailable::NeedsUpdate { .. }
                | LinkUnavailable::NeedsUpdateHere { .. }
                | LinkUnavailable::NotReadYet => ControlFailureKind::MachineUnavailable,
            },
            Self::Machine(MachineError::TimedOut { .. } | MachineError::Dropped { .. }) => {
                ControlFailureKind::MachineUnavailable
            }
            Self::Machine(MachineError::Busy { .. }) => ControlFailureKind::Busy,
            Self::Folder(_) | Self::Daemon(_) | Self::Stopping => ControlFailureKind::Daemon,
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

impl From<params::InvalidArguments> for ControlError {
    fn from(error: params::InvalidArguments) -> Self {
        Self::Invalid(error.0)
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

fn json(result: impl Serialize) -> Result<Value, ControlError> {
    serde_json::to_value(result)
        .map_err(|error| ControlError::Invalid(format!("could not encode the result: {error}")))
}

fn started_news(caller: &Caller) -> News {
    match &caller.told {
        Some(_) => News::Started,
        None => News::None,
    }
}

/// The core. One per process ([`shared`]); every caller shares it.
pub(crate) struct SessionControl {
    /// The daemon, only while it runs.
    daemon: Daemon,
    /// The sessions each holder started or prompted, on any machine, which
    /// its session cap counts while their turns run.
    driven: Mutex<driven::Driven>,
    /// Whether a prune of ended sessions runs
    /// ([`SessionControl::prune_ended`]): one at a time is enough.
    pruning: AtomicBool,
    /// Each holder's lock for a session, held while it tries to start that
    /// session's turn: its next message then finds the turn running and joins
    /// it, where one sent beside the first finds it starting and has to wait
    /// and try again.
    admission: Mutex<HashMap<(Holder, Addressed), StartLock>>,
}

/// Held by the one call that may start a session's turn for its holder.
type StartLock = Arc<tokio::sync::Mutex<()>>;

/// The core every caller in this process calls through, so each holder's
/// cap counts its calls whichever front end made them: the daemon's
/// sessions' `sessions` tool and `rho mcp serve` there, or an in-process
/// rho's own sessions' tool. The daemon and an in-process rho each run one
/// async runtime, which the core's daemon connection lives on.
pub(crate) fn shared() -> &'static SessionControl {
    static CORE: OnceLock<SessionControl> = OnceLock::new();
    CORE.get_or_init(|| SessionControl {
        daemon: Daemon::reaching(Reach::Running, ConnectAs::Agent),
        driven: Mutex::default(),
        pruning: AtomicBool::new(false),
        admission: Mutex::default(),
    })
}

impl SessionControl {
    /// Runs a checked call: admits a start or prompt under the per-holder
    /// session cap, then acts, and returns its result as JSON, with what the
    /// caller hears next.
    pub(crate) async fn run(&self, caller: &Caller, checked: Checked) -> Result<Ran, ControlError> {
        let mut news = News::None;
        let result = match checked.call {
            CheckedCall::List(params) => json(self.list(caller, params).await?),
            CheckedCall::Read { params, at } => {
                let read = self.read(caller, &at, params).await?;
                self.titled(&at, read).await
            }
            CheckedCall::New {
                params,
                target,
                workspace,
            } => {
                news = started_news(caller);
                json(self.new_session(caller, params, target, workspace).await?)
            }
            CheckedCall::Prompt { params, at } => {
                let (turn, heard) = self.prompt(caller, &at, params).await?;
                news = heard;
                let (title, state) = self.now(&at).await;
                let prompted = PromptResult {
                    session: at.shown(),
                    turn,
                    waiting_for_input: turn != PromptedTurn::Started
                        && state == Some(JobState::WaitingForInput),
                };
                json(Titled {
                    result: prompted,
                    title,
                })
            }
            CheckedCall::Steer { params, at } => {
                let steered = self.steer(caller, &at, params).await?;
                self.titled(&at, steered).await
            }
            CheckedCall::Done { at, by } => {
                let reached = self.reached(&at.target)?;
                if !reached
                    .names(rho_protocol::DaemonFeature::AgentDone)
                    .await?
                {
                    return Err(ControlError::Invalid(format!(
                        "update Rho on the machine running {} to mark it done",
                        at.shown()
                    )));
                }
                let params = rho_protocol::SessionMarkParams::new(
                    at.session.clone(),
                    Some(rho_protocol::NewSessionMark::DoneBy { by }),
                );
                reached
                    .request::<rho_protocol::methods::SessionMarkMethod>(&params)
                    .await?;
                self.titled(
                    &at,
                    NamedSessionResult {
                        session: at.shown(),
                    },
                )
                .await
            }
            CheckedCall::Cancel { at } => {
                let cancelled = self.cancel(&at).await?;
                self.titled(&at, cancelled).await
            }
            CheckedCall::Wait { params, at } => {
                let waited = self.wait(&at, params).await?;
                self.titled(&at, waited).await
            }
            CheckedCall::Answer {
                at,
                request,
                answer,
                by,
            } => {
                let answered = self.answer(&at, request, answer, by).await?;
                self.titled(&at, answered).await
            }
        }?;
        Ok(Ran { result, news })
    }

    /// `result` of an action on the session `at` names, as JSON, with the
    /// session's title as it is now.
    async fn titled(&self, at: &Routed, result: impl Serialize) -> Result<Value, ControlError> {
        let (title, _) = self.now(at).await;
        json(Titled { result, title })
    }

    /// The title now of the session `at` names: the one its daemon follows
    /// while it has the session loaded, else the saved one, as `list` gives
    /// it; `None` before its first title. A lookup that fails costs the
    /// title, not the call. With it, the state of the session's job. What it
    /// hears of a remote child of this machine's sessions, it records.
    async fn now(&self, at: &Routed) -> (Option<String>, Option<JobState>) {
        let session = &at.session;
        let looked_up = async {
            let reached = self.reached(&at.target)?;
            let jobs = reached.jobs_of([session.clone()]).await?;
            let job = jobs
                .into_iter()
                .find(|job| job.session.as_ref() == Some(session));
            let state = job.as_ref().map(|job| job.state);
            let title = match job {
                Some(JobSummary {
                    live: Some(live), ..
                }) => live.title,
                Some(job) => catalog::titles(&reached, [(session, job.workspace.as_path())])
                    .await
                    .remove(session),
                None => catalog::find(&reached, session)
                    .await?
                    .and_then(|(title, _)| title),
            };
            reached.heard(session, title.clone(), state);
            Ok::<_, ControlError>((title, state))
        };
        match looked_up.await {
            Ok(now) => now,
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::session_control", %error, session = %at.shown(), "could not look up the session's title; answering without it");
                (None, None)
            }
        }
    }

    /// Cancels the session's turn in progress, if any.
    async fn cancel(&self, at: &Routed) -> Result<NamedSessionResult, ControlError> {
        self.reached(&at.target)?
            .request::<SessionCancel>(&SessionCancelParams {
                session: at.session.clone(),
            })
            .await?;
        Ok(NamedSessionResult {
            session: at.shown(),
        })
    }

    /// Waits up to the call's timeout for the session to settle or ask for
    /// input, then reports where it is, with a cursor the next `wait`
    /// resumes from.
    async fn wait(&self, at: &Routed, params: WaitParams) -> Result<WaitResult, ControlError> {
        let timeout = params.timeout()?;
        let after = params.cursor()?;
        let reached = self.reached(&at.target)?;
        let waited = follow::wait(Via::of(&reached), at.session.clone(), after, timeout).await?;
        let mut waited = placed(&reached, waited).await;
        waited.session = at.shown();
        Ok(waited)
    }

    /// Where the session `at` names is now, as a `wait` with no timeout
    /// reports it.
    async fn now_at(&self, at: &Routed) -> Result<WaitResult, ControlError> {
        let reached = self.reached(&at.target)?;
        let via = Via::of(&reached);
        let waited = follow::wait(via, at.session.clone(), None, std::time::Duration::ZERO).await?;
        Ok(placed(&reached, waited).await)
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
    /// (see `mesh::received`). `true` when the daemon keeps the prompt in the
    /// session's queue: the notice of its turn is then best effort.
    async fn send_prompt(
        &self,
        caller: &Caller,
        at: &Routed,
        reached: &Reached<'_>,
        content: Vec<ContentBlock>,
        mut admitted: driven::Admitted<'_>,
        when_busy: WhenBusy<'_>,
    ) -> Result<bool, ControlError> {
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
        query.queue = !matches!(when_busy, WhenBusy::Refuse);
        let answer = match when_busy {
            WhenBusy::JoinOrQueue(link) => {
                query.steer = true;
                link.request::<SessionPromptQueried>(&query)
                    .await
                    .map_err(ControlError::from)
            }
            WhenBusy::Refuse | WhenBusy::Queue => {
                reached
                    .request_unbounded::<SessionPromptQueried>(&query, "started the turn")
                    .await
            }
        }
        .map_err(|error| at.message_error(error))?;
        drop(registration);
        if let Some(expecting) = expecting.filter(|_| !answer.queued) {
            expecting.started();
        }
        if let Some(count) = hop {
            count();
        }
        admitted.started = addressed;
        Ok(answer.queued)
    }

    /// Checks the session cap for a turn the holder starts on `target`, on the
    /// session `adding` names or on a new one, and takes a slot for it until
    /// what this returns is dropped. A session it drives on another machine counts
    /// while that machine lists its turn running, and while that machine
    /// cannot be asked.
    async fn admit(
        &self,
        caller: &Caller,
        target: &Target,
        adding: Option<&Routed>,
    ) -> Result<driven::Admitted<'_>, ControlError> {
        let holder = &caller.grant.holder;
        let session = adding.and_then(Routed::addressed);
        let lock = session.clone().map(|session| {
            let mut admission = self
                .admission
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            // A lock only this map holds guards nothing.
            admission.retain(|_, lock| Arc::strong_count(lock) > 1);
            Arc::clone(admission.entry((holder.clone(), session)).or_default())
        });
        let alone = match lock {
            Some(lock) => Some(lock.lock_owned().await),
            None => None,
        };
        // Fails once this daemon stops, so that no start is still sent.
        self.running_of(&HashSet::new()).await?;
        let limit = caller.limits.max_sessions;
        let start = || self.driven().start(holder, session.as_ref(), limit);
        // A start sent to a machine that went quiet holds up this daemon's
        // stop, and a read does not: ask such a machine what it runs first.
        if matches!(target, Target::Peer(_)) || start().is_err() {
            // Those that ended may still be counted.
            let seen = self.driven().seen(Some(holder));
            let running = self.running_of(&seen.sessions).await?;
            self.driven().prune(&seen, &running);
            start().map_err(|asked| Refusal::Sessions {
                holder: holder.clone(),
                limit: limit.unwrap_or(u32::MAX),
                asked,
            })?;
        }
        self.prune_ended();
        Ok(driven::Admitted {
            driven: &self.driven,
            holder: holder.clone(),
            session,
            started: None,
            _alone: alone,
        })
    }

    fn driven(&self) -> MutexGuard<'_, driven::Driven> {
        self.driven.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Drops the ended sessions of every holder in the background, so that
    /// one that never calls again, as a stdio server that exited, leaves
    /// nothing behind, and no holder waits on another's machines. One prune
    /// runs at a time.
    fn prune_ended(&self) {
        let seen = self.driven().seen(None);
        if seen.sessions.is_empty() || self.pruning.swap(true, Ordering::AcqRel) {
            return;
        }
        // The one core, which every call runs through: [`shared`] alone
        // builds one, so `self` is it, held for the task's life.
        let core = shared();
        debug_assert!(std::ptr::eq(self, core), "the one session-control core");
        tokio::spawn(async move {
            let _pruning = driven::Pruning(&core.pruning);
            // A list that fails prunes nothing; the next admission tries
            // again.
            if let Ok(running) = core.running_of(&seen.sessions).await {
                core.driven().prune(&seen, &running);
            }
        });
    }

    /// Which of `driven` still run a turn: this machine's as its job list
    /// says, another machine's as that machine's says, or all of a machine
    /// that cannot be asked now, which so keep counting. A machine no
    /// longer linked runs none of them, as none can be driven again. Fails
    /// once this daemon stops, so that no start it admits is still sent.
    async fn running_of(
        &self,
        driven: &HashSet<Addressed>,
    ) -> Result<HashSet<Addressed>, ControlError> {
        let in_progress = |jobs: Vec<JobSummary>| -> HashSet<SessionId> {
            jobs.into_iter()
                .filter(|job| job.state.in_progress())
                .filter_map(|job| job.session)
                .collect()
        };
        // Those of linked machine `at`, or of this one.
        let on = |at: Option<&DaemonId>| -> Vec<SessionId> {
            let on = driven.iter().filter_map(|session| match session {
                Addressed::Here(id) => at.is_none().then(|| SessionId::new(id.as_str())),
                Addressed::There(there) => {
                    (at == Some(&there.machine)).then(|| there.session.clone())
                }
            });
            on.collect()
        };
        let here = in_progress(Reached::Local(&self.daemon).jobs_of(on(None)).await?);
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
                let jobs = self.running_on(machine, on(Some(machine))).await?;
                let running = jobs.map(in_progress);
                Ok::<_, ControlError>((machine, running))
            }))
            .await
            .into_iter()
            .collect::<Result<_, _>>()?;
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

    /// Linked machine `machine`'s jobs of `sessions`, none once it is no longer
    /// linked, or `None` while it cannot be asked. Fails only as this daemon stops.
    async fn running_on(
        &self,
        machine: &DaemonId,
        sessions: Vec<SessionId>,
    ) -> Result<Option<Vec<JobSummary>>, ControlError> {
        let Some(reach) = MeshReach::get() else {
            return Ok(None);
        };
        let Some(peer) = reach.links.find(machine.as_str()) else {
            return Ok(Some(Vec::new()));
        };
        let Ok(reached) = self.reached(&Target::Peer(peer)) else {
            return Ok(None);
        };
        match reached.jobs_of(sessions).await {
            Ok(jobs) => Ok(Some(jobs)),
            Err(ControlError::Stopping) => Err(ControlError::Stopping),
            Err(_) => Ok(None),
        }
    }

    /// The workspace of the session `at` names, which must be one its
    /// daemon knows, in the caller's grant's workspaces. A session in a
    /// worktree is in them when its project is.
    async fn reach_session(&self, caller: &Caller, at: &Routed) -> Result<PathBuf, ControlError> {
        let reached = self.reached(&at.target)?;
        reach_session_on(&reached, &at.target.caller(caller), &at.session).await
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
            .filter(|(name, _)| !rho_sessions::caller_context::ENV_NAMES.contains(name))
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

/// What a prompt does in a session with a turn under way.
#[derive(Clone, Copy)]
enum WhenBusy<'a> {
    /// The daemon refuses it as busy.
    Refuse,
    /// It waits in the session's queue for a turn of its own.
    Queue,
    /// The daemon at the end of this link saves it, for the turn to read or
    /// for one of its own.
    JoinOrQueue(&'a rho_daemon_link::daemon_client::Link),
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
    let jobs = daemon.jobs_of([session.clone()]).await?;
    if let Some(job) = jobs
        .iter()
        .find(|job| job.session.as_ref() == Some(session))
    {
        return Ok(Place {
            workspace: job.workspace.clone(),
            project: job.project().to_path_buf(),
        });
    }
    let saved = catalog::find(daemon, session).await?;
    let place = saved.map(|(_, cwd)| Place {
        workspace: cwd.clone(),
        project: cwd,
    });
    place.ok_or_else(|| {
        let shown = Routed {
            target: daemon.target(),
            session: session.clone(),
        };
        ControlError::UnknownSession(shown.shown())
    })
}

/// `waited`, with its turn's place in line while it is `queued`, which the
/// daemon's job list knows and the session's events do not. A list that
/// fails leaves the place out rather than failing the wait.
async fn placed(daemon: &Reached<'_>, mut waited: WaitResult) -> WaitResult {
    if waited.state != JobState::Queued {
        return waited;
    }
    match daemon.jobs_of([waited.session.clone()]).await {
        Ok(jobs) => waited.queue = session_job(jobs, &waited.session).and_then(|job| job.queue),
        Err(error) => {
            tracing::warn!(target: "rho_coding_agent::app::session_control", %error, session = %waited.session, "could not read a queued turn's place; waiting without it");
        }
    }
    waited
}

/// The job that writes `session`.
fn session_job(jobs: Vec<JobSummary>, session: &SessionId) -> Option<JobSummary> {
    jobs.into_iter()
        .find(|job| job.kind == JobKind::Session && job.session.as_ref() == Some(session))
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

/// `path`, which must be absolute: a workspace on this machine.
fn absolute(path: &Path) -> Result<&Path, ControlError> {
    if !path.is_absolute() {
        return Err(ControlError::Invalid(format!(
            "{} is not an absolute path",
            path.display()
        )));
    }
    Ok(path)
}

/// `path`, which `caller` names, as [`resolved`] has it, if the workspace of
/// the caller's tools takes it.
fn canonical(caller: &Caller, path: &Path) -> Result<PathBuf, ControlError> {
    if let Some(workspace) = &caller.tool_workspace {
        workspace
            .resolve(absolute(path)?)
            .map_err(|error| ControlError::Invalid(error.to_string()))?;
    }
    resolved(path)
}

/// `path` resolved through symlinks, as the daemon records workspaces.
fn resolved(path: &Path) -> Result<PathBuf, ControlError> {
    match absolute(path)?.canonicalize() {
        Ok(resolved) if resolved.is_dir() => Ok(resolved),
        Ok(_) => Err(ControlError::Invalid(format!(
            "{} is not a directory",
            path.display()
        ))),
        Err(error) => Err(ControlError::Invalid(format!(
            "{}: {error}",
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
