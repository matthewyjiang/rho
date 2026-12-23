//! What the TUI does when one of the daemon's sessions calls the person
//! (`session_states.rs`): the count above the message box and in the window
//! title, and a notification to an unfocused terminal.
//!
//! A call that starts is told after a moment ([`GRACE`]), if it still
//! stands: a queued follow-up may start the next turn, and the person may be
//! looking at the session in another terminal, which then says it was seen.
//! One TUI tells it: each claims the call first (`told_calls.rs`), and one
//! whose terminal has the focus claims it without a word, as its count
//! already shows it.
//!
//! A daemon that cannot be followed says nothing here; the TUI then
//! notifies of its own session alone (`App::send_notification`).

use std::time::{Duration, Instant};

use ratatui::style::Style;
use rho_protocol::SessionId;

use super::{
    notifications::Notification,
    session_states::{Call, Calling},
    told_calls, App, Theme,
};

/// How long a call stands before it is told.
///
/// Measured in the sandbox: another TUI that shows the session says it was
/// seen, and a queued follow-up starts, within 40 ms of the turn's end.
const GRACE: Duration = Duration::from_secs(1);

/// How much longer a call waits in a TUI that does not show its session, so
/// that the terminal which does tells it.
const ELSEWHERE: Duration = Duration::from_secs(1);

/// The sessions that call the person, as the daemon last said.
#[derive(Debug, Default)]
pub(super) struct SessionCalls {
    /// `None` while nothing follows the daemon's jobs.
    calling: Option<Vec<Calling>>,
    /// The calls that started since and were not told yet, and when they
    /// did.
    untold: Vec<(Calling, Instant)>,
}

/// How many sessions call for the strongest reason any does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CallCount {
    NeedYou(usize),
    Failed(usize),
    Done(usize),
}

impl CallCount {
    pub(super) fn label(self) -> String {
        match self {
            Self::NeedYou(1) => "1 needs you".to_owned(),
            Self::NeedYou(count) => format!("{count} need you"),
            Self::Failed(count) => format!("{count} failed"),
            Self::Done(count) => format!("{count} done"),
        }
    }

    pub(super) fn style(self) -> Style {
        match self {
            Self::NeedYou(_) => Theme::warning(),
            Self::Failed(_) => Theme::error(),
            Self::Done(_) => Theme::success(),
        }
    }
}

impl SessionCalls {
    /// Whether the daemon says which sessions call.
    pub(super) fn followed(&self) -> bool {
        self.calling.is_some()
    }

    /// Takes what the daemon now says. What it says first is where the
    /// sessions stand, not news.
    fn update(&mut self, calling: Option<Vec<Calling>>, now: Instant) {
        if let (Some(before), Some(calling)) = (&self.calling, &calling) {
            for new in calling {
                let known = before.iter().find(|known| known.session == new.session);
                if known.is_none_or(|known| starts(known.call, new.call)) {
                    self.untold.retain(|(old, _)| old.session != new.session);
                    self.untold.push((new.clone(), now));
                }
            }
        } else {
            self.untold.clear();
        }
        self.calling = calling;
    }

    /// How many sessions but `open` call.
    pub(super) fn count_but(&self, open: Option<&str>) -> Option<CallCount> {
        let (mut need, mut failed, mut done) = (0, 0, 0);
        let others = self.calling.iter().flatten();
        for calling in others.filter(|calling| Some(calling.session.as_str()) != open) {
            match calling.call {
                Call::NeedsYou { .. } => need += 1,
                Call::Failed { .. } => failed += 1,
                Call::Done { .. } => done += 1,
            }
        }
        match (need, failed, done) {
            (0, 0, 0) => None,
            (0, 0, done) => Some(CallCount::Done(done)),
            (0, failed, _) => Some(CallCount::Failed(failed)),
            (need, _, _) => Some(CallCount::NeedYou(need)),
        }
    }

    /// How many sessions wait for the person, the open one too.
    fn need_you(&self) -> usize {
        match self.count_but(/*open*/ None) {
            Some(CallCount::NeedYou(count)) => count,
            Some(CallCount::Failed(_) | CallCount::Done(_)) | None => 0,
        }
    }

    /// Takes the calls to tell at `now`, in a terminal that has the focus
    /// or not, whose TUI shows session `open`.
    fn take_due(&mut self, open: Option<&str>, focused: bool, now: Instant) -> Vec<Calling> {
        let calling = self.calling.as_deref().unwrap_or_default();
        let mut due = Vec::new();
        self.untold.retain(|(untold, since)| {
            let Some(stands) = calling
                .iter()
                .find(|calling| calling.session == untold.session && calling.call == untold.call)
            else {
                return false;
            };
            if !focused && now < *since + wait_for(&untold.session, open) {
                return true;
            }
            // How the open session's turns end is always told.
            let news = match untold.call {
                Call::NeedsYou { .. } | Call::Failed { .. } => true,
                Call::Done { for_person, .. } => {
                    for_person || Some(untold.session.as_str()) == open
                }
            };
            if news {
                due.push(stands.clone());
            }
            false
        });
        due
    }

    /// How long until a call is due.
    pub(super) fn due_in(&self, open: Option<&str>, now: Instant) -> Option<Duration> {
        self.untold
            .iter()
            .map(|(untold, since)| *since + wait_for(&untold.session, open))
            .min()
            .map(|due| due.saturating_duration_since(now))
    }
}

/// Whether `new` is another call than `known`, of the same session: a newer
/// request, or a turn's end. An answered request that leaves an older one
/// open is none.
fn starts(known: Call, new: Call) -> bool {
    match (known, new) {
        (Call::NeedsYou { request: known, .. }, Call::NeedsYou { request: new, .. }) => new > known,
        (Call::Failed { ended_at_ms: known }, Call::Failed { ended_at_ms: new })
        | (
            Call::Done {
                ended_at_ms: known, ..
            },
            Call::Done {
                ended_at_ms: new, ..
            },
        ) => new != known,
        (_, Call::NeedsYou { .. } | Call::Failed { .. } | Call::Done { .. }) => true,
    }
}

fn wait_for(session: &SessionId, open: Option<&str>) -> Duration {
    if Some(session.as_str()) == open {
        GRACE
    } else {
        GRACE + ELSEWHERE
    }
}

impl App {
    pub(super) fn show_session_calls(&mut self, calls: Option<Vec<Calling>>) {
        if calls.is_none() {
            // The connection ended; the next read follows the jobs again.
            self.owe_daemon_jobs();
        }
        // A session that is not saved keeps to itself.
        if !self.info.session.no_save {
            self.session_calls.update(calls, Instant::now());
        }
    }

    /// Tells the calls that are due, and names the window. Both loops call
    /// it on each pass.
    pub(super) fn tell_session_calls(&mut self) {
        let open = self.info.session.daemon.id();
        let focused = self.notifier.focused();
        let due = self.session_calls.take_due(open, focused, Instant::now());
        // A terminal that never said it has the focus may not have it, and
        // must not keep the others quiet.
        let claims = if focused {
            self.notifier.reports_focus()
        } else {
            self.notifies()
        };
        if claims {
            let calling = self.session_calls.calling.as_deref().unwrap_or_default();
            for call in due {
                if told_calls::claim(&call, calling) && !focused {
                    self.write_notification(Notification::of(call.call), &call.name);
                }
            }
        }
        self.name_window();
    }

    fn name_window(&mut self) {
        let title = self.info.services.settings.window_title.then(|| {
            let name = self.session_name();
            match self.session_calls.need_you() {
                0 => name,
                count => format!("({count}) {name}"),
            }
        });
        if let Some(bytes) = self.window_title.show(title) {
            super::notifications::write_to_terminal(&bytes);
        }
    }

    /// Names the window again, after a program that had the terminal.
    pub(super) fn rename_window(&self) {
        if let Some(bytes) = self.window_title.show_again() {
            super::notifications::write_to_terminal(&bytes);
        }
    }

    /// The count of the other sessions for the message box's top rule,
    /// longest first; empty when none calls, or while a request is open,
    /// whose own hints that rule then carries.
    pub(super) fn session_call_labels(&self) -> Option<(Vec<String>, Style)> {
        if self.input_ui.request_or_composer().is_request() {
            return None;
        }
        let count = self
            .session_calls
            .count_but(self.info.session.daemon.id())?;
        let label = count.label();
        let with_key = self.sessions_key().map(|key| format!("{label} · {key}"));
        Some((with_key.into_iter().chain([label]).collect(), count.style()))
    }

    /// The key that opens the sessions list, as a person reads it. There is
    /// no such list yet.
    fn sessions_key(&self) -> Option<String> {
        None
    }
}

#[cfg(test)]
#[path = "session_calls_tests.rs"]
mod tests;
