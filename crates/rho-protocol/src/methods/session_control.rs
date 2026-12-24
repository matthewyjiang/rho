//! Session control for a front end on the daemon's machine, as
//! `rho mcp serve` is: [`SESSION_CONTROL_ACT`] runs one call of the daemon's
//! session-control core, the one its sessions' `sessions` tool runs, for a
//! caller outside any session. The core reaches the daemon's sessions and,
//! over its links, the sessions of the machines linked with it, and counts
//! every holder's running sessions in one place, the daemon's.
//!
//! The daemon serves it on its own socket only: a connection the bridge
//! opened for a device is refused with [`crate::ErrorCode::LocalOnly`],
//! and one it opened for a linked machine with
//! [`crate::ErrorCode::NotForLinkedMachines`]. It trusts the holder and grant the
//! caller names, as it trusts any client of its socket, which is the same
//! user's process; the front end decides them, as from its bearer tokens.
//! A daemon serves it once it names [`super::DaemonFeature::ControlAct`].

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{ClientEnvironment, GrantWorkspaces, SessionGrant};

/// Run one session-control action for a caller outside any session.
pub const SESSION_CONTROL_ACT: &str = "rho/session_control/act";

/// Params of [`SESSION_CONTROL_ACT`]: who calls, what it may do, and the
/// action it asks for, with the action's arguments as the `sessions` tool
/// and `rho mcp serve` take them.
///
/// Unknown fields are refused: a newer front end's narrowing field must
/// fail at an older daemon rather than be dropped and widen the caller.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct SessionControlActParams {
    /// Whose call it is, as refusals name it and the session cap counts
    /// it: every call of one holder counts against one cap, whichever
    /// front end or process made it.
    pub holder: ControlHolder,
    /// The most the caller may do and the depth it calls from: its
    /// holder's grant narrowed by the scope of the session it calls from,
    /// if any. A session it starts runs one level deeper, within it.
    pub grant: SessionGrant,
    pub limits: ControlLimits,
    /// The environment the sessions it starts or prompts on this machine
    /// run with, as [`super::SessionNewParams::environment`]; the daemon
    /// sets the grant's variables in it.
    pub environment: ClientEnvironment,
    pub action: ControlAction,
    /// The action's arguments. One it does not take is
    /// [`crate::ErrorCode::SessionControlFailed`] of kind
    /// [`ControlFailureKind::Invalid`].
    pub arguments: Map<String, Value>,
    /// Only check the call, as the action would before it acts: the
    /// access, the workspaces, the machine, and that the session is one
    /// its daemon knows. Nothing runs, and the answer holds no result.
    #[serde(default, skip_serializing_if = "is_false")]
    pub check_only: bool,
}

impl SessionControlActParams {
    /// `holder`, with `grant` and `limits`, asking for `action` with
    /// `arguments`; the sessions it starts or prompts run with
    /// `environment`.
    pub fn new(
        holder: ControlHolder,
        grant: SessionGrant,
        limits: ControlLimits,
        environment: ClientEnvironment,
        action: ControlAction,
        arguments: Map<String, Value>,
    ) -> Self {
        Self {
            holder,
            grant,
            limits,
            environment,
            action,
            arguments,
            check_only: false,
        }
    }

    /// The same call, checked only ([`Self::check_only`]).
    pub fn checking_only(self) -> Self {
        Self {
            check_only: true,
            ..self
        }
    }
}

fn is_false(value: &bool) -> bool {
    !value
}

/// Who holds the grant a [`SESSION_CONTROL_ACT`] call names.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ControlHolder {
    /// A `rho mcp serve` over stdio, serving the person on this machine
    /// who started it, by the id it made for itself at startup: each such
    /// server is a holder of its own, with its own cap.
    Local {
        /// The id the server made for itself at startup, opaque to the
        /// daemon.
        server: String,
    },
    /// The holder of an MCP server token, by the token's name.
    Token {
        name: String,
        /// The machines linked with the daemon's that the token reaches,
        /// each in the folders named for it, and no other: absent, it
        /// reaches none. The grant's own workspaces are the daemon's
        /// machine's paths, which name nothing on another.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        machines: Vec<ControlMachine>,
    },
}

/// A machine linked with the daemon's that a [`ControlHolder::Token`]
/// reaches, and the folders it reaches there. That machine's grant to the
/// daemon's holds the call again there.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ControlMachine {
    /// The machine, by its link's name or its daemon's id.
    pub machine: String,
    /// The folders it reaches there, as that machine's paths.
    pub workspaces: GrantWorkspaces,
}

impl ControlMachine {
    pub fn new(machine: impl Into<String>, workspaces: GrantWorkspaces) -> Self {
        Self {
            machine: machine.into(),
            workspaces,
        }
    }
}

/// The caps a [`SESSION_CONTROL_ACT`] call is held to, its front end's.
/// Unknown fields are refused, as the params' are: a newer cap must not be
/// dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ControlLimits {
    /// How many sessions the holder may have running or queued at once,
    /// counting those it drives on every machine.
    pub max_sessions: u32,
    /// The deepest a session the call starts may run.
    pub max_depth: u32,
}

impl ControlLimits {
    pub fn new(max_sessions: u32, max_depth: u32) -> Self {
        Self {
            max_sessions,
            max_depth,
        }
    }
}

/// A session-control action, as the `sessions` tool and `rho mcp serve`
/// name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ControlAction {
    List,
    Read,
    New,
    Prompt,
    Steer,
    Cancel,
    Wait,
    Answer,
}

/// Result of [`SESSION_CONTROL_ACT`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionControlActResponse {
    /// What the action answered, as the `sessions` tool's result reads;
    /// absent for a call that was only checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
}

impl SessionControlActResponse {
    /// The answer of an action that ran, `result`.
    pub fn ran(result: Value) -> Self {
        Self {
            result: Some(result),
        }
    }

    /// The answer of a call that was only checked.
    pub fn checked() -> Self {
        Self { result: None }
    }
}

/// The `data` of [`crate::ErrorCode::SessionControlFailed`]: why the
/// action failed, as a front end tells a failure that lasts from one that
/// may pass. Its message is what the caller sees.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionControlFailure {
    pub kind: ControlFailureKind,
}

impl SessionControlFailure {
    pub fn new(kind: ControlFailureKind) -> Self {
        Self { kind }
    }

    /// The failure `error` carries, when it is a
    /// [`crate::ErrorCode::SessionControlFailed`] whose `data` this crate
    /// reads.
    pub fn of(error: &crate::RpcError) -> Option<Self> {
        if error.error_code() != Some(crate::ErrorCode::SessionControlFailed) {
            return None;
        }
        serde_json::from_value(error.data.clone()?).ok()
    }
}

/// Why a session-control action failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ControlFailureKind {
    /// The caller may not do it: its access, its workspaces, the depth or
    /// session budget. The message names the budget, the limit and the
    /// value asked for.
    Refused,
    /// No session of that id is known to its machine's daemon.
    UnknownSession,
    /// The arguments are not ones the action takes, or the call is not
    /// one it can make, such as an empty prompt.
    Invalid,
    /// A steer reached a session with no turn taking input.
    NotSteerable,
    /// The prompt would take a peer conversation past its budget.
    PeerConversationLimit,
    /// The call names a machine it may never reach: one not linked, or one
    /// its grant or its line of sessions keeps it from.
    MachineRefused,
    /// The machine it names cannot be reached now: asleep, unreachable,
    /// or slow to answer.
    MachineUnavailable,
    /// Another call reads the session, on the machine linked with the
    /// daemon's it is on, over their link, which one call reads at a time:
    /// asking again in a moment passes.
    Busy,
    /// The daemon could not do it, or failed under it.
    Daemon,
    /// A kind a newer daemon names.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[cfg(test)]
#[path = "session_control_tests.rs"]
mod tests;
