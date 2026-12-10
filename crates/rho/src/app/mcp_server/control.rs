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
    SessionControlActParams, SessionControlFailure,
};
use serde_json::{Map, Value};

use super::remotes::{control_lasts, Lasts};
use crate::{
    app::{
        daemon_client::{Daemon, DaemonError},
        session_control::{params_of, Action, Caller, ControlError, Reach},
    },
    daemon::ConnectAs,
};

/// The daemon's session control, as one call reaches it.
#[derive(Clone)]
pub(crate) struct DaemonControl {
    /// The daemon as this handle's calls reach it.
    daemon: Arc<Daemon>,
    /// The daemon only while it runs, which [`Self::running_only`] asks.
    running: Arc<Daemon>,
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
        "the rho daemon predates this server: it does not name the `control_act` feature, which `rho mcp serve` sends every call through; restart rho's daemon (`rho daemon restart`)"
    )]
    Outdated,
    /// The call could not go to the daemon: none could be reached, or the
    /// connection failed under it. Boxed, as the next one, to keep every
    /// error that carries this one small.
    #[error(transparent)]
    Daemon(Box<DaemonError>),
    /// The server could not make the call, as for a caller it cannot name.
    #[error(transparent)]
    Control(Box<ControlError>),
}

impl From<DaemonError> for ActError {
    fn from(error: DaemonError) -> Self {
        Self::Daemon(Box::new(error))
    }
}

impl From<ControlError> for ActError {
    fn from(error: ControlError) -> Self {
        Self::Control(Box::new(error))
    }
}

impl ActError {
    /// Whether calling again could change the error: not when the call was
    /// refused, named a machine it may never reach, or named a session the
    /// daemon does not know.
    pub(crate) fn lasts(&self) -> Lasts {
        match self {
            Self::Failed { kind, .. } => lasts_of(*kind),
            Self::Control(error) => control_lasts(error),
            // A daemon restarts.
            Self::Outdated | Self::Daemon(_) => Lasts::ForNow,
        }
    }

    /// Whether the call was refused, or named a session the daemon does not
    /// know: a check that fails so never passes again.
    pub(crate) fn denies(&self) -> bool {
        matches!(
            self,
            Self::Failed {
                kind: ControlFailureKind::Refused | ControlFailureKind::UnknownSession,
                ..
            }
        )
    }
}

impl DaemonControl {
    /// Session control through this rho home's daemon, which a call starts
    /// when none runs.
    pub(crate) fn new() -> Self {
        Self {
            daemon: Arc::new(Daemon::reaching(Reach::StartIfNeeded, ConnectAs::Agent)),
            running: Arc::new(Daemon::reaching(Reach::Running, ConnectAs::Agent)),
        }
    }

    /// This handle, asking only a daemon already running: for a check
    /// nobody's call asked for.
    pub(crate) fn running_only(&self) -> Self {
        Self {
            daemon: self.running.clone(),
            running: self.running.clone(),
        }
    }

    /// Runs `action` with `arguments` for `caller` and returns its result
    /// as JSON.
    pub(crate) async fn call(
        &self,
        caller: &Caller,
        action: Action,
        arguments: Map<String, Value>,
    ) -> Result<Value, ActError> {
        let params = params_of(caller, action, arguments)?;
        self.act(&params).await?.ok_or_else(|| ActError::Failed {
            kind: ControlFailureKind::Daemon,
            message: "the rho daemon answered the call without its result".to_owned(),
        })
    }

    /// Checks `action` with `arguments` for `caller` as the core would
    /// before it acts, running nothing.
    pub(crate) async fn check(
        &self,
        caller: &Caller,
        action: Action,
        arguments: Map<String, Value>,
    ) -> Result<(), ActError> {
        let params = params_of(caller, action, arguments)?.checking_only();
        self.act(&params).await.map(drop)
    }

    async fn act(&self, params: &SessionControlActParams) -> Result<Option<Value>, ActError> {
        let link = self.daemon.link().await.map_err(DaemonError::from)?;
        act_on(link.client(), params).await
    }
}

/// Whether calling again could change a failure of `kind`: not when the
/// call was refused, named a machine it may never reach, or named a session
/// its daemon does not know. The one place a failure's kind decides it.
pub(crate) fn lasts_of(kind: ControlFailureKind) -> Lasts {
    match kind {
        ControlFailureKind::Refused
        | ControlFailureKind::UnknownSession
        | ControlFailureKind::MachineRefused => Lasts::ForGood,
        // A link comes back up, a turn ends, a person prompts, a daemon
        // restarts; and a kind a newer daemon names may pass too.
        ControlFailureKind::Invalid
        | ControlFailureKind::NotSteerable
        | ControlFailureKind::PeerConversationLimit
        | ControlFailureKind::MachineUnavailable
        | ControlFailureKind::Daemon
        | ControlFailureKind::Unknown => Lasts::ForNow,
        // A kind of a later rho-protocol, which this build never reads.
        _ => Lasts::ForNow,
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
