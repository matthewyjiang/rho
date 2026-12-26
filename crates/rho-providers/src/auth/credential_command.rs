//! Credentials printed by a command the user named in their own config, as
//! git's credential helpers and kubectl's exec plugins print them.
//!
//! The application runs the command ([`CredentialCommand`]). This module
//! reads what it printed, keeps the result in memory until it expires, and
//! runs the command again once when the host refuses it. Requests that need
//! it while it runs wait for that one run ([`SingleFlight`]) and share its
//! result, a failure too. Nothing here logs, formats, or stores the token:
//! [`IssuedCredential`]'s `Debug` hides it, and every error is rho's own
//! text, never what the command printed.
//!
//! The command prints one JSON object, a bearer token with an optional
//! RFC 3339 expiry:
//!
//! ```json
//! {"token": "…", "expires_at": "2026-12-23T18:00:00Z"}
//! ```

use std::{
    collections::BTreeMap,
    fmt,
    sync::{Arc, OnceLock, PoisonError, RwLock},
    time::{Duration, SystemTime},
};

use futures_util::{future::BoxFuture, FutureExt as _};
use rho_sdk::SecretString;
use serde::Deserialize;

use super::single_flight::SingleFlight;
use crate::model::ModelError;

/// How long before `expires_at` a credential is run for again, so a request
/// does not leave with one that lapses on the way.
const EXPIRY_MARGIN: Duration = Duration::from_secs(30);

/// A command the application runs for a credential.
///
/// Implementors run the program once per call, without a shell, a terminal,
/// or input, and hand back its standard output. The error must not hold
/// anything the program printed: it is shown to the user.
pub trait CredentialCommand: Send + Sync {
    /// What identifies the command, such as its argument list. A cached
    /// credential survives a config reload while this, and the host it is
    /// for, stay the same.
    fn key(&self) -> &[String];

    /// Runs the command once.
    fn run(&self) -> BoxFuture<'_, Result<Vec<u8>, String>>;
}

/// The token one run of a credential command printed.
pub struct IssuedCredential {
    token: SecretString,
    expires_at: Option<SystemTime>,
}

impl fmt::Debug for IssuedCredential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("IssuedCredential")
            .field("token", &"[redacted]")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// What a credential command prints, before it is checked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    token: String,
    expires_at: Option<String>,
}

impl IssuedCredential {
    /// Reads one answer. The error never quotes it.
    pub(crate) fn parse(stdout: &[u8]) -> Result<Self, &'static str> {
        let answer: Answer = serde_json::from_slice(stdout).map_err(|_| {
            "it printed something other than one JSON object of `token` and `expires_at`"
        })?;
        let token = answer.token.trim();
        // A token becomes `Authorization: Bearer <token>`.
        if token.is_empty() || reqwest::header::HeaderValue::from_str(token).is_err() {
            return Err("its `token` is empty or holds a character a header can't");
        }
        let expires_at = answer
            .expires_at
            .map(|at| {
                chrono::DateTime::parse_from_rfc3339(&at)
                    .map(SystemTime::from)
                    .map_err(|_| "its `expires_at` is not an RFC 3339 time")
            })
            .transpose()?;
        Ok(Self {
            token: SecretString::new(token),
            expires_at,
        })
    }

    /// The bearer token to send.
    pub(crate) fn token(&self) -> &str {
        self.token.expose_secret()
    }

    /// Whether it may still be sent at `now`. One without `expires_at` stays
    /// good until a host refuses it.
    fn is_fresh_at(&self, now: SystemTime) -> bool {
        self.expires_at
            .is_none_or(|expires_at| now + EXPIRY_MARGIN < expires_at)
    }
}

/// One host's credential command and the credential it last printed, which
/// every session of this process shares.
#[derive(Clone)]
pub struct CommandAuth {
    inner: Arc<CommandAuthInner>,
}

struct CommandAuthInner {
    provider: String,
    /// The host's `base_url`, which the cached credential is for.
    base_url: String,
    command: Arc<dyn CredentialCommand>,
    flight: SingleFlight<IssuedCredential>,
}

impl CommandAuth {
    fn new(provider: &str, base_url: &str, command: Arc<dyn CredentialCommand>) -> Self {
        Self {
            inner: Arc::new(CommandAuthInner {
                provider: provider.to_owned(),
                base_url: base_url.to_owned(),
                command,
                flight: SingleFlight::default(),
            }),
        }
    }

    /// The cached credential while it is fresh, else a new one.
    pub(crate) async fn current(&self) -> Result<Arc<IssuedCredential>, ModelError> {
        self.current_at(SystemTime::now()).await
    }

    async fn current_at(&self, now: SystemTime) -> Result<Arc<IssuedCredential>, ModelError> {
        self.get(|kept| kept.is_fresh_at(now)).await
    }

    /// A credential to retry with after the host refused `refused`: one
    /// another request already ran for, else a new one.
    pub(crate) async fn refresh(
        &self,
        refused: &Arc<IssuedCredential>,
    ) -> Result<Arc<IssuedCredential>, ModelError> {
        self.get(|kept| !Arc::ptr_eq(kept, refused)).await
    }

    async fn get(
        &self,
        keep: impl FnOnce(&Arc<IssuedCredential>) -> bool,
    ) -> Result<Arc<IssuedCredential>, ModelError> {
        let command = Arc::clone(&self.inner.command);
        let run = move || async move { read(command.as_ref()).await }.boxed();
        let provider = &self.inner.provider;
        self.inner
            .flight
            .get(keep, run)
            .await
            .map_err(|why| ModelError::CredentialCommand(failure_message(provider, &why)))
    }
}

/// What a run that gave no credential says: rho's own words, with `why`
/// naming the program and how it ended, never what it printed.
fn failure_message(provider: &str, why: &str) -> String {
    format!("the credential command for {provider} failed: {why}")
}

/// Whether `message` is one a failed run of `provider`'s credential command
/// wrote, which may be shown, as no other authentication failure's text is.
pub fn is_failure_message(provider: &str, message: &str) -> bool {
    message.starts_with(&failure_message(provider, ""))
}

/// Runs `command` once and reads its answer.
async fn read(command: &dyn CredentialCommand) -> Result<IssuedCredential, String> {
    let stdout = command.run().await?;
    IssuedCredential::parse(&stdout).map_err(|why| format!("its answer is wrong: {why}"))
}

fn registry() -> &'static RwLock<BTreeMap<String, CommandAuth>> {
    static COMMANDS: OnceLock<RwLock<BTreeMap<String, CommandAuth>>> = OnceLock::new();
    COMMANDS.get_or_init(Default::default)
}

/// Sets the credential command of the custom host `provider` at
/// `base_url`. One with the same [`CredentialCommand::key`] and `base_url`
/// as the one already set is kept, with its cached credential; a credential
/// is never sent to a host other than the one it was run for.
pub fn register_credential_command(
    provider: &str,
    base_url: &str,
    command: Arc<dyn CredentialCommand>,
) {
    let mut commands = registry().write().unwrap_or_else(PoisonError::into_inner);
    if commands.get(provider).is_some_and(|auth| {
        auth.inner.base_url == base_url && auth.inner.command.key() == command.key()
    }) {
        return;
    }
    commands.insert(
        provider.to_owned(),
        CommandAuth::new(provider, base_url, command),
    );
}

/// The credential command set for `provider`, if any.
pub(crate) fn credential_command(provider: &str) -> Option<CommandAuth> {
    registry()
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(provider)
        .cloned()
}

#[cfg(test)]
#[path = "credential_command_tests.rs"]
mod tests;
