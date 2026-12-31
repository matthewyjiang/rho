//! Sending one notification to one device: the [`PushSender`] the trigger
//! sends through, and [`ApnsSender`], v1's only one, which sends straight to
//! Apple with the user's own key. A relay, which would hold the key for
//! users without one, is another implementation of the same trait; nothing
//! in the trigger or the payload knows which sends.
//!
//! Delivery is like a webhook's (`mcp_server/watch/delivery.rs`): a
//! timeout, a network error, 429 or 5xx may pass and is tried again on a
//! doubling schedule; any other refusal will not change by asking again.
//! Apple's `410 Unregistered` and `400 BadDeviceToken` mean the device's
//! token is dead, and the device's registration goes. Nothing logged holds
//! a token or the payload.

use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

use rho_protocol::PushEnvironment;
use serde::Deserialize;

use super::jwt::TokenCache;
use rho_sessions::error_causes::with_causes;

/// One notification for one device, ready to send: its push token and
/// environment, the APNs body, and what goes in the headers.
#[derive(Clone)]
pub(crate) struct Outgoing {
    pub(crate) device_token: String,
    pub(crate) environment: PushEnvironment,
    /// The JSON body: `aps` and the sealed `rho`.
    pub(crate) body: String,
    /// `apns-collapse-id`: the session, so a newer push replaces an older.
    pub(crate) collapse_id: String,
}

/// What became of a notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sent {
    Delivered,
    /// The device's token is dead: drop its registration.
    Unregistered,
    /// It was not delivered, and asking again will not help, or the retries
    /// ran out. Holds why, without the token or the payload.
    Failed(String),
}

/// Sends notifications. Implementors deliver `outgoing` or say why not,
/// retrying what may pass themselves; the caller only acts on the result.
pub(crate) trait PushSender: Send + Sync + 'static {
    fn send(&self, outgoing: Outgoing) -> Pin<Box<dyn Future<Output = Sent> + Send + '_>>;
}

/// How long one request to Apple may take, connecting included.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// The gap before the first retry, doubled for each after.
const FIRST_RETRY_GAP: Duration = Duration::from_secs(1);

/// The most retries: 1 + 2 + 4 + 8 + 16 = 31 s of gaps. A notification
/// that waits longer is about a request a person may well have answered
/// at the desk by then.
const RETRIES: u32 = 5;

/// How long Apple keeps trying a device it can't reach, as
/// `apns-expiration`: an hour, after which "needs you" is likely stale, as
/// the person has answered elsewhere or the turn has moved on.
pub(crate) const EXPIRATION: Duration = Duration::from_secs(60 * 60);

/// Where Apple takes notifications for each environment.
#[derive(Clone, Debug)]
pub(crate) struct Endpoints {
    pub(crate) sandbox: String,
    pub(crate) production: String,
}

impl Endpoints {
    pub(crate) fn apple() -> Self {
        Self {
            sandbox: "https://api.sandbox.push.apple.com".to_owned(),
            production: "https://api.push.apple.com".to_owned(),
        }
    }

    fn of(&self, environment: PushEnvironment) -> Option<&str> {
        match environment {
            PushEnvironment::Sandbox => Some(&self.sandbox),
            PushEnvironment::Production => Some(&self.production),
            // `Unknown`, or a value newer than this rho.
            _ => None,
        }
    }
}

/// Sends to APNs over HTTP/2 with a provider token from the user's key.
pub(crate) struct ApnsSender {
    client: reqwest::Client,
    tokens: TokenCache,
    topic: String,
    endpoints: Endpoints,
    first_gap: Duration,
}

impl ApnsSender {
    /// A sender that signs with `signer` for `topic`, to `endpoints`.
    pub(crate) fn new(
        signer: super::jwt::Signer,
        topic: String,
        endpoints: Endpoints,
    ) -> anyhow::Result<Self> {
        let client = rho_sessions::tls::reqwest_client_builder()
            .timeout(REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .http2_prior_knowledge()
            .user_agent(concat!("rho/", env!("RHO_APP_VERSION")))
            .build()?;
        Ok(Self {
            client,
            tokens: TokenCache::new(signer),
            topic,
            endpoints,
            first_gap: FIRST_RETRY_GAP,
        })
    }

    /// The sender, waiting `first_gap` before its first retry: for tests.
    #[cfg(test)]
    pub(crate) fn with_first_gap(self, first_gap: Duration) -> Self {
        Self { first_gap, ..self }
    }

    async fn attempt(&self, outgoing: &Outgoing, base: &str, token: &str) -> Answer {
        let expiration = unix_now().saturating_add(EXPIRATION.as_secs());
        let sent = self
            .client
            .post(format!("{base}/3/device/{}", outgoing.device_token))
            .header("authorization", format!("bearer {token}"))
            .header("apns-push-type", "alert")
            .header("apns-topic", &self.topic)
            .header("apns-collapse-id", &outgoing.collapse_id)
            .header("apns-expiration", expiration.to_string())
            .header("apns-priority", "10")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(outgoing.body.clone())
            .send()
            .await;
        match sent {
            Ok(response) => {
                let status = response.status().as_u16();
                let reason = if (200..300).contains(&status) {
                    None
                } else {
                    response
                        .json::<Refusal>()
                        .await
                        .ok()
                        .map(|refusal| refusal.reason)
                };
                Answer::Status(status, reason)
            }
            // Without the URL: it holds the device's token.
            Err(error) if error.is_builder() => Answer::Local(with_causes(&error.without_url())),
            Err(error) => Answer::Error(with_causes(&error.without_url())),
        }
    }
}

impl PushSender for ApnsSender {
    fn send(&self, outgoing: Outgoing) -> Pin<Box<dyn Future<Output = Sent> + Send + '_>> {
        Box::pin(async move {
            let Some(base) = self.endpoints.of(outgoing.environment) else {
                return Sent::Failed("the device registered an unknown environment".to_owned());
            };
            let mut gap = self.first_gap;
            let mut retries = 0;
            // Apart from the retries: an expired token may come after a
            // network error, as on waking from sleep.
            let mut renewed = false;
            loop {
                let token = match self.tokens.token(unix_now()) {
                    Ok(token) => token,
                    // The key doesn't sign: trying again won't change it.
                    Err(error) => return Sent::Failed(format!("could not sign: {error:#}")),
                };
                let answer = self.attempt(&outgoing, base, &token).await;
                match verdict(&answer) {
                    Verdict::Delivered => return Sent::Delivered,
                    Verdict::Unregistered => return Sent::Unregistered,
                    Verdict::NewToken if !renewed => {
                        // Refused as expired: make a new one, once.
                        self.tokens.forget(&token);
                        renewed = true;
                    }
                    Verdict::Retry if retries < RETRIES => {
                        tokio::time::sleep(gap).await;
                        gap = gap.saturating_mul(2);
                        retries += 1;
                    }
                    Verdict::NewToken | Verdict::Retry | Verdict::Stop => {
                        return Sent::Failed(answer.to_string());
                    }
                }
            }
        })
    }
}

/// What APNs answers with a refusal.
#[derive(Deserialize)]
struct Refusal {
    reason: String,
}

/// What one request got back: a status and Apple's reason, or no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Answer {
    Status(u16, Option<String>),
    /// The connection failed or timed out; never holds the URL.
    Error(String),
    /// The request could not be built here, which asking again won't
    /// change; never holds the URL.
    Local(String),
}

impl std::fmt::Display for Answer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Status(status, Some(reason)) => {
                write!(formatter, "APNs answered {status} {reason}")
            }
            Self::Status(status, None) => write!(formatter, "APNs answered {status}"),
            Self::Error(error) => write!(formatter, "could not reach APNs: {error}"),
            Self::Local(error) => write!(formatter, "could not build the request: {error}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    Delivered,
    /// The device's token is dead.
    Unregistered,
    /// The provider token expired: try once more with a new one.
    NewToken,
    /// It may pass: try again after a gap.
    Retry,
    /// Asking again will not change it.
    Stop,
}

pub(super) fn verdict(answer: &Answer) -> Verdict {
    match answer {
        Answer::Status(200..=299, _) => Verdict::Delivered,
        Answer::Status(410, _) => Verdict::Unregistered,
        Answer::Status(400, Some(reason)) if reason == "BadDeviceToken" => Verdict::Unregistered,
        Answer::Status(403, Some(reason)) if reason == "ExpiredProviderToken" => Verdict::NewToken,
        Answer::Status(429 | 500..=599, _) | Answer::Error(_) => Verdict::Retry,
        Answer::Status(..) | Answer::Local(_) => Verdict::Stop,
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default()
}

/// A shared sender, as the daemon hands it to each push.
pub(crate) type SharedSender = Arc<dyn PushSender>;

#[cfg(test)]
#[path = "sender_tests.rs"]
mod tests;
