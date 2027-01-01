//! `rho/session_control/act`: the daemon runs one call of its core for a
//! front end on its machine, as `rho mcp serve`, which sends it every call.
//! The call runs through the core the daemon's sessions' `sessions` tool
//! runs through ([`super::shared`]), with the daemon's links, so a holder's
//! session cap counts its sessions in one table whichever process called,
//! and `machine` and qualified session ids reach linked machines as they do
//! for a session's tool. The front end names who calls and what it may do;
//! the daemon trusts it as any client of its socket, which only a process
//! of its machine reaches (`rho_protocol::ControlService`).

use std::{collections::BTreeMap, ops::Deref};

use rho_protocol::{
    ControlAction, ControlHolder, ControlLimits, ControlMachine, ControlService, ErrorCode,
    RpcError, SessionControlActParams, SessionControlActResponse, SessionControlFailure,
};
use serde_json::{Map, Value};

use super::{shared, Action, Caller, ControlError, Grant, Holder, Limits, MachineReach};
use rho_other_agents::grant_limits::Workspaces;
use rho_sessions::caller_context::{Access, CallerContext, Scope};
use rho_sessions::workspace::{HooksSaid, ProjectTrust, TRUST_PROJECT_HOOKS_ENV};

/// What answers `rho/session_control/act` in the daemon.
pub(crate) struct FrontEnds;

impl ControlService for FrontEnds {
    async fn act(
        &self,
        params: SessionControlActParams,
    ) -> Result<SessionControlActResponse, RpcError> {
        act(params).await
    }
}

/// A grant an agent outside any session holds, as `rho mcp serve`'s
/// callers do: a stdio server's, or an MCP server token's, never a
/// session's, so `rho/session_control/act` takes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OutsideGrant {
    holder: OutsideHolder,
    grant: Grant,
}

/// Who holds an [`OutsideGrant`].
#[derive(Clone, Debug, PartialEq, Eq)]
enum OutsideHolder {
    /// A stdio server's caller, by the id the server made at startup.
    Local(String),
    /// An MCP server token's holder, by the token's name.
    Token(String),
}

impl OutsideGrant {
    /// Every workspace with `access`, and every linked machine, for the
    /// caller of stdio server `server`, the id its process made at startup.
    pub(crate) fn local(access: Access, server: String) -> Self {
        Self {
            holder: OutsideHolder::Local(server.clone()),
            grant: Grant::local(access, server),
        }
    }

    /// MCP server token `name`'s: `scope` on this machine, and `machines`,
    /// each with the folders it reaches there.
    pub(crate) fn token(
        name: String,
        scope: Scope,
        machines: BTreeMap<String, Workspaces>,
    ) -> Self {
        Self {
            holder: OutsideHolder::Token(name.clone()),
            grant: Grant {
                holder: Holder::Token(name),
                scope,
                machines: MachineReach::Named(machines),
            },
        }
    }

    /// The name of the token it is; `None` for a stdio server's caller.
    pub(crate) fn token_name(&self) -> Option<&str> {
        match &self.holder {
            OutsideHolder::Token(name) => Some(name),
            OutsideHolder::Local(_) => None,
        }
    }
}

/// A call's caller outside any session: an [`OutsideGrant`]'s holder, as
/// [`Caller::new`] narrows it. It reads as the [`Caller`] it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OutsideCaller {
    holder: OutsideHolder,
    caller: Caller,
}

impl OutsideCaller {
    /// [`Caller::new`], for an outside agent's `grant`.
    pub(crate) fn new(
        grant: OutsideGrant,
        context: &CallerContext,
        environment: rho_protocol::ClientEnvironment,
        limits: Limits,
    ) -> Self {
        Self {
            holder: grant.holder,
            caller: Caller::new(grant.grant, context, environment, limits),
        }
    }

    /// The caller of a call a hub forwarded: served on this machine only,
    /// never sent on over a link.
    pub(crate) fn here_only(mut self) -> Self {
        if let MachineReach::Named(_) = self.caller.grant.machines {
            self.caller.grant.machines = MachineReach::none();
        }
        self
    }

    /// The token it holds; `None` for a stdio server's caller.
    pub(crate) fn token(&self) -> Option<&str> {
        match &self.holder {
            OutsideHolder::Token(name) => Some(name),
            OutsideHolder::Local(_) => None,
        }
    }

    /// The params of its call of `action` with `arguments`, as a front end
    /// outside the daemon sends it; [`act`] reads them back as the same
    /// call.
    pub(crate) fn params(
        &self,
        action: Action,
        arguments: Map<String, Value>,
    ) -> SessionControlActParams {
        let caller = &self.caller;
        let holder = match &self.holder {
            OutsideHolder::Local(server) => ControlHolder::Local {
                server: server.clone(),
            },
            OutsideHolder::Token(name) => ControlHolder::Token {
                name: name.clone(),
                machines: wire_machines(&caller.grant.machines),
            },
        };
        let context = CallerContext {
            depth: caller.depth,
            scope: caller.grant.scope.clone(),
        };
        let Limits {
            max_sessions,
            max_depth,
        } = caller.limits;
        SessionControlActParams::new(
            holder,
            context.into(),
            // A front end outside the daemon always sets a cap; none would
            // travel as the highest, which no count passes.
            ControlLimits::new(max_sessions.unwrap_or(u32::MAX), max_depth),
            caller.environment.clone(),
            wire_action(action),
            arguments,
        )
    }
}

impl Deref for OutsideCaller {
    type Target = Caller;

    fn deref(&self) -> &Caller {
        &self.caller
    }
}

/// The machines a token reaches, as the wire names them; a token never
/// reaches every linked machine, so that names none.
fn wire_machines(machines: &MachineReach) -> Vec<ControlMachine> {
    match machines {
        MachineReach::Named(named) => named
            .iter()
            .map(|(machine, folders)| ControlMachine::new(machine.clone(), folders.clone().into()))
            .collect(),
        MachineReach::Scoped => Vec::new(),
    }
}

/// Runs, or with `check_only` only checks, the call `params` names.
async fn act(params: SessionControlActParams) -> Result<SessionControlActResponse, RpcError> {
    let SessionControlActParams {
        holder,
        grant,
        limits,
        environment,
        action,
        arguments,
        check_only,
        ..
    } = params;
    let (holder, machines) = holder_of(holder)?;
    let action = action_of(action)?;
    tracing::debug!(target: "rho_coding_agent::app::session_control::act",
        ?holder,
        ?machines,
        action = action.name(),
        check_only,
        "session control for a front end"
    );
    // The grant names the caller's scope already narrowed, and its depth,
    // which narrow nothing further.
    let context = CallerContext::from(grant);
    // The call goes on over the daemon's own connection, which knows the
    // hooks setting. A front end that may not says no, as it means to.
    let environment = match HooksSaid::of(&environment) {
        HooksSaid::Trust(ProjectTrust::Untrusted) | HooksSaid::Withheld => environment
            .into_iter()
            .chain([(TRUST_PROJECT_HOOKS_ENV.to_owned(), "0".to_owned())])
            .collect(),
        HooksSaid::Trust(ProjectTrust::Trusted) | HooksSaid::Nothing => environment,
    };
    let caller = Caller::new(
        Grant {
            holder,
            scope: context.scope,
            machines,
        },
        &CallerContext {
            depth: context.depth,
            scope: Scope::FULL,
        },
        environment,
        Limits {
            max_sessions: Some(limits.max_sessions),
            max_depth: limits.max_depth,
        },
    );
    let core = shared();
    let checked = core
        .check(&caller, action, arguments)
        .await
        .map_err(failed)?;
    if check_only {
        return Ok(SessionControlActResponse::checked());
    }
    let result = core.run(&caller, checked).await.map_err(failed)?.result;
    Ok(SessionControlActResponse::ran(result))
}

/// The holder `holder` names, and the machines it reaches: a stdio
/// server's caller every linked machine its scope reaches, a token only
/// those it names.
fn holder_of(holder: ControlHolder) -> Result<(Holder, MachineReach), RpcError> {
    match holder {
        ControlHolder::Local { server } => Ok((Holder::Local(server), MachineReach::Scoped)),
        ControlHolder::Token { name, machines } => {
            let mut named: BTreeMap<String, Workspaces> = BTreeMap::new();
            for ControlMachine {
                machine,
                workspaces,
                ..
            } in machines
            {
                let workspaces = Workspaces::from(workspaces);
                let either = match named.remove(&machine) {
                    Some(before) => before.union(&workspaces),
                    None => workspaces,
                };
                named.insert(machine, either);
            }
            Ok((Holder::Token(name), MachineReach::Named(named)))
        }
        // A holder of a newer protocol, which the params never read.
        _ => Err(RpcError::new(
            ErrorCode::InvalidParams,
            "a holder this daemon does not know",
        )),
    }
}

fn wire_action(action: Action) -> ControlAction {
    match action {
        Action::List => ControlAction::List,
        Action::Read => ControlAction::Read,
        Action::New => ControlAction::New,
        Action::Prompt => ControlAction::Prompt,
        Action::Steer => ControlAction::Steer,
        Action::Done => unreachable!("outside callers have no session of their own"),
        Action::Cancel => ControlAction::Cancel,
        Action::Wait => ControlAction::Wait,
        Action::Answer => ControlAction::Answer,
    }
}

fn action_of(action: ControlAction) -> Result<Action, RpcError> {
    match action {
        ControlAction::List => Ok(Action::List),
        ControlAction::Read => Ok(Action::Read),
        ControlAction::New => Ok(Action::New),
        ControlAction::Prompt => Ok(Action::Prompt),
        ControlAction::Steer => Ok(Action::Steer),
        ControlAction::Cancel => Ok(Action::Cancel),
        ControlAction::Wait => Ok(Action::Wait),
        ControlAction::Answer => Ok(Action::Answer),
        // An action of a newer protocol, which the params never read.
        _ => Err(RpcError::new(
            ErrorCode::InvalidParams,
            "an action this daemon does not know",
        )),
    }
}

/// The error a front end reads for `error`: its text as the caller sees
/// it, and its kind.
fn failed(error: ControlError) -> RpcError {
    let failure = SessionControlFailure::new(error.kind());
    let data = serde_json::to_value(failure).unwrap_or_default();
    RpcError::new(ErrorCode::SessionControlFailed, error.to_string()).with_data(data)
}
