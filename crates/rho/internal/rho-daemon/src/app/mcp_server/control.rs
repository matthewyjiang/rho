//! How `rho mcp serve` reaches session control: it sends every call to its
//! daemon's `rho/session_control/act`, which runs it through the core the
//! daemon's sessions run their `sessions` tool through
//! (`app::session_control`). The server decides who calls and what it may
//! do (its transport's grant, narrowed by the call's caller context, and
//! its `--max-sessions` and `--max-depth`) and the daemon holds the call to
//! them, counting each holder's sessions in one table across every server.
//!
//! A call may start the daemon when none runs, as any client does. A check
//! nobody's call asked for, as before a webhook POST or for a hub's watch,
//! reaches only a daemon already running ([`DaemonControl::running_only`]),
//! so it never starts one a person stopped. A daemon from before
//! `rho/session_control/act` is told apart by its hello and refused with
//! what to do ([`ActError::Outdated`]).

use std::sync::Arc;

use rho_protocol::{
    methods::SessionControlAct, Client, ClientError, ControlFailureKind, DaemonFeature,
    SessionControlActParams, SessionControlFailure, SessionId,
};
use serde_json::{Map, Value};

use super::lasts::{denies, lasts_of, Lasts};
use crate::app::session_control::{messaged, unanswered, ControlError, OutsideCaller, Reach};
use rho_daemon_link::daemon::ConnectAs;
use rho_daemon_link::daemon_client::{Daemon, DaemonError};
use rho_sessions::session::command::Action;

/// The daemon's session control, as one call reaches it.
#[derive(Clone)]
pub struct DaemonControl {
    /// The daemon as this handle's calls reach it.
    daemon: Arc<Daemon>,
    /// The daemon only while it runs, which [`Self::running_only`] asks.
    running: Arc<Daemon>,
    reach: Reach,
}

/// Why a call through the daemon failed. Its `Display` is what the caller
/// sees.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ActError {
    /// The daemon refused the call, or ran it and it failed: `message` is
    /// the core's own, as the `sessions` tool reads it.
    #[error("{message}")]
    Failed {
        kind: ControlFailureKind,
        message: String,
    },
    /// The daemon predates `rho/session_control/act`.
    #[error(
        "the rho daemon predates this server: it does not name the `control_act` feature, which `rho mcp serve` sends every call through; if the update replaced the daemon's executable, the daemon switches to it by itself once nothing runs on it (`rho daemon status` shows `upgrade pending` until then), and calls work again; otherwise, or to switch now, run `rho daemon restart` from the new rho, which interrupts running turns"
    )]
    Outdated,
    /// The call could not go to the daemon: none could be reached, or the
    /// connection failed under it. Boxed to keep every error that carries
    /// this one small.
    #[error(transparent)]
    Daemon(Box<DaemonError>),
}

impl From<DaemonError> for ActError {
    fn from(error: DaemonError) -> Self {
        Self::Daemon(Box::new(error))
    }
}

impl ActError {
    /// Whether calling again could change the error ([`lasts_of`]); a
    /// daemon restarts.
    pub(crate) fn lasts(&self) -> Lasts {
        match self {
            Self::Failed { kind, .. } => lasts_of(*kind),
            Self::Outdated | Self::Daemon(_) => Lasts::ForNow,
        }
    }

    /// This error of a call that sent `session` a message: one that leaves
    /// unknown whether the message arrived says so.
    fn of_message_to(self, session: SessionId) -> Self {
        let why = match &self {
            Self::Daemon(error) => match &**error {
                DaemonError::Request(error) if unanswered(error) => error.to_string(),
                DaemonError::Request(_) | DaemonError::Unreachable(_) => return self,
            },
            Self::Failed { .. } | Self::Outdated => return self,
        };
        let error = ControlError::MaybeSent {
            session,
            why,
            kind: ControlFailureKind::Daemon,
        };
        Self::Failed {
            kind: error.kind(),
            message: error.to_string(),
        }
    }

    /// Whether a check that failed so never passes again ([`denies`]).
    pub(crate) fn denies(&self) -> bool {
        match self {
            Self::Failed { kind, .. } => denies(*kind),
            Self::Outdated | Self::Daemon(_) => false,
        }
    }
}

impl DaemonControl {
    /// Session control through this rho home's daemon, which a call starts
    /// when none runs.
    #[expect(
        clippy::new_without_default,
        reason = "a caller names the handle that may start a daemon"
    )]
    pub fn new() -> Self {
        let reach = Reach::StartIfNeeded;
        Self {
            daemon: Arc::new(Daemon::reaching(reach, ConnectAs::Agent)),
            running: Arc::new(Daemon::reaching(Reach::Running, ConnectAs::Agent)),
            reach,
        }
    }

    /// Session control through the daemon this process is, over its own
    /// socket as an agent, as its sessions' `sessions` tool reaches it. It
    /// starts none, which a call that comes as the daemon stops would.
    pub(crate) fn within_daemon() -> Self {
        Self::new().running_only()
    }

    /// Whether a call may start the daemon.
    pub(crate) fn reach(&self) -> Reach {
        self.reach
    }

    /// This handle, asking only a daemon already running: for a check
    /// nobody's call asked for.
    pub(crate) fn running_only(&self) -> Self {
        Self {
            daemon: self.running.clone(),
            running: self.running.clone(),
            reach: Reach::Running,
        }
    }

    /// Runs `action` with `arguments` for `caller` and returns its result
    /// as JSON.
    pub(crate) async fn call(
        &self,
        caller: &OutsideCaller,
        action: Action,
        arguments: Map<String, Value>,
    ) -> Result<Value, ActError> {
        let messaged = messaged(action, &arguments);
        let params = caller.params(action, arguments);
        let acted = self.act(&params).await.map_err(|error| match messaged {
            Some(session) => error.of_message_to(session),
            None => error,
        });
        acted?.ok_or_else(|| ActError::Failed {
            kind: ControlFailureKind::Daemon,
            message: "the rho daemon answered the call without its result".to_owned(),
        })
    }

    /// Checks `action` with `arguments` for `caller` as the core would
    /// before it acts, running nothing.
    pub(crate) async fn check(
        &self,
        caller: &OutsideCaller,
        action: Action,
        arguments: Map<String, Value>,
    ) -> Result<(), ActError> {
        let params = caller.params(action, arguments).checking_only();
        self.act(&params).await.map(drop)
    }

    async fn act(&self, params: &SessionControlActParams) -> Result<Option<Value>, ActError> {
        let link = self.daemon.link().await.map_err(DaemonError::from)?;
        act_on(link.client(), params).await
    }
}

/// Sends `params` to the daemon `client` reached: its result, absent for a
/// check.
async fn act_on(
    client: &Client,
    params: &SessionControlActParams,
) -> Result<Option<Value>, ActError> {
    if !client
        .daemon_features()
        .contains(&DaemonFeature::ControlAct)
    {
        return Err(ActError::Outdated);
    }
    let error = match client.request::<SessionControlAct>(params).await {
        Ok(answered) => return Ok(answered.result),
        Err(error) => error,
    };
    let failure = match &error {
        ClientError::Rpc { error, .. } => {
            SessionControlFailure::of(error).map(|failure| (failure.kind, error.message.clone()))
        }
        _ => None,
    };
    Err(match failure {
        Some((kind, message)) => ActError::Failed { kind, message },
        None => DaemonError::from(error).into(),
    })
}

#[cfg(test)]
#[path = "control_tests.rs"]
mod tests;
