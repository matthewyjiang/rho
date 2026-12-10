//! How long each step of reaching another machine's bridge may wait, and
//! the failure of one that ran out of time (`docs/mesh.md`, "When linking
//! hangs"). Linking (`super::link`) and keeping a link up (`super::dial`)
//! reach the other machine's bridge in up to three steps: connecting
//! ([`DialStop::Connect`]), the WebSocket's handshake
//! ([`DialStop::Handshake`]), and the first answer after it
//! ([`DialStop::FirstAnswer`]). Each waits at most its part of a
//! [`DialBudget`], and one that runs out fails as [`Stalled`], which names
//! the budget, its limit, the time waited and the step. A step that ran
//! out after the other machine took the connection says so, as that is
//! what a firewall that drops what reaches the bridge looks like.

use std::{
    fmt,
    future::Future,
    time::{Duration, Instant},
};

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
/// the WebSocket's handshake, and the first answer after it. For an HTTP
/// request it runs from the request's start, connecting included.
//
// Tripwire for a bridge that took the connection and went silent: a link
// code is redeemed in about a millisecond at the bridge (`POST /pair`'s,
// measured in `daemon_http::redeem`), a daemon answers a hello within
// milliseconds, and a relayed NetBird round trip took at most 115 ms
// (above). It is longer than CONNECT_TIMEOUT, so a request that ran out
// of it had connected ([`Stalled::of_request`]).
pub(crate) const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);

const _: () = assert!(CONNECT_TIMEOUT.as_millis() < ANSWER_TIMEOUT.as_millis());

/// What a debug build's daemon takes as its [`DialBudget`], as
/// `CONNECT_MS,ANSWER_MS`, so a test of a bridge that never answers needn't
/// wait the release's out.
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
    pub(crate) const RELEASE: Self = Self {
        connect: CONNECT_TIMEOUT,
        answer: ANSWER_TIMEOUT,
    };

    /// [`Self::RELEASE`], or in a debug build what [`BUDGET_VARIABLE`]
    /// says. Panics on a value that is not two increasing millisecond
    /// counts, so a test's typo fails rather than waiting out the
    /// release's.
    pub(crate) fn of_this_process() -> Self {
        #[cfg(debug_assertions)]
        if let Ok(value) = std::env::var(BUDGET_VARIABLE) {
            let parsed = value
                .split_once(',')
                .and_then(|(connect, answer)| Some((connect.parse().ok()?, answer.parse().ok()?)))
                .filter(|(connect, answer): &(u64, u64)| connect < answer);
            let Some((connect, answer)) = parsed else {
                panic!("{BUDGET_VARIABLE}={value:?} is not CONNECT_MS,ANSWER_MS, CONNECT_MS the smaller");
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
            DialStop::Handshake | DialStop::FirstAnswer => self.answer,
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
    /// The WebSocket's handshake, once connected.
    Handshake,
    /// The first answer after connecting and any handshake: to an HTTP
    /// request, or to a link's hello.
    FirstAnswer,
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

impl Stalled {
    /// The stall `error` is, of an HTTP request sent `waited` ago by a
    /// client built with `budget` (`super::link::far_bridge_client`), or
    /// `None` when it is no timeout. A request that ran out of time without
    /// connecting ran out of [`DialBudget::connect`]: the request's own
    /// timeout, [`DialBudget::answer`], is longer. TLS, for a bridge behind
    /// an HTTPS proxy, counts as connecting here.
    pub(crate) fn of_request(
        error: &reqwest::Error,
        budget: DialBudget,
        waited: Duration,
    ) -> Option<Self> {
        if !error.is_timeout() {
            return None;
        }
        let stop = if error.is_connect() {
            DialStop::Connect
        } else {
            DialStop::FirstAnswer
        };
        Some(Self {
            stop,
            limit: budget.limit(stop),
            waited,
        })
    }
}

impl fmt::Display for Stalled {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            stop,
            limit,
            waited,
        } = self;
        let answer = match stop {
            DialStop::Connect => {
                return write!(
                    formatter,
                    "it took no connection within CONNECT_TIMEOUT ({limit:?}; waited {waited:.1?}); check that the machine is on, awake and on this network"
                )
            }
            DialStop::Handshake => "the WebSocket handshake",
            DialStop::FirstAnswer => "the first request",
        };
        write!(
            formatter,
            "it accepted the connection, then didn't answer {answer} within ANSWER_TIMEOUT ({limit:?}; waited {waited:.1?}); a firewall on that machine may be dropping what reaches its bridge, as macOS's application firewall does"
        )
    }
}
