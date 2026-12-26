//! What was told of what keeps a trigger from running, so that the user's
//! hooks hear of each problem once until it is over, also over a restart.

use serde::{Deserialize, Serialize};

use super::limits::DAY;

/// What keeps a trigger from running until something is done about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Problem {
    CheckFailed,
    /// The session of its run could not be opened.
    NotOpened,
    /// The session opened for its run closed before it read that.
    Left,
    /// Its run was given up.
    GivenUp,
}

/// The problems of one trigger told already.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Told {
    check_failed: bool,
    not_opened: bool,
    left: bool,
    given_up: bool,
    /// When it was last told that a due run was held back by the limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    limit: Option<u64>,
}

impl Told {
    pub(super) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Whether `problem` is to be told. From here on it was.
    pub(super) fn begins(&mut self, problem: Problem) -> bool {
        let told = match problem {
            Problem::CheckFailed => &mut self.check_failed,
            Problem::NotOpened => &mut self.not_opened,
            Problem::Left => &mut self.left,
            Problem::GivenUp => &mut self.given_up,
        };
        !std::mem::replace(told, true)
    }

    /// Whether it is to be told at `now` that the limit held back a due run:
    /// once a day, as a busy trigger gets one run back at a time. From here
    /// on it was.
    pub(super) fn limit_begins(&mut self, now: u64) -> bool {
        // On either side: a clock set back must not keep it quiet for longer.
        let is_new = self.limit.is_none_or(|told| told.abs_diff(now) >= DAY);
        if is_new {
            self.limit = Some(now);
        }
        is_new
    }

    /// No hook heard that the limit held back a run.
    pub(super) fn limit_unheard(&mut self) {
        self.limit = None;
    }

    /// A check went through.
    pub(super) fn check_passed(&mut self) {
        self.check_failed = false;
    }

    /// A session read a run.
    pub(super) fn run_read(&mut self) {
        (self.not_opened, self.left, self.given_up) = (false, false, false);
    }
}

#[cfg(test)]
#[path = "told_tests.rs"]
mod tests;
