//! Why a turn failed, as the session's file keeps it and its clients are
//! told.

use rho_protocol::{TurnError, TurnErrorKind};

use super::{model_scoped_config, CommandRejected, SessionRuntime};
use crate::config::Config;

impl SessionRuntime {
    /// Why a turn on the session's model failed with `error`, as clients are
    /// told it but for the session's secrets, which its file must not keep.
    pub(super) fn saved_failure(
        &self,
        error: &anyhow::Error,
        process_config: &Config,
    ) -> TurnError {
        let model = model_scoped_config(&self.current_model(), process_config);
        let TurnError { kind, message } = turn_error(error, &model);
        let secrets = self.build.host.environment.secrets_view().filter();
        TurnError {
            kind,
            message: secrets.filter_str(&message).into_owned(),
        }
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
pub(crate) fn failure_kind(error: &anyhow::Error) -> TurnErrorKind {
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
                | ModelError::SignIn(_)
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

/// Whether an authentication failure on `provider` says to sign in but not
/// how, which each client then adds in its own terms. So far that is Bedrock:
/// the other providers' messages name the terminal's `/login` themselves.
pub(crate) fn client_says_how_to_sign_in(provider: &str) -> bool {
    rho_providers::provider::provider_descriptor(provider)
        .is_some_and(|descriptor| descriptor.enabled_by_config_table())
}

/// What a Bedrock authentication failure says: Rho's own words when it
/// could not sign the request (no AWS CLI, an export that failed, or no
/// region), that Bedrock refused it (an HTTP 401 or 403), or only that the
/// session is signed out. `None` for other providers. The words are the
/// error's public message, which never holds credentials or what the CLI
/// printed. They name no command: see [`client_says_how_to_sign_in`].
fn bedrock_authentication_message(error: &anyhow::Error, provider: &str) -> Option<String> {
    if !client_says_how_to_sign_in(provider) {
        return None;
    }
    let unsigned = |message: &str| format!("{provider} could not sign the request: {message}");
    let said = error.chain().find_map(|cause| {
        if let Some(rho_sdk::Error::Provider(failure)) = cause.downcast_ref() {
            let message = failure.message();
            return Some(if failure.http_status().is_some() {
                format!(
                    "AWS Bedrock refused the request ({message}): the credentials or API key may have expired, or may not invoke this model; sign in to AWS Bedrock again"
                )
            } else {
                unsigned(message)
            });
        }
        // Building the provider failed, before any request, as without a region.
        match cause.downcast_ref() {
            Some(rho_providers::model::ModelError::SignIn(message)) => Some(unsigned(message)),
            _ => None,
        }
    });
    Some(
        said.unwrap_or_else(|| {
            "could not authenticate with AWS Bedrock; sign in to it first".into()
        }),
    )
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
#[path = "failure_tests.rs"]
mod tests;
