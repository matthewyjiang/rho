//! How long ago something happened, in the words every surface uses. Days
//! are the longest unit, so a list of ages reads in order.

use std::time::Duration;

/// How long ago something happened. A moment after now, as a clock that runs
/// behind has it, counts as now.
#[derive(Clone, Copy, Debug)]
pub struct Age {
    secs: u64,
}

enum Unit {
    Now,
    Minutes(u64),
    Hours(u64),
    Days(u64),
}

impl Age {
    /// The age at `now` of what happened `at`, both unix seconds.
    pub fn since(at: u64, now: u64) -> Self {
        Self {
            secs: now.saturating_sub(at),
        }
    }

    /// For a column that says by itself that it holds ages: `2h`.
    pub fn bare(self) -> String {
        match self.unit() {
            Unit::Now => "now".to_owned(),
            Unit::Minutes(count) => format!("{count}m"),
            Unit::Hours(count) => format!("{count}h"),
            Unit::Days(count) => format!("{count}d"),
        }
    }

    /// For a row or a note: `2h ago`.
    pub fn short(self) -> String {
        match self.unit() {
            Unit::Now => "just now".to_owned(),
            Unit::Minutes(_) | Unit::Hours(_) | Unit::Days(_) => format!("{} ago", self.bare()),
        }
    }

    /// For a sentence: `2 hours ago`.
    pub fn long(self) -> String {
        let (count, unit) = match self.unit() {
            Unit::Now => return "just now".to_owned(),
            Unit::Minutes(count) => (count, "minute"),
            Unit::Hours(count) => (count, "hour"),
            Unit::Days(count) => (count, "day"),
        };
        let plural = if count == 1 { "" } else { "s" };
        format!("{count} {unit}{plural} ago")
    }

    fn unit(self) -> Unit {
        match self.secs {
            0..60 => Unit::Now,
            secs @ 60..3_600 => Unit::Minutes(secs / 60),
            secs @ 3_600..86_400 => Unit::Hours(secs / 3_600),
            secs => Unit::Days(secs / 86_400),
        }
    }
}

impl From<Duration> for Age {
    fn from(age: Duration) -> Self {
        Self {
            secs: age.as_secs(),
        }
    }
}

#[cfg(test)]
#[path = "age_tests.rs"]
mod tests;
