//! Logging what an HTTP server refuses, or fails to do, without letting
//! anyone who reaches it fill its log: each [`WINDOW`] logs its
//! first [`REFUSALS_LOGGED`] lines, then one naming the limit, and the next
//! window's first line says how many were left out.

use std::{
    fmt,
    sync::{Mutex, PoisonError},
    time::Duration,
};

use tokio::time::Instant;

/// How many refused pairings each [`WINDOW`] logs one line for.
//
// A person's mistakes are a few a minute: each wrong, used or expired code
// needs a new pairing string from another device first. One loopback
// client was refused 2000 times in 133 ms (one Linux machine, after the
// store-free checks), about 15 000 lines a second unthrottled, past
// journald's default limit for a service (`RateLimitBurst=10000` per
// 30 s), which then drops the bridge's other lines too.
const REFUSALS_LOGGED: usize = 10;

/// How long each window of logged refusals lasts: a minute, as a person
/// reads the log.
const WINDOW: Duration = Duration::from_secs(60);

/// One kind of line, such as "refused pairings", logged at most
/// [`REFUSALS_LOGGED`] times a [`WINDOW`].
pub(crate) struct RefusalLog {
    /// What the lines are, as the lines about the limit name them.
    what: &'static str,
    window: Mutex<Option<Window>>,
}

struct Window {
    began: Instant,
    logged: usize,
    left_out: usize,
}

/// What [`RefusalLog::admit`] decided for one refusal.
#[derive(Debug, PartialEq, Eq)]
enum Logged {
    /// Log it, after saying how many the window before left out, if any.
    Yes { left_out: usize },
    /// The first past [`REFUSALS_LOGGED`]: say it and the rest of the
    /// window are left out, and count it.
    LimitReached,
    /// Count it only.
    LeftOut,
}

impl RefusalLog {
    /// Lines that are `what`, such as "refused
    /// pairings".
    pub(crate) const fn new(what: &'static str) -> Self {
        Self {
            what,
            window: Mutex::new(None),
        }
    }

    /// Logs `line`, unless this window already logged
    /// [`REFUSALS_LOGGED`].
    pub(crate) fn log(&self, line: fmt::Arguments<'_>) {
        let Self { what, .. } = self;
        match self.admit(Instant::now()) {
            Logged::Yes { left_out } => {
                if left_out > 0 {
                    tracing::warn!(target: "rho_coding_agent::app::http_refusal_log",
                        "left {left_out} more {what} out of the log, past {REFUSALS_LOGGED} per {WINDOW:?}"
                    );
                }
                tracing::warn!(target: "rho_coding_agent::app::http_refusal_log", "{line}");
            }
            Logged::LimitReached => {
                tracing::warn!(target: "rho_coding_agent::app::http_refusal_log",
                    "logged {REFUSALS_LOGGED} {what} within {WINDOW:?}; leaving the rest of this window's out of the log, from this one on"
                )
            }
            Logged::LeftOut => {}
        }
    }

    /// Whether a line at `now` is logged.
    fn admit(&self, now: Instant) -> Logged {
        let mut window = self.window.lock().unwrap_or_else(PoisonError::into_inner);
        let left_out = match &mut *window {
            Some(current) if now.duration_since(current.began) < WINDOW => {
                if current.logged >= REFUSALS_LOGGED {
                    current.left_out += 1;
                    return if current.left_out == 1 {
                        Logged::LimitReached
                    } else {
                        Logged::LeftOut
                    };
                }
                current.logged += 1;
                return Logged::Yes { left_out: 0 };
            }
            Some(ended) => ended.left_out,
            None => 0,
        };
        *window = Some(Window {
            began: now,
            logged: 1,
            left_out: 0,
        });
        Logged::Yes { left_out }
    }
}

#[cfg(test)]
#[path = "http_refusal_log_tests.rs"]
mod tests;
