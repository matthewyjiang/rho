//! How a `rho run` or `rho attach` ends: what a failed run's JSONL stream's
//! `turn_ended` says, and the reason, exit code, and message of a turn's
//! end.

use std::time::Duration;

use rho_protocol::{AnswerStop, TurnError, TurnErrorKind, TurnOutcome};

use super::{AutomationExit, TerminalReason};
use crate::{app::session_runtime, config::Config, usage::CONTENT_FILTERED};

/// How a turn that failed with `error` failed, in a session whose model
/// runs as `model` selects: as the daemon tells its clients, unless
/// `rho run` itself ended the prompt with an [`AutomationExit`], whose
/// reason and message say it.
pub(super) fn turn_error(error: &anyhow::Error, model: &Config) -> TurnError {
    let Some(exit) = error.downcast_ref::<AutomationExit>() else {
        return session_runtime::turn_error(error, model);
    };
    let kind = match exit.end.reason {
        TerminalReason::Authentication => TurnErrorKind::Authentication,
        TerminalReason::ProviderError => TurnErrorKind::Provider,
        TerminalReason::ToolHostError => TurnErrorKind::ToolHost,
        TerminalReason::ConfigurationError => TurnErrorKind::Configuration,
        TerminalReason::Completed
        | TerminalReason::MaxSteps
        | TerminalReason::Timeout
        | TerminalReason::Interrupted
        | TerminalReason::Cancelled
        | TerminalReason::Detached
        | TerminalReason::OutputError
        | TerminalReason::OtherError => TurnErrorKind::Other,
    };
    TurnError {
        kind,
        message: exit.to_string(),
    }
}

/// The exit of a run that failed with `error`, told as `turn`: an
/// [`AutomationExit`] in the chain decides it, else the failure's kind,
/// with its message.
pub(super) fn failure(error: &anyhow::Error, turn: TurnError) -> AutomationExit {
    if let Some(exit) = error.downcast_ref::<AutomationExit>() {
        return exit.clone();
    }
    failed(turn)
}

/// What a run whose answer is cut off says, though it ends well.
pub(in crate::app) const CUT_OFF: &str =
    "the answer was cut off at the provider's output token limit";

/// The exit of a turn that ended as `outcome`: none for an answer, unless the
/// provider's content filter stopped it.
pub(in crate::app) fn outcome_exit(outcome: &TurnOutcome) -> Result<(), AutomationExit> {
    match outcome {
        TurnOutcome::Answered {
            stop: AnswerStop::Refusal,
            ..
        } => Err(AutomationExit::new(
            1,
            TerminalReason::ProviderError,
            CONTENT_FILTERED,
        )),
        TurnOutcome::Answered { .. } => Ok(()),
        TurnOutcome::MaxSteps { .. } => Err(AutomationExit::new(
            124,
            TerminalReason::MaxSteps,
            "the turn reached its model-step limit",
        )),
        TurnOutcome::Cancelled => Err(AutomationExit::new(
            1,
            TerminalReason::Cancelled,
            "the turn was cancelled",
        )),
        TurnOutcome::TimedOut { timeout_ms } => Err(AutomationExit::new(
            124,
            TerminalReason::Timeout,
            format!(
                "the turn timed out at its limit of {}",
                humantime::format_duration(Duration::from_millis(*timeout_ms))
            ),
        )),
        TurnOutcome::Failed { error } => Err(failed(error.clone())),
        // `TurnOutcome` is non-exhaustive; an end a newer daemon sends is
        // another error.
        _ => Err(AutomationExit::new(
            1,
            TerminalReason::OtherError,
            "the turn ended in a way this rho does not know",
        )),
    }
}

impl AutomationExit {
    /// Adds how to sign in again from a shell, when a turn on `provider` with
    /// `auth` failed for want of it and its message leaves that to its client.
    pub(in crate::app) fn naming_login(mut self, provider: &str, auth: &str) -> Self {
        if self.end.reason == TerminalReason::Authentication {
            self.end.message = self
                .end
                .message
                .map(|message| with_shell_login(message, provider, auth));
        }
        self
    }
}

/// `message`, an authentication failure on `provider`, with the shell command
/// that signs in to `auth`, when it leaves that to its client.
pub(in crate::app) fn with_shell_login(message: String, provider: &str, auth: &str) -> String {
    if session_runtime::client_says_how_to_sign_in(provider) {
        format!("{message}. To sign in, run `rho login {auth}`")
    } else {
        message
    }
}

/// The exit of a turn that failed as `turn` says.
fn failed(turn: TurnError) -> AutomationExit {
    let TurnError { kind, message } = turn;
    match kind {
        TurnErrorKind::Authentication => AutomationExit::authentication(message),
        TurnErrorKind::Provider => AutomationExit::new(1, TerminalReason::ProviderError, message),
        TurnErrorKind::ToolHost => AutomationExit::new(1, TerminalReason::ToolHostError, message),
        TurnErrorKind::Configuration => AutomationExit::configuration(message),
        // `TurnErrorKind` is non-exhaustive; a kind a newer protocol adds is
        // another error.
        _ => AutomationExit::other(message),
    }
}
