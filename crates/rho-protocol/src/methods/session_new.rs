//! What a client may ask of a new session beyond [`SessionNewParams`]
//! ([`SessionNewQuery`]).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::SessionNewParams;

/// What [`super::SESSION_NEW`]'s params carry: [`SessionNewParams`], flat, and
/// what that struct cannot take in a protocol minor. A client that sends
/// only [`SessionNewParams`] opens a session on the runtime its `agent`
/// names, rho's own loop by default; one that sends this type asks with
/// [`super::SessionNewQueried`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add runtime, runtime_options, permission_mode and unattended to SessionNewParams and remove SessionNewQuery, SessionNewQueried and Service::new_session_query.
///
/// `SessionNewParams` has only public fields and is not
/// `#[non_exhaustive]`, so a field is a major change. Until then the schema
/// publishes [`super::SESSION_NEW`]'s params as this type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionNewQuery {
    #[serde(flatten)]
    pub params: SessionNewParams,
    /// What runs the session's turns ([`super::RUNTIME_LIST`] lists them).
    /// `rho` runs the agent `params` names on rho's own loop. Another
    /// runtime runs the session as its built-in agent, whose id is the
    /// runtime's name, when `params` names none, and `claude-cli` also as
    /// an agent of rho's that can run there
    /// ([`super::AgentInfo::runtimes`]). An agent that cannot run on the
    /// runtime is [`crate::ErrorCode::InvalidParams`], whose message says
    /// why. Absent, the agent `params` names runs on its own runtime. An
    /// agent of the user's whose runtime is not rho never runs a session:
    /// [`crate::ErrorCode::AgentNotForSessions`]. A value this daemon does
    /// not know is [`crate::ErrorCode::InvalidParams`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<super::AgentRuntime>,
    /// The session on another machine whose turn starts this one, for a
    /// session a linked machine starts through session control: what
    /// `params.parent` names for a session of this daemon. The daemon
    /// takes it only from the linked machine it names
    /// ([`crate::Caller::bridge_peer`]), refusing one that names another
    /// machine with [`crate::ErrorCode::InvalidParams`], and records it as
    /// the new session's [`super::JobSummary::parent_address`] and
    /// [`super::DetailedSessionSummary::parent_address`]. A daemon that
    /// does not name [`super::DaemonFeature::Mesh`] ignores it.
    ///
    /// NEXT_MAJOR(rho-protocol): fold started_by into SessionNewParams::parent as a SessionAddress and remove SessionNewQuery::started_by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by: Option<super::SessionAddress>,
    /// The linked machine whose call starts this session with no session
    /// of its own, as an outside agent's call there does: what
    /// [`Self::started_by`] names for a session's call, and never sent
    /// with it. The daemon takes it only from the linked machine it names
    /// ([`crate::Caller::bridge_peer`]), refusing one that names another
    /// machine, or comes with `started_by`, with
    /// [`crate::ErrorCode::InvalidParams`], and records it as the new
    /// session's [`super::JobSummary::started_by_machine`] and
    /// [`super::DetailedSessionSummary::started_by_machine`]. A daemon that
    /// does not name [`super::DaemonFeature::MachineStarter`] ignores it.
    ///
    /// NEXT_MAJOR(rho-protocol): name a session's starter with one field that is a session address or a machine, and remove SessionNewQuery::started_by_machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by_machine: Option<super::MachineStarter>,
    /// Options the runtime's agent opens the session with, by the id of
    /// one of its ACP select config options, such as Devin's `platform`:
    /// one of [`super::RuntimeInfo::options`]. An option left out keeps the
    /// agent's own default. The session keeps them and sets them as each
    /// turn starts its agent; [`super::SessionChange::RuntimeOptions`]
    /// replaces them until a turn's prompt first reaches its agent.
    ///
    /// Options on rho's own loop, the option the runtime's model is (choose
    /// it with [`super::SessionChange::Model`]), or, once the daemon has seen
    /// the runtime's options, one of the agent's model or mode category
    /// (set the mode with [`super::SessionChange::PermissionMode`]) or an
    /// option its agent does not offer, are
    /// [`crate::ErrorCode::InvalidParams`], naming the option. Values are
    /// the first turn's to check, against what the agent offers then: a
    /// turn whose agent does not take an option or its value fails before
    /// its prompt, naming the values it takes when the value is the
    /// problem, and leaves them to change. A
    /// daemon that does not name [`super::DaemonFeature::RuntimeOptions`]
    /// ignores them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub runtime_options: BTreeMap<String, String>,
    /// The permission mode the session opens in, in place of the one its
    /// config or its starter's choice would give it
    /// ([`super::SessionChange::StartedSessionPermissionMode`]); absent,
    /// that one. Checked as [`super::SessionChange::PermissionMode`] is on
    /// an open session: a mode its runtime does not take, such as one
    /// stricter than Bypass on Devin, is
    /// [`crate::ErrorCode::PermissionModeUnsupported`] naming the modes it
    /// takes ([`super::RuntimeInfo::permission_modes`] lists them first),
    /// [`crate::ErrorCode::SessionOpenFailed`] from a daemon of an earlier
    /// minor, as is the config's mode when it names none, and one more
    /// permissive
    /// than its grant allows ([`super::SessionGrant::max_permission_mode`],
    /// as a linked machine's grant caps it) is
    /// [`crate::ErrorCode::InvalidParams`]. A linked machine, which changes
    /// no session's mode, opens one only in a mode no more permissive than
    /// the session would open in without it; a looser one is
    /// [`crate::ErrorCode::InvalidParams`], and one the session's runtime
    /// does not take is [`crate::ErrorCode::SessionOpenFailed`], once the
    /// session opened in its config's mode, which the runtime must take. A
    /// refused open leaves no session, nor a worktree added for it.
    /// A daemon that does not name
    /// [`super::DaemonFeature::NewSessionPermissionMode`]
    /// ignores it and opens the session in that other mode, which the
    /// answer's options show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<super::PermissionMode>,
    /// The repositories a [`SessionNewParams::worktree`] session gets a
    /// worktree of beside the one `cwd` is in, each by the absolute path of
    /// its top, or of a worktree of it. For a `cwd` in no git repository, all
    /// of them, where one it holds, up to two folders below it, may also be
    /// named by its folder relative to `cwd` with `/` between parts; empty,
    /// the one it holds.
    ///
    /// All are on one new branch, under one new folder, which
    /// [`super::SessionNewResponse::worktree`] names: one named relative to
    /// `cwd` at its place there, any other under its folder's name. The
    /// session works in the folder, or, for a `cwd` in a repository, at its
    /// place in that one's worktree, with the others as added directories.
    /// All are added or none.
    ///
    /// A path that is not the top of a repository or that names another
    /// computer, a name `cwd` does not hold, none for a `cwd` that holds
    /// several (the message names them), two checkouts of one repository, two
    /// at one place in the folder or one inside the other, or names without
    /// `worktree`, is [`crate::ErrorCode::InvalidParams`]. A daemon that does
    /// not name [`super::DaemonFeature::RepoWorktrees`] ignores it, and one
    /// that does not name [`super::DaemonFeature::RepoWorktreesByPath`]
    /// refuses a path.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worktree_repos: Vec<String>,
    /// Whether nobody is there to see a warning as the session opens, as
    /// for `rho run --detach`, or the client shows none. The session then
    /// does not open while a hook that blocks tools may be missing
    /// ([`super::MissingHook::may_block`]):
    /// [`crate::ErrorCode::SessionOpenFailed`], naming the file and the
    /// entry. A session another session starts follows its starter instead.
    /// A daemon of an earlier minor ignores it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unattended: bool,
}

impl SessionNewQuery {
    /// `params` on `runtime`, `None` for the runtime `params.agent` names.
    pub fn new(params: SessionNewParams, runtime: Option<super::AgentRuntime>) -> Self {
        Self {
            params,
            runtime,
            started_by: None,
            started_by_machine: None,
            runtime_options: BTreeMap::new(),
            permission_mode: None,
            worktree_repos: Vec::new(),
            unattended: false,
        }
    }

    /// The query, with nobody there ([`Self::unattended`]).
    #[must_use]
    pub fn unattended(self) -> Self {
        Self {
            unattended: true,
            ..self
        }
    }

    /// The query, opening the session in `mode` ([`Self::permission_mode`]).
    #[must_use]
    pub fn permission_mode(self, mode: super::PermissionMode) -> Self {
        Self {
            permission_mode: Some(mode),
            ..self
        }
    }

    /// The query, its runtime's agent opening the session with `options`
    /// ([`Self::runtime_options`]).
    #[must_use]
    pub fn runtime_options(self, options: BTreeMap<String, String>) -> Self {
        Self {
            runtime_options: options,
            ..self
        }
    }

    /// The query, started by `machine`, a linked machine with no session of
    /// its own in the call ([`Self::started_by_machine`]).
    #[must_use]
    pub fn started_by_machine(self, machine: super::MachineStarter) -> Self {
        Self {
            started_by_machine: Some(machine),
            ..self
        }
    }

    /// The query, started by `started_by`, a session of another machine
    /// ([`Self::started_by`]).
    #[must_use]
    pub fn started_by(self, started_by: super::SessionAddress) -> Self {
        Self {
            started_by: Some(started_by),
            ..self
        }
    }
}

impl From<SessionNewParams> for SessionNewQuery {
    fn from(params: SessionNewParams) -> Self {
        Self::new(params, /*runtime*/ None)
    }
}
