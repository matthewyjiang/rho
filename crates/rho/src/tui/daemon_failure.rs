//! How the TUI asks the daemon for something, and why that failed.
//! `ClientError`'s own words name the protocol method and error code, for
//! logs and other clients; a person reads the daemon's reason alone. So the
//! TUI sends its requests with [`Link::ask`] and [`Daemon::ask`], which
//! `scripts/architecture.json` holds it to, and any failure may be shown.

use std::{fmt, sync::Arc};

use rho_protocol::{
    methods::Method, ClientError, ErrorCode, TurnError, TurnErrorKind, TurnOutcome,
};

use crate::app::{
    client_says_how_to_sign_in,
    daemon_client::{Daemon, DaemonError, Link},
};

impl Link {
    /// Sends `M` on this connection.
    pub(super) async fn ask<M: Method>(
        &self,
        params: &M::Params,
    ) -> Result<M::Result, DaemonFailure> {
        Ok(self.request::<M>(params).await?)
    }
}

impl Daemon {
    /// Sends `M` on the open connection, connecting first if needed.
    pub(super) async fn ask<M: Method>(
        &self,
        params: &M::Params,
    ) -> Result<M::Result, DaemonFailure> {
        Ok(self.request::<M>(params).await?)
    }

    /// The open connection, connecting first if needed.
    pub(super) async fn reach(&self) -> Result<Arc<Link>, DaemonFailure> {
        Ok(self.link().await.map_err(DaemonError::from)?)
    }

    /// As [`Self::reach`], but never starts a daemon.
    pub(super) async fn reach_running(&self) -> Result<Arc<Link>, DaemonFailure> {
        Ok(self.running_link().await.map_err(DaemonError::from)?)
    }
}

/// Why a request to the daemon failed; its `Display` is for a person, and
/// its `Debug`, for logs, has everything.
#[derive(Debug)]
pub(super) struct DaemonFailure(DaemonError);

impl DaemonFailure {
    /// The code the daemon refused the request with, if it did and this
    /// client knows the code.
    pub(super) fn error_code(&self) -> Option<ErrorCode> {
        self.request()?.error_code()
    }

    /// Whether the daemon answered the request, with a refusal.
    pub(super) fn was_refused(&self) -> bool {
        matches!(self.request(), Some(ClientError::Rpc { .. }))
    }

    /// Whether no readable answer came to a request the daemon may have
    /// got: it may still do what was asked.
    pub(super) fn was_unanswered(&self) -> bool {
        self.request().is_some() && !self.was_refused()
    }

    /// How the turn ended, when the daemon refused a prompt because its
    /// turn ended before it began.
    pub(super) fn turn_ended(&self) -> Option<TurnOutcome> {
        self.request()?.turn_ended()
    }

    /// Whether a daemon runs and answered, other than that it stops, or is
    /// incompatible, rather than one gone or going.
    pub(super) fn is_final(&self) -> bool {
        match &self.0 {
            DaemonError::Request(ClientError::Frame(_) | ClientError::Closed) => false,
            DaemonError::Request(error) => error.error_code() != Some(ErrorCode::DaemonStopping),
            DaemonError::Unreachable(unreachable) => unreachable.is_incompatible(),
        }
    }

    /// What failed, without how to look into it.
    pub(super) fn brief(&self) -> String {
        match &self.0 {
            DaemonError::Request(_) => self.to_string(),
            DaemonError::Unreachable(unreachable) => match unreachable.handshake() {
                Some(error) if names_method(error) => Reason(error).to_string(),
                Some(_) | None => unreachable.reason().to_owned(),
            },
        }
    }

    fn request(&self) -> Option<&ClientError> {
        match &self.0 {
            DaemonError::Request(error) => Some(error),
            DaemonError::Unreachable(_) => None,
        }
    }
}

impl From<ClientError> for DaemonFailure {
    fn from(error: ClientError) -> Self {
        Self(error.into())
    }
}

impl From<DaemonError> for DaemonFailure {
    fn from(error: DaemonError) -> Self {
        Self(error)
    }
}

impl fmt::Display for DaemonFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            DaemonError::Request(error) => Reason(error).fmt(formatter),
            DaemonError::Unreachable(unreachable) => match unreachable.handshake() {
                Some(error) if names_method(error) => {
                    write!(
                        formatter,
                        "could not reach the rho daemon: {}",
                        Reason(error)
                    )
                }
                Some(_) | None => unreachable.fmt(formatter),
            },
        }
    }
}

/// Why a turn on `provider` failed, as the TUI shows it: the daemon's words,
/// which every client shows, and the command that signs in again here.
pub(super) fn failed_turn(error: TurnError, provider: &str) -> String {
    let TurnError { kind, message } = error;
    if kind == TurnErrorKind::Authentication {
        with_login_command(message, provider)
    } else {
        message
    }
}

/// `message`, that `provider` needs a sign-in, with the command that signs in
/// here, when the message leaves that to its client.
pub(super) fn with_login_command(message: String, provider: &str) -> String {
    if client_says_how_to_sign_in(provider) {
        format!("{message}. To sign in, run /login {provider}")
    } else {
        message
    }
}

/// Whether the handshake's failure `error` says the protocol's words; the
/// others' own stand.
fn names_method(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::Rpc { .. } | ClientError::UnreadableHello(_)
    )
}

/// Why a request failed, without the method its error names.
struct Reason<'a>(&'a ClientError);

impl fmt::Display for Reason<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            // Its message names the method the daemon lacks.
            ClientError::Rpc { error, .. }
                if error.error_code() == Some(ErrorCode::MethodNotFound) =>
            {
                formatter.write_str(
                    "the rho daemon can't do this; if it is older than this rho, \
                 run `rho daemon restart`",
                )
            }
            ClientError::Rpc { error, .. } => formatter.write_str(&error.message),
            ClientError::EncodeParams { source, .. } => {
                write!(formatter, "could not write the request: {source}")
            }
            ClientError::DecodeResult { source, .. } => {
                write!(
                    formatter,
                    "could not read the rho daemon's answer: {source}"
                )
            }
            ClientError::UnreadableHello(_) => formatter.write_str(
                "the rho daemon is another build; restart this rho if it is the older one, or run \
             `rho daemon restart`, which interrupts the daemon's work in progress",
            ),
            ClientError::Frame(_)
            | ClientError::Closed
            | ClientError::InvalidMessage(_)
            | ClientError::VersionMismatch(_) => self.0.fmt(formatter),
        }
    }
}

// No source: the `Display` above says all of it, and `{:#}` would add the
// protocol's words again.
impl std::error::Error for DaemonFailure {}

#[cfg(test)]
#[path = "daemon_failure_tests.rs"]
mod tests;
