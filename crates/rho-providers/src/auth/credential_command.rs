//! Credentials printed by a command the user named in their own config, as
//! git's credential helpers and kubectl's exec plugins print them.
//!
//! The application runs the command ([`CredentialCommand`]). This module
//! reads what it printed, keeps the result in memory until it expires, and
//! runs the command again once when the host refuses it. Nothing here logs,
//! formats, or stores a value: [`IssuedCredential`]'s `Debug` names only how
//! many headers it holds, and every error is fixed text.
//!
//! The command prints one JSON object, either a bearer token or headers,
//! each with an optional RFC 3339 expiry:
//!
//! ```json
//! {"token": "…", "expires_at": "2026-12-23T18:00:00Z"}
//! {"headers": {"X-Api-Key": "…"}, "expires_at": "2026-12-23T18:00:00Z"}
//! ```

use std::{
    collections::BTreeMap,
    fmt,
    future::Future,
    pin::Pin,
    sync::{Arc, OnceLock, PoisonError, RwLock},
    time::{Duration, SystemTime},
};

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::Deserialize;

use crate::model::ModelError;

/// The most headers one answer may set.
const MAX_HEADERS: usize = 16;

/// How long before `expires_at` a credential is run for again, so a request
/// does not leave with one that lapses on the way.
const EXPIRY_MARGIN: Duration = Duration::from_secs(30);

/// Headers a credential may not set: the ones rho or the HTTP stack writes
/// for every request, and hop-by-hop headers a proxy would drop.
const RESERVED_HEADERS: [&str; 9] = [
    "host",
    "content-length",
    "content-type",
    "content-encoding",
    "transfer-encoding",
    "connection",
    "upgrade",
    "te",
    "user-agent",
];

/// A command the application runs for a credential.
///
/// Implementors run the program once per call, without a shell, a terminal,
/// or input, and hand back its standard output. The error must not hold
/// anything the program printed: it reaches the transcript.
pub trait CredentialCommand: Send + Sync {
    /// What identifies the command, such as its argument list. A cached
    /// credential survives a config reload while this stays the same.
    fn key(&self) -> &[String];

    /// Runs the command once.
    fn run(&self) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, String>> + Send + '_>>;
}

/// The headers one run of a credential command printed.
pub struct IssuedCredential {
    headers: HeaderMap,
    expires_at: Option<SystemTime>,
}

impl fmt::Debug for IssuedCredential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("IssuedCredential")
            .field("headers", &self.headers.len())
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// What a credential command prints, before it is checked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    token: Option<String>,
    headers: Option<BTreeMap<String, String>>,
    expires_at: Option<String>,
}

impl IssuedCredential {
    /// Reads one answer. The error never quotes it.
    pub(crate) fn parse(stdout: &[u8]) -> Result<Self, &'static str> {
        let answer: Answer = serde_json::from_slice(stdout)
            .map_err(|_| "it printed something other than one JSON object of `token` or `headers`, and `expires_at`")?;
        let mut headers = HeaderMap::new();
        match (answer.token, answer.headers) {
            (Some(token), None) => {
                let token = token.trim();
                let value = Some(token)
                    .filter(|token| !token.is_empty())
                    .and_then(|token| HeaderValue::try_from(format!("Bearer {token}")).ok())
                    .ok_or("its `token` is empty or holds a character a header can't")?;
                headers.insert(reqwest::header::AUTHORIZATION, value);
            }
            (None, Some(named)) => {
                if named.is_empty() || named.len() > MAX_HEADERS {
                    return Err("its `headers` must set 1 to 16 headers");
                }
                for (name, value) in named {
                    let name = HeaderName::try_from(name)
                        .map_err(|_| "a name in its `headers` is not a header name")?;
                    if RESERVED_HEADERS.contains(&name.as_str()) {
                        return Err(
                            "its `headers` set one rho writes itself, such as Host or Content-Type",
                        );
                    }
                    let value = HeaderValue::try_from(value)
                        .map_err(|_| "a value in its `headers` holds a character a header can't")?;
                    headers.insert(name, value);
                }
            }
            (Some(_), Some(_)) => return Err("it printed both `token` and `headers`"),
            (None, None) => return Err("it printed neither `token` nor `headers`"),
        }
        for value in headers.values_mut() {
            value.set_sensitive(true);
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
            headers,
            expires_at,
        })
    }

    /// The headers to send, each marked sensitive.
    pub(crate) fn headers(&self) -> &HeaderMap {
        &self.headers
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
    command: Arc<dyn CredentialCommand>,
    /// Held across a run, so concurrent requests wait for one run instead of
    /// starting their own.
    cached: tokio::sync::Mutex<Option<Arc<IssuedCredential>>>,
}

impl CommandAuth {
    fn new(provider: &str, command: Arc<dyn CredentialCommand>) -> Self {
        Self {
            inner: Arc::new(CommandAuthInner {
                provider: provider.to_owned(),
                command,
                cached: tokio::sync::Mutex::new(None),
            }),
        }
    }

    /// The cached credential while it is fresh, else a new one.
    pub(crate) async fn current(&self) -> Result<Arc<IssuedCredential>, ModelError> {
        self.current_at(SystemTime::now()).await
    }

    async fn current_at(&self, now: SystemTime) -> Result<Arc<IssuedCredential>, ModelError> {
        let mut cached = self.inner.cached.lock().await;
        if let Some(issued) = cached.as_ref().filter(|issued| issued.is_fresh_at(now)) {
            return Ok(Arc::clone(issued));
        }
        let issued = self.run().await?;
        *cached = Some(Arc::clone(&issued));
        Ok(issued)
    }

    /// A credential to retry with after the host refused `refused`: the one
    /// another request already ran for, else a new one.
    pub(crate) async fn refresh(
        &self,
        refused: &Arc<IssuedCredential>,
    ) -> Result<Arc<IssuedCredential>, ModelError> {
        let mut cached = self.inner.cached.lock().await;
        if let Some(issued) = cached
            .as_ref()
            .filter(|issued| !Arc::ptr_eq(issued, refused))
        {
            return Ok(Arc::clone(issued));
        }
        *cached = None;
        let issued = self.run().await?;
        *cached = Some(Arc::clone(&issued));
        Ok(issued)
    }

    async fn run(&self) -> Result<Arc<IssuedCredential>, ModelError> {
        let provider = &self.inner.provider;
        let stdout = self.inner.command.run().await.map_err(|why| {
            ModelError::credentials(format!(
                "the credential command for {provider} failed: {why}"
            ))
        })?;
        let issued = IssuedCredential::parse(&stdout).map_err(|why| {
            ModelError::credentials(format!(
                "the credential command for {provider} answered wrong: {why}"
            ))
        })?;
        Ok(Arc::new(issued))
    }
}

/// A redirect policy for requests that carry a command's headers: it follows
/// only redirects that stay on the origin of the URL redirected from, so the
/// headers never reach another server.
pub(crate) fn same_origin_redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        let leaves = attempt
            .previous()
            .last()
            .is_none_or(|from| from.origin() != attempt.url().origin());
        if leaves {
            attempt.error("a redirect left the host that the credential command's headers are for")
        } else if attempt.previous().len() > 10 {
            attempt.error("too many redirects")
        } else {
            attempt.follow()
        }
    })
}

fn registry() -> &'static RwLock<BTreeMap<String, CommandAuth>> {
    static COMMANDS: OnceLock<RwLock<BTreeMap<String, CommandAuth>>> = OnceLock::new();
    COMMANDS.get_or_init(Default::default)
}

/// Sets the credential command of the custom host `provider`. A command with
/// the same [`CredentialCommand::key`] as the one already set is kept, with
/// its cached credential.
pub fn register_credential_command(provider: &str, command: Arc<dyn CredentialCommand>) {
    let mut commands = registry().write().unwrap_or_else(PoisonError::into_inner);
    if commands
        .get(provider)
        .is_some_and(|auth| auth.inner.command.key() == command.key())
    {
        return;
    }
    commands.insert(provider.to_owned(), CommandAuth::new(provider, command));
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
