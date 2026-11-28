//! The countdown a questionnaire shows while the daemon would answer it
//! with the agent's fallback at a deadline. The form never submits the
//! fallback itself: an answer it sent would count as the user's own.

use std::time::{Duration, Instant};

use super::QuestionnaireComposer;

/// Once touched, a form stays paused until explicit submit or cancel. There is
/// no idle-resume timer that could submit a user's partially edited answers.
#[derive(Debug)]
pub(super) enum QuestionnaireTimer {
    Running { opened: Instant, duration: Duration },
    Paused,
}

impl QuestionnaireComposer {
    /// Counts down `remaining` until the daemon answers with the request's
    /// fallback. Any interaction pauses it.
    pub(in crate::tui) fn count_down_to_fallback(&mut self, remaining: Duration, now: Instant) {
        self.timeout = Some(QuestionnaireTimer::Running {
            opened: now,
            duration: remaining,
        });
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

    /// The countdown line at `now`, with the fallback it continues with,
    /// and the agent's assumption to show under it while it runs; `None`
    /// for a form that does not count down.
    pub(super) fn timeout_notice(&self, now: Instant) -> Option<(String, Option<&str>)> {
        match self.timeout.as_ref()? {
            QuestionnaireTimer::Running { opened, duration } => {
                let remaining = duration.saturating_sub(now.saturating_duration_since(*opened));
                let seconds = remaining
                    .as_secs()
                    .saturating_add(u64::from(remaining.subsec_nanos() > 0));
                let clock = format!("{}:{:02}", seconds / 60, seconds % 60);
                let summary = self.request.timeout_fallback().map(|fallback| {
                    crate::questionnaire::fallback_summary(
                        self.request.questions(),
                        fallback.answers(),
                    )
                });
                // A model that gave no assumption gets the summary as one,
                // which the countdown line already says.
                let assumption = self
                    .request
                    .timeout_reason()
                    .filter(|reason| summary.as_deref() != Some(*reason));
                let summary = summary.as_deref().unwrap_or("the agent's answers");
                Some((
                    format!("Continuing with {summary} in {clock}; any key pauses"),
                    assumption,
                ))
            }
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
