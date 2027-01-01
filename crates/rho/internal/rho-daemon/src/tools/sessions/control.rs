//! The `sessions` tool's control actions (#1714): `list`, `new`, `prompt`,
//! `steer`, `cancel`, `wait`, and `read` of a session the daemon hosts, or
//! a linked machine's daemon does, and `answer` to a question a session
//! this one started asks. A thin adapter
//! over the session-control core (`app::session_control`), which `rho mcp
//! serve` adapts too, so both answer the same call the same way under one
//! policy. Its `answer` answers as this session, which the daemon holds to
//! the sessions it started; `rho mcp serve`'s answers as an agent outside
//! any session.
//!
//! The caller is this session's agent: its own holder, at the depth and
//! within the scope its environment carries (`rho_sessions::caller_context`), and
//! a session it starts records this one as its parent. The core checks a
//! call before anyone is asked to approve it; acting calls then ask for the
//! session-control capability naming the action, the session, its workspace,
//! the text sent, and for a session it starts, how it runs. Watching calls
//! ask for the read of the session store that searching history asks for,
//! since they show other sessions' transcripts. The core reaches only a
//! daemon already running: a tool call never starts one. An approval of a
//! call on another machine names it: a session by its qualified id,
//! `<machine>:<id>`, and a workspace as `@<machine>:<path>`.

use std::{
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use rho_protocol::{SessionId, TriggerTarget};
use rho_sdk::{
    tool::{OperationKind, PreparedToolInvocation, ToolError, ToolErrorKind, ToolMetadata},
    CapabilityRequest, CapabilitySource, PathScope, SessionControlAction, SessionControlTarget,
};
use serde_json::{json, Map, Value};

use crate::app::session_control::{self, ActedOn, ControlError};
use rho_sessions::app::session_policy::{Caller, Limits, DAEMON_MAX_SESSIONS};
use rho_sessions::session::command::{Action, Ran};
use rho_sessions::{
    app::{agent_concurrency::AgentConcurrency, peer_sessions::PeerInbox},
    caller_context::{Access, CallerContext},
    session_environment::SessionEnvironment,
};

/// A call of a core action: the action and its arguments, `action` removed.
pub(super) struct Call {
    action: Action,
    pub(super) handoff: Option<String>,
    arguments: Map<String, Value>,
}

/// What a channel's session may ask of the work it had started.
pub(super) enum OpenWork {
    List,
    Cancel { session: String },
}

impl Call {
    /// The call as a channel's session may make it; `None` if it may not.
    pub(super) fn on_open_work(&self) -> Option<OpenWork> {
        match self.action {
            Action::List => Some(OpenWork::List),
            Action::Cancel => {
                let session = self.arguments.get("session")?.as_str()?.to_owned();
                Some(OpenWork::Cancel { session })
            }
            Action::Read
            | Action::New
            | Action::Prompt
            | Action::Steer
            | Action::Wait
            | Action::Done
            | Action::Answer => None,
        }
    }

    /// The core call `arguments` make, if their action is the core's: every
    /// action but `search` and `recall`, and `read` without an `anchor`,
    /// which reads saved history instead.
    pub(super) fn parse(arguments: &Value) -> Option<Self> {
        let super::Route::Control(action) = super::Route::of(arguments)? else {
            return None;
        };
        let mut arguments = arguments.as_object()?.clone();
        arguments.remove("action");
        Some(Self {
            action,
            arguments,
            handoff: None,
        })
    }

    /// What the call shows before it runs, from its arguments alone.
    pub(super) fn start_metadata(&self) -> ToolMetadata {
        let named = |key| self.arguments.get(key).and_then(Value::as_str);
        metadata(
            self.action,
            named("machine"),
            named("session"),
            named("workspace").map(Path::new),
        )
    }
}

/// The operation acting calls report, beside reads.
const CONTROL_OPERATION: &str = "session control";

/// What caps how many sessions each calling session may have running
/// through the tool.
enum SessionCap {
    /// In the daemon: [`DAEMON_MAX_SESSIONS`], or nothing while its agent
    /// budget has no cap.
    AgentBudget(AgentConcurrency),
    /// Elsewhere: the first calling session's `agent_concurrency`.
    Fixed(Option<NonZeroUsize>),
}

static SESSION_CAP: OnceLock<SessionCap> = OnceLock::new();

/// Leaves the turns of each session's sessions to queue in `budget`, the
/// daemon's shared agent budget, capping them only at the tripwire
/// [`DAEMON_MAX_SESSIONS`], and not at all while `budget` has no cap. The
/// daemon calls it as it starts, before any session's tool calls.
pub(crate) fn queue_in_agent_budget(budget: AgentConcurrency) {
    // One daemon per process; a second one (in tests) finds the cap set.
    let _ = SESSION_CAP.set(SessionCap::AgentBudget(budget));
}

/// The cap each calling session is held to now, `None` for no cap. A process
/// other than the daemon sets it on first use to the calling session's
/// `agent_concurrency`.
fn session_cap(agent_concurrency: Option<NonZeroUsize>) -> Option<u32> {
    match SESSION_CAP.get_or_init(|| SessionCap::Fixed(agent_concurrency)) {
        SessionCap::AgentBudget(budget) => budget.total_limit().map(|_| DAEMON_MAX_SESSIONS),
        SessionCap::Fixed(cap) => cap.map(|cap| u32::try_from(cap.get()).unwrap_or(u32::MAX)),
    }
}

/// The limits a calling session is held to: [`session_cap`]'s, and sessions no
/// deeper than `max_depth`.
pub(super) fn limits(agent_concurrency: Option<NonZeroUsize>, max_depth: u32) -> Limits {
    Limits {
        max_sessions: session_cap(agent_concurrency),
        max_depth,
    }
}

/// Checks `call` from `session`, whose children see `environment`, and
/// prepares it. Acting calls ask for approval of what the check found;
/// watching calls read other sessions' transcripts, so they ask for the
/// read of the session store `root` that searching history asks for. A
/// session with an inbox, `peers`, is told of the turns its `new` and
/// `prompt` start (see `app::peer_sessions`). The session is held to `limits`. A
/// folder `call` names follows the rules of `workspace`, the session's.
pub(super) async fn prepare<'a>(
    call: Call,
    session: &str,
    limits: Limits,
    peers: Option<PeerInbox>,
    environment: &SessionEnvironment,
    root: &Result<PathBuf, String>,
    workspace: Option<&rho_sdk::Workspace>,
) -> Result<PreparedToolInvocation<'a>, ToolError> {
    let caller = Caller {
        told: peers,
        tool_workspace: workspace.cloned(),
        ..caller(SessionId::new(session), environment, limits)?
    };
    let Call {
        action,
        arguments,
        handoff,
    } = call;
    let core = session_control::shared();
    let checked = core
        .check(&caller, action, arguments)
        .await
        .map_err(tool_error)?;
    if handoff.is_some()
        && (checked.remote()
            || !checked
                .acted_on()
                .and_then(|target| target.session.as_ref())
                .is_some_and(|target| {
                    caller
                        .told
                        .as_ref()
                        .is_some_and(|inbox| inbox.can_hand_back(target.as_str()))
                }))
    {
        return Err(ToolError::new(ToolErrorKind::InvalidArguments, "quiet_handoff needs the sole blocked session that woke this lead; use prompt for ordinary follow-up"));
    }
    let (capability, metadata) = match checked.acted_on() {
        None => {
            let root = root
                .clone()
                .map_err(|message| ToolError::new(ToolErrorKind::Execution, message))?;
            (
                CapabilityRequest::read_path(root, PathScope::UnrestrictedFilesystem, source()),
                metadata(action, None, None, None),
            )
        }
        Some(acted_on) => (
            capability(acted_on)?,
            metadata(
                action,
                acted_on.machine.as_deref(),
                acted_on.session.as_ref().map(SessionId::as_str),
                Some(&acted_on.workspace),
            ),
        ),
    };
    Ok(PreparedToolInvocation::resource_aware(
        [],
        [capability],
        metadata,
        move |context| {
            Box::pin(async move {
                let run = core.run(&caller, checked);
                let Ran { result, news } = match action.needs() {
                    // A wait or read stops with the tool. An action runs to
                    // its end, so a session it opened is never left behind
                    // unreported, or uncounted against the caller's cap.
                    Access::Read => tokio::select! {
                        ran = run => ran,
                        () = context.cancellation().cancelled() => {
                            return Err(ToolError::new(ToolErrorKind::Cancelled, "cancelled"));
                        }
                    },
                    Access::Write => run.await,
                }
                .map_err(tool_error)?;
                if let (Some(inbox), Some(call)) = (&caller.told, handoff) {
                    inbox.resumed(call);
                }
                Ok(rho_sessions::tools::session_call::answer::output(
                    action, result, news,
                ))
            })
        },
    ))
}

/// `session`'s agent, whose children see `environment`, held to `limits`.
pub(super) fn caller(
    session: SessionId,
    environment: &SessionEnvironment,
    limits: Limits,
) -> Result<Caller, ToolError> {
    let ambient = environment.current();
    let context = CallerContext::from_env(|name| ambient.read_os(name))
        .map_err(|error| ToolError::new(ToolErrorKind::Execution, format!("{error:#}")))?;
    Ok(Caller::session(
        session,
        &context,
        ambient.to_client(),
        limits,
    ))
}

/// What a trigger that sends `prompt` to `target` asks `session` to approve:
/// what this tool's `prompt` or `new` would, by the same rules. The rules
/// for triggers alone, and how deep a session may start one, are
/// `app::triggers`' (`Triggers::permit`), which its caller asked.
pub(in crate::tools) async fn trigger_target(
    session: &SessionId,
    environment: &SessionEnvironment,
    target: &TriggerTarget,
    prompt: &str,
) -> Result<SessionControlTarget, ToolError> {
    let limits = Limits {
        max_depth: u32::MAX,
        ..Limits::NONE
    };
    let caller = caller(session.clone(), environment, limits)?;
    let invalid = |message| ToolError::new(ToolErrorKind::InvalidArguments, message);
    let (action, arguments) = match target {
        TriggerTarget::Session { session } => (
            Action::Prompt,
            json!({"session": session, "prompt": prompt}),
        ),
        TriggerTarget::Workspace { path } => {
            (Action::New, json!({"workspace": path, "prompt": prompt}))
        }
        _ => return Err(invalid("this Rho does not know that kind of trigger")),
    };
    let Value::Object(arguments) = arguments else {
        unreachable!("both are objects")
    };
    let checked = session_control::shared()
        .check(&caller, action, arguments)
        .await
        .map_err(tool_error)?;
    match checked.acted_on() {
        Some(acted_on) if !checked.remote() => capability_target(acted_on),
        _ => Err(invalid("a trigger runs on this machine only")),
    }
}

/// What pausing or removing a trigger that sends to `target` asks `session`
/// to approve. It sends nothing, so it has no text; the request's purpose says
/// what is done. No session starts, so the folder may be gone.
pub(in crate::tools) async fn ended_trigger_target(
    session: &SessionId,
    environment: &SessionEnvironment,
    target: &TriggerTarget,
) -> Result<SessionControlTarget, ToolError> {
    let mut ended = if let TriggerTarget::Workspace { path } = target {
        let workspace = path.canonicalize().unwrap_or_else(|_| path.clone());
        SessionControlTarget::start(workspace, String::new())
    } else {
        // Checked as a prompt there would be, which is never empty.
        trigger_target(session, environment, target, "nothing").await?
    };
    ended.text = None;
    Ok(ended)
}

/// The tool as an approval names it.
fn source() -> CapabilitySource {
    CapabilitySource::built_in_tool(rho_sessions::session::search::TOOL_NAME)
}

/// What a person who allows a call on `acted_on` allows, for this call or, as
/// "Allow for session", for each like it.
fn capability(acted_on: &ActedOn) -> Result<CapabilityRequest, ToolError> {
    let request = CapabilityRequest::session_control(capability_target(acted_on)?, source());
    Ok(match &acted_on.setup {
        Some(setup) => request.with_purpose(setup),
        None => request,
    })
}

/// The capability target an approval names for `acted_on`, its workspace
/// named `@<machine>:<path>` on another machine: a relative path on every
/// system, whatever the machine's name, so a hook or classifier never takes
/// it for a folder of this machine's.
fn capability_target(acted_on: &ActedOn) -> Result<SessionControlTarget, ToolError> {
    let workspace = match &acted_on.machine {
        Some(machine) => PathBuf::from(format!("@{machine}:{}", acted_on.workspace.display())),
        None => acted_on.workspace.clone(),
    };
    let Some(session) = &acted_on.session else {
        return Ok(SessionControlTarget::start(
            workspace,
            acted_on.text.clone().unwrap_or_default(),
        ));
    };
    let action = match acted_on.action {
        Action::Prompt => SessionControlAction::Prompt,
        Action::Steer => SessionControlAction::Steer,
        Action::Done => SessionControlAction::Done,
        Action::Cancel => SessionControlAction::Cancel,
        Action::Answer => SessionControlAction::Answer,
        Action::New | Action::List | Action::Read | Action::Wait => {
            unreachable!("a target with a session is a prompt, steer, cancel, done, or answer")
        }
    };
    let session = rho_sdk::SessionId::from_string(session.as_str())
        .map_err(|_| ToolError::new(ToolErrorKind::InvalidArguments, "the session id is empty"))?;
    let on = SessionControlTarget::on(action, session, workspace);
    Ok(match &acted_on.text {
        Some(text) => on.with_text(text),
        None => on,
    })
}

/// What a call of `action` shows: a read for one that watches; for one
/// that acts, the session it acts on, and that session's workspace when
/// known on this machine, or the linked machine it starts one on.
fn metadata(
    action: Action,
    machine: Option<&str>,
    session: Option<&str>,
    workspace: Option<&Path>,
) -> ToolMetadata {
    if action.needs() == Access::Read {
        return ToolMetadata::new().operation(OperationKind::Read);
    }
    let mut metadata = ToolMetadata::new()
        .operation(OperationKind::Other(CONTROL_OPERATION.into()))
        .command_summary(match (session, machine) {
            (Some(session), _) => format!("{} session {session}", action.name()),
            (None, Some(machine)) => format!("{} session on {machine}", action.name()),
            (None, None) => format!("{} session", action.name()),
        });
    // Another machine's path is none of this one's.
    if let (Some(workspace), None) = (workspace, machine) {
        metadata = metadata.affected_path(workspace);
    }
    metadata
}

/// The tool's failure for `error`, whose text is what `rho mcp serve`
/// returns for it too.
pub(super) fn tool_error(error: ControlError) -> ToolError {
    let kind = match error {
        ControlError::Invalid(_) => ToolErrorKind::InvalidArguments,
        ControlError::Refused(_)
        | ControlError::UnknownSession(_)
        | ControlError::Folder(_)
        | ControlError::NotSteerable(_)
        | ControlError::NotTaken { .. }
        | ControlError::MaybeSent { .. }
        | ControlError::PeerConversationLimit { .. }
        | ControlError::Machine(_)
        | ControlError::Daemon(_)
        | ControlError::Stopping => ToolErrorKind::Execution,
    };
    ToolError::new(kind, error.to_string())
}

#[cfg(test)]
#[path = "control_tests.rs"]
mod tests;
