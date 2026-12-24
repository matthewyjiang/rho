//! How a turn ended, as the daemon protocol tells clients (#1669): the
//! model's answer, or why the turn stopped or failed, and the provider's
//! diagnostic for a failure that may show one.

use rho_protocol::{AnswerStop, TurnError, TurnErrorKind, TurnOutcome};
use rho_sdk::{RunOutcome, StopReason};

use crate::{app::session_runtime::CommandRejected, config::Config};

/// The outcome of a turn whose run finished with `outcome`.
pub(crate) fn finished(outcome: &RunOutcome) -> TurnOutcome {
    let text = outcome.text().to_owned();
    let answered = |stop| TurnOutcome::Answered {
        text: text.clone(),
        stop,
    };
    match outcome.stop_reason() {
        StopReason::MaxSteps => TurnOutcome::MaxSteps { text: text.clone() },
        StopReason::EndTurn => answered(AnswerStop::EndTurn),
        StopReason::MaxTokens => answered(AnswerStop::MaxTokens),
        StopReason::Refusal => answered(AnswerStop::Refusal),
        // `StopReason` is non-exhaustive; a reason a newer SDK adds still
        // ends at the model's answer.
        _ => answered(AnswerStop::Unknown),
    }
}

/// Why a turn that failed with `error` failed, in a session whose model
/// runs as `model` selects: its kind, and the error with its causes.
pub(crate) fn turn_error(error: &anyhow::Error, model: &Config) -> TurnError {
    let kind = failure_kind(error);
    // Every session runs on a model; without one there is none to name.
    let Some(chosen) = &model.conversation_model else {
        return TurnError {
            kind,
            message: chain_message(error),
        };
    };
    let message = match kind {
        // The provider's text may echo credentials, so an authentication
        // failure names only the selection and how to fix it.
        TurnErrorKind::Authentication => {
            authentication_message(&chosen.provider, &chosen.auth, error)
        }
        TurnErrorKind::Provider => provider_message(model, &chosen.provider, &chain_message(error)),
        _ => chain_message(error),
    };
    TurnError { kind, message }
}

/// `message` led by the provider that failed and the API base its requests
/// went to, the one `rho doctor` probes, so a failure such as a refused
/// connection says which host to check. Config loading refuses a base with
/// credentials or a query, so it shows whole. A compaction summarizer on
/// another provider may be the one that failed, and the error cannot say
/// which, so then it names no host rather than maybe the wrong one.
fn provider_message(model: &Config, provider: &str, message: &str) -> String {
    let summarizer = crate::compaction::CompactionConfig::from(model).summarizer;
    if summarizer.is_some_and(|summarizer| summarizer.provider != *provider) {
        return message.to_owned();
    }
    match model.resolved_provider_endpoint(provider) {
        Some(base) => format!("{provider} at {base}: {message}"),
        None => format!("{provider}: {message}"),
    }
}

/// The notice that shows a failed turn's provider diagnostic: `None` when no
/// provider error in `error`'s chain has one, or when the turn failed to
/// authenticate, since the provider's details may echo credentials
/// ([`withheld_diagnostic`]).
pub(crate) fn diagnostic_notice(error: &anyhow::Error) -> Option<String> {
    if failure_kind(error) == TurnErrorKind::Authentication {
        return None;
    }
    let diagnostic = provider_diagnostic(error)?;
    Some(format!("provider diagnostic:\n{diagnostic}"))
}

/// The provider diagnostic [`diagnostic_notice`] keeps from clients: that of
/// a turn that failed to authenticate. For the host's own log only, where
/// the person running the daemon can read why the provider refused.
pub(crate) fn withheld_diagnostic(error: &anyhow::Error) -> Option<&str> {
    (failure_kind(error) == TurnErrorKind::Authentication)
        .then(|| provider_diagnostic(error))
        .flatten()
}

/// The diagnostic of the provider error in `error`'s chain, if it has one.
fn provider_diagnostic(error: &anyhow::Error) -> Option<&str> {
    error.chain().find_map(|cause| match cause.downcast_ref() {
        Some(rho_sdk::Error::Provider(provider)) => provider.diagnostic(),
        _ => None,
    })
}

/// `error` and its causes, each said once: an error whose message already
/// ends with its source's, as the SDK's do, does not repeat it.
fn chain_message(error: &anyhow::Error) -> String {
    let mut message = String::new();
    for cause in error.chain() {
        let text = cause.to_string();
        if message.ends_with(&text) {
            continue;
        }
        if !message.is_empty() {
            message.push_str(": ");
        }
        message.push_str(&text);
    }
    message
}

/// What kind of failure `error` is, from the typed errors in its chain,
/// never from its text.
fn failure_kind(error: &anyhow::Error) -> TurnErrorKind {
    for cause in error.chain() {
        // A prompt command the session cannot run, such as a TUI command
        // in a daemon session.
        if cause.downcast_ref::<CommandRejected>().is_some() {
            return TurnErrorKind::Configuration;
        }
        if let Some(error) = cause.downcast_ref::<rho_sdk::Error>() {
            return match error {
                rho_sdk::Error::Authentication { .. } => TurnErrorKind::Authentication,
                rho_sdk::Error::Provider(provider)
                    if provider.kind() == rho_sdk::ProviderErrorKind::Authentication =>
                {
                    TurnErrorKind::Authentication
                }
                rho_sdk::Error::Provider(_) => TurnErrorKind::Provider,
                rho_sdk::Error::Tool(_) => TurnErrorKind::ToolHost,
                rho_sdk::Error::InvalidConfiguration { .. } => TurnErrorKind::Configuration,
                _ => TurnErrorKind::Other,
            };
        }
        if let Some(error) = cause.downcast_ref::<rho_providers::model::ModelError>() {
            use rho_providers::model::ModelError;
            return match error {
                ModelError::MissingCredentials(_)
                | ModelError::Credentials(_)
                | ModelError::CredentialCommand(_) => TurnErrorKind::Authentication,
                ModelError::UnsupportedReasoning { .. } | ModelError::UnsupportedProvider(_) => {
                    TurnErrorKind::Configuration
                }
                _ => TurnErrorKind::Provider,
            };
        }
    }
    TurnErrorKind::Other
}

/// What a Bedrock authentication failure says: Rho's own words when it
/// could not sign the request (no AWS CLI, an export that failed, or no
/// region), else that Bedrock refused it (an HTTP 401 or 403). `None` for
/// other providers. The words are the SDK error's public message, which
/// never holds credentials or what the CLI printed.
fn bedrock_authentication_message(error: &anyhow::Error, provider: &str) -> Option<String> {
    rho_providers::provider::provider_descriptor(provider)
        .filter(|descriptor| descriptor.enabled_by_config_table())?;
    let failure = error.chain().find_map(|cause| match cause.downcast_ref() {
        Some(rho_sdk::Error::Provider(failure)) => Some(failure),
        _ => None,
    })?;
    let message = failure.message();
    Some(if failure.http_status().is_some() {
        format!(
            "AWS Bedrock refused the request ({message}): the credentials or API key may have expired, or may not invoke this model; run /login {provider} to sign in again"
        )
    } else {
        format!("{provider} could not sign the request: {message}")
    })
}

/// What an authentication failure says for `provider` with `auth`: only
/// those config identifiers and how to fix them, offering the provider's
/// other keyed auth modes as `--auth` fixes. A host signed in to by its
/// credential command has no login, so its failure says why the command
/// failed ([`command_failure`]) instead.
fn authentication_message(provider: &str, auth: &str, error: &anyhow::Error) -> String {
    if let Some(message) = bedrock_authentication_message(error, provider) {
        return message;
    }
    if let Some(reason) = command_failure(provider, auth, error) {
        return format!("authentication failed for {provider} (auth: {auth}): {reason}");
    }
    let alternatives = rho_providers::provider::provider_descriptor(provider)
        .into_iter()
        .flat_map(|descriptor| descriptor.auth_modes())
        .filter(|mode| {
            mode.id != auth
                && !matches!(
                    mode.auth_kind,
                    rho_providers::provider::ProviderAuthKind::None
                )
        })
        .map(|mode| format!("--auth {}", mode.id))
        .collect::<Vec<_>>();
    let mut message =
        format!("authentication failed for {provider} (auth: {auth}); run /login {provider}");
    if !alternatives.is_empty() {
        message.push_str(" or pass ");
        message.push_str(&alternatives.join(" or "));
    }
    message
}

/// Why `provider`'s credential command left `error`, when `auth` is that
/// command: the run's own failure, which is rho's text and never what the
/// command printed, or else that the host refused what it printed.
fn command_failure(provider: &str, auth: &str, error: &anyhow::Error) -> Option<String> {
    let mode = rho_providers::provider::provider_descriptor(provider)?.auth_mode(auth)?;
    if !matches!(
        mode.auth_kind,
        rho_providers::provider::ProviderAuthKind::Command { .. }
    ) {
        return None;
    }
    let ran = error.chain().find_map(|cause| match cause.downcast_ref() {
        Some(rho_sdk::Error::Provider(failure))
            if rho_providers::auth::credential_command::is_failure_message(
                provider,
                failure.message(),
            ) =>
        {
            Some(failure.message().to_owned())
        }
        _ => None,
    });
    Some(ran.unwrap_or_else(|| {
        format!("the host refused the token its credential command printed; check providers.custom.{provider}.auth in config.toml")
    }))
}

#[cfg(test)]
#[path = "outcome_tests.rs"]
mod tests;
