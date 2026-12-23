//! The countdown a questionnaire shows while the daemon would answer it
//! with the agent's fallback at a deadline. The form never submits the
//! fallback itself: an answer it sent would count as the user's own. A form
//! queued behind an older request waits for the daemon to start its clock.

use std::time::{Duration, Instant};

use super::QuestionnaireComposer;
use crate::tui::request_focus::RequestKeys;

/// Once touched, a form stays paused until explicit submit or cancel. There is
/// no idle-resume timer that could submit a user's partially edited answers.
#[derive(Debug)]
pub(super) enum QuestionnaireTimer {
    Running {
        opened: Instant,
        duration: Duration,
        /// What the form continues with: its fallback answers by label.
        continuing: String,
        /// The agent's assumption, when the daemon reports one.
        assumption: Option<String>,
    },
    /// The daemon has not started the clock: an older request is open.
    Waiting {
        continuing: String,
        assumption: Option<String>,
    },
    Paused,
}

impl QuestionnaireComposer {
    /// Counts down `remaining` until the daemon answers with the request's
    /// fallback. Any interaction pauses it.
    pub(in crate::tui) fn count_down_to_fallback(&mut self, remaining: Duration, now: Instant) {
        self.timeout = Some(QuestionnaireTimer::Running {
            opened: now,
            duration: remaining,
            continuing: self.continuing(),
            assumption: self.request.timeout_reason().map(str::to_owned),
        });
    }

    /// Waits for the daemon to start the countdown, as it does once the
    /// requests before this one close. Any interaction pauses it.
    pub(in crate::tui) fn wait_for_countdown(&mut self) {
        self.timeout = Some(QuestionnaireTimer::Waiting {
            continuing: self.continuing(),
            assumption: self.request.timeout_reason().map(str::to_owned),
        });
    }

    /// The daemon started the clock this form waited for: it counts down
    /// `remaining`, unless the person touched the form first.
    pub(in crate::tui) fn start_countdown(&mut self, remaining: Duration, now: Instant) {
        if matches!(self.timeout, Some(QuestionnaireTimer::Waiting { .. })) {
            self.count_down_to_fallback(remaining, now);
        }
    }

    /// The fallback the form continues with, by label.
    fn continuing(&self) -> String {
        self.request.timeout_fallback().map_or_else(
            || "the agent's answers".to_owned(),
            |fallback| {
                crate::questionnaire::fallback_summary(self.request.questions(), fallback.answers())
            },
        )
    }

    pub(in crate::tui) fn observe_input(&mut self, event: &crossterm::event::Event) {
        use crossterm::event::Event;
        if matches!(event, Event::Key(_) | Event::Paste(_) | Event::Mouse(_)) {
            self.pause_timeout();
        }
    }

    /// Deferred paste can edit a newly opened form without another terminal
    /// event. Keep the edit guard with the composer, not in shared paste helpers.
    pub(in crate::tui) fn pause_timeout(&mut self) {
        if self.timeout.is_some() {
            self.timeout = Some(QuestionnaireTimer::Paused);
        }
    }

    pub(in crate::tui) fn timeout_running(&self) -> bool {
        matches!(self.timeout, Some(QuestionnaireTimer::Running { .. }))
    }

    /// Whether the person touched a form that counts down, or waits to.
    pub(in crate::tui) fn timeout_paused(&self) -> bool {
        matches!(self.timeout, Some(QuestionnaireTimer::Paused))
    }

    /// The countdown line at `now`, with the fallback it continues with,
    /// and the agent's assumption to show under it while it runs; `None`
    /// for a form that does not count down.
    pub(super) fn timeout_notice(
        &self,
        now: Instant,
        keys: RequestKeys,
    ) -> Option<(String, Option<&str>)> {
        // Keys in the message box leave the countdown running; the caption
        // above the form says how to go to it.
        let pause = match keys {
            RequestKeys::InMessage
            | RequestKeys::Held {
                above_message: true,
            } => "",
            RequestKeys::Active
            | RequestKeys::AboveMessage
            | RequestKeys::Held {
                above_message: false,
            } => "; any key pauses",
        };
        match self.timeout.as_ref()? {
            QuestionnaireTimer::Running {
                opened,
                duration,
                continuing,
                assumption,
            } => {
                let remaining = duration.saturating_sub(now.saturating_duration_since(*opened));
                let seconds = remaining
                    .as_secs()
                    .saturating_add(u64::from(remaining.subsec_nanos() > 0));
                let clock = format!("{}:{:02}", seconds / 60, seconds % 60);
                Some((
                    format!("Continuing with {continuing} in {clock}{pause}"),
                    assumption.as_deref(),
                ))
            }
            QuestionnaireTimer::Waiting {
                continuing,
                assumption,
            } => Some((
                format!(
                    "Waiting on an earlier request before counting down to {continuing}{pause}"
                ),
                assumption.as_deref(),
            )),
            QuestionnaireTimer::Paused => Some((
                "Countdown paused; submit or cancel to continue".into(),
                None,
            )),
        }
    }
}

#[cfg(test)]
#[path = "timeout_tests.rs"]
mod tests;
