//! How long each step of reaching another machine's bridge may wait, and
//! the failure of one that ran out of time (`docs/mesh.md`, "When linking
//! hangs"). Linking (`super::link`) and keeping a link up (`super::dial`)
//! reach the other machine's bridge in steps: connecting
//! ([`DialStop::Connect`]), a WebSocket's handshake
//! ([`DialStop::Handshake`]), and the answers after it. Each waits at most
//! its part of a [`DialBudget`], and one that runs out fails as
//! [`Stalled`], which names the budget, its limit, the time waited and the
//! step. A bridge that took the connection and then answered nothing says
//! so, as that is what a firewall that drops what reaches it looks like.
//! HTTP requests to a bridge go through [`FarBridge`], which reads which
//! step a timeout stopped.

use std::{
    fmt,
    future::Future,
    time::{Duration, Instant},
};

use anyhow::Context as _;

use crate::app::daemon_http::macos_firewall_commands::allow_path_rho_commands;

/// The longest connecting to another machine's bridge waits, its name
/// looked up included.
//
// Tripwire. Measured from a Linux workstation over NetBird 0.80, 10 TCP
// connects to each peer: 14 to 19 ms to two direct peers, 95 to 115 ms to
// a relayed one. 10 s is about 90 times the slowest, and lets the kernel
// send an unanswered SYN again three times (Linux resends at 1, 3 and
// 7 s) while an overlay's path comes up. The ssh step of `rho machines
// link HOST` gives ssh the same (`machines_cli::link`).
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// The longest each step after connecting waits for the other machine:
/// the WebSocket's handshake, or an answer. For an HTTP request it runs
/// from the request's start, connecting and reading the answer included.
//
// Tripwire for a bridge that took the connection and went silent: a link
// code is redeemed in about a millisecond at the bridge (`POST /pair`'s,
// measured in `daemon_http::redeem`), a daemon answers a hello within
// milliseconds, and a relayed NetBird round trip took at most 115 ms
// (above). It is longer than CONNECT_TIMEOUT, so a request that ran out
// of it had connected ([`FarBridge::send`]).
const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);

const _: () = assert!(CONNECT_TIMEOUT.as_millis() < ANSWER_TIMEOUT.as_millis());

/// What a debug build's daemon takes as its [`DialBudget`], as
/// `CONNECT_MS,ANSWER_MS`, so a test of a bridge that never answers needn't
/// wait the release's out. A test of one that takes the connection keeps
/// the release's connect and shortens only the answer: an HTTP request
/// that runs out of its answer then counts as connected, whether or not
/// it had ([`FarBridge::send`]), which only a loopback test can afford.
#[cfg(debug_assertions)]
const BUDGET_VARIABLE: &str = "RHO_TEST_DIAL_BUDGET_MS";

/// How long each step of reaching another machine's bridge may wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DialBudget {
    /// Connecting ([`CONNECT_TIMEOUT`]).
    pub(crate) connect: Duration,
    /// Each step after it ([`ANSWER_TIMEOUT`]).
    pub(crate) answer: Duration,
}

impl DialBudget {
    /// The release's budget.
    const RELEASE: Self = Self {
        connect: CONNECT_TIMEOUT,
        answer: ANSWER_TIMEOUT,
    };

    /// [`Self::RELEASE`], or in a debug build what [`BUDGET_VARIABLE`]
    /// says. Panics on a value that is not two millisecond counts, so a
    /// test's typo fails rather than waiting out the release's.
    pub(crate) fn of_this_process() -> Self {
        #[cfg(debug_assertions)]
        if let Ok(value) = std::env::var(BUDGET_VARIABLE) {
            let parsed = value.split_once(',').and_then(|(connect, answer)| {
                Some((connect.parse::<u64>().ok()?, answer.parse::<u64>().ok()?))
            });
            let Some((connect, answer)) = parsed else {
                panic!("{BUDGET_VARIABLE}={value:?} is not CONNECT_MS,ANSWER_MS");
            };
            return Self {
                connect: Duration::from_millis(connect),
                answer: Duration::from_millis(answer),
            };
        }
        Self::RELEASE
    }

    /// The part of this budget `stop` waits within.
    fn limit(self, stop: DialStop) -> Duration {
        match stop {
            DialStop::Connect => self.connect,
            DialStop::Handshake
            | DialStop::FirstAnswer
            | DialStop::NextAnswer
            | DialStop::Hello => self.answer,
        }
    }

    /// Runs `step`, which is `stop`, within its part of this budget.
    pub(crate) async fn bound<T>(
        self,
        stop: DialStop,
        step: impl Future<Output = T>,
    ) -> Result<T, Stalled> {
        let started = Instant::now();
        let limit = self.limit(stop);
        tokio::time::timeout(limit, step)
            .await
            .map_err(|_| Stalled {
                stop,
                limit,
                waited: started.elapsed(),
            })
    }
}

/// The step of reaching another machine's bridge that ran out of time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DialStop {
    /// Connecting: the other machine took no connection.
    Connect,
    /// A WebSocket's handshake, once connected.
    Handshake,
    /// The answer to the first HTTP request to the bridge, once connected.
    FirstAnswer,
    /// The answer to a later HTTP request, after the bridge answered one.
    NextAnswer,
    /// The other machine's daemon's answer to a link's hello, which reaches
    /// it through a bridge that already answered.
    Hello,
}

/// A step of reaching another machine's bridge that waited out its part of
/// the budget.
#[derive(Clone, Copy, Debug, thiserror::Error)]
pub(crate) struct Stalled {
    pub(crate) stop: DialStop,
    /// The part of the budget it waited within.
    pub(crate) limit: Duration,
    pub(crate) waited: Duration,
}

impl fmt::Display for Stalled {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            stop,
            limit,
            waited,
        } = self;
        let silent = |unanswered: &str| {
            format!(
                "it accepted the connection, then didn't answer {unanswered} within ANSWER_TIMEOUT ({limit:?}; waited {waited:.1?}); a firewall on that machine may be dropping what reaches its bridge; on a Mac, `rho machines link` there says whether the macOS firewall blocks it, and {} allow the rho on its PATH",
                allow_path_rho_commands()
            )
        };
        match stop {
            DialStop::Connect => write!(
                formatter,
                "it took no connection within CONNECT_TIMEOUT ({limit:?}; waited {waited:.1?}); check that the machine is on, awake and on this network"
            ),
            DialStop::Handshake => formatter.write_str(&silent("the WebSocket handshake")),
            DialStop::FirstAnswer => formatter.write_str(&silent("the first request")),
            DialStop::NextAnswer => write!(
                formatter,
                "it answered a request, then didn't answer the next within ANSWER_TIMEOUT ({limit:?}; waited {waited:.1?})"
            ),
            DialStop::Hello => write!(
                formatter,
                "it didn't answer the link's hello within ANSWER_TIMEOUT ({limit:?}; waited {waited:.1?}), though the bridge before it answered; check that rho's daemon there runs, or restart it with `rho daemon restart`"
            ),
        }
    }
}

/// An HTTP client for another machine's bridge, which connects within its
/// budget's connect and waits for each answer, connecting and reading it
/// included, within its answer.
pub(crate) struct FarBridge {
    client: reqwest::Client,
    budget: DialBudget,
}

/// Which answer from a bridge a request waits for ([`FarBridge::send`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    /// The first, as [`DialStop::FirstAnswer`] stops.
    First,
    /// One after the bridge answered another, as [`DialStop::NextAnswer`]
    /// stops.
    Next,
}

/// Why [`FarBridge::send`] has no answer.
#[derive(Debug)]
pub(crate) enum Unsent {
    /// A step ran out of its part of the budget.
    Stalled(Stalled),
    /// The request failed otherwise, as this says.
    Failed(reqwest::Error),
}

impl FarBridge {
    /// A client waiting within `budget`.
    pub(crate) fn new(budget: DialBudget) -> anyhow::Result<Self> {
        let client = crate::reqwest_client_builder()
            // A bridge listens on a private or overlay address, which a
            // proxy for the internet cannot reach.
            .no_proxy()
            // What goes to a bridge, a code or a token, goes only to the
            // address this machine was given, never where it redirects.
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(budget.connect)
            .timeout(budget.answer)
            .build()
            .context("could not make an HTTP client")?;
        Ok(Self { client, budget })
    }

    pub(crate) fn get(&self, url: &str) -> reqwest::RequestBuilder {
        self.client.get(url)
    }

    pub(crate) fn post(&self, url: &str) -> reqwest::RequestBuilder {
        self.client.post(url)
    }

    /// Sends `request`, one of this client's, whose answer is `answer`: its
    /// answer's head. A request that ran out of time without connecting ran out of
    /// the budget's connect, as the request's own timeout, its answer, is
    /// longer; TLS, for a bridge behind an HTTPS proxy, counts as
    /// connecting.
    pub(crate) async fn send(
        &self,
        request: reqwest::RequestBuilder,
        answer: Answer,
    ) -> Result<reqwest::Response, Unsent> {
        let started = Instant::now();
        request.send().await.map_err(|error| {
            if !error.is_timeout() {
                return Unsent::Failed(error);
            }
            let stop = match (error.is_connect(), answer) {
                (true, _) => DialStop::Connect,
                (false, Answer::First) => DialStop::FirstAnswer,
                (false, Answer::Next) => DialStop::NextAnswer,
            };
            Unsent::Stalled(Stalled {
                stop,
                limit: self.budget.limit(stop),
                waited: started.elapsed(),
            })
        })
    }

    /// `response`'s body, read to its end unless it runs past `limit`, the
    /// budget's name and bytes, or past the request's own timeout.
    pub(crate) async fn read_capped(
        &self,
        response: &mut reqwest::Response,
        (name, limit): (&str, usize),
    ) -> Result<Vec<u8>, String> {
        let mut body = Vec::new();
        loop {
            let chunk = match response.chunk().await {
                Ok(Some(chunk)) => chunk,
                Ok(None) => return Ok(body),
                Err(error) if error.is_timeout() => {
                    return Err(format!(
                        "its answer stopped partway, at ANSWER_TIMEOUT ({:?}), which bounds a request and its answer together",
                        self.budget.answer
                    ))
                }
                Err(error) => return Err(format!("its answer broke off: {error}")),
            };
            if body.len() + chunk.len() > limit {
                return Err(format!("its answer ran past {name} ({limit})"));
            }
            body.extend_from_slice(&chunk);
        }
    }
}
