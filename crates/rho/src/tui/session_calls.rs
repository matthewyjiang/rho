//! What the TUI does when one of the daemon's sessions calls the person
//! (`session_states.rs`): the count above the message box and in the window
//! title, and a notification to an unfocused terminal.
//!
//! A call that starts is told after a moment ([`GRACE`]), if it still
//! stands: a queued follow-up may start the next turn, and the person may be
//! looking at the session in another terminal, which then says it was seen.
//! One TUI tells it: each claims the call first (`told_calls.rs`), and one
//! whose terminal has the focus claims it without a word, as its count
//! already shows it. What its count leaves out it leaves to the others.
//!
//! A daemon that cannot be followed says nothing here; the TUI then
//! notifies of its own session alone (`App::send_notification`).

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use ratatui::style::Style;
use rho_protocol::SessionId;

use super::{
    divider::DividerCaption,
    notifications::Notification,
    session_states::{asking, Call, Calling},
    told_calls, App, Theme,
};

/// How long a call stands before it is told.
///
/// Measured (2026-12-23, debug build): a focused TUI that shows the session
/// has it marked seen 3 to 5 ms after the turn's end, and a queued follow-up
/// starts within 25 ms. A second leaves room for a loaded machine.
const GRACE: Duration = Duration::from_secs(1);

/// How much longer a call waits in a TUI that does not show its session, so
/// that the terminal which does tells it.
const ELSEWHERE: Duration = Duration::from_secs(1);

/// The sessions that call the person, as the daemon last said.
#[derive(Debug, Default)]
pub(super) struct SessionCalls {
    /// `None` while nothing follows the daemon's jobs.
    calling: Option<Vec<Calling>>,
    /// Those of them that started since and were not told yet, and when
    /// they did.
    untold: Vec<(Calling, Instant)>,
    /// The latest [`Calling::newest_at_ms`] of each session that was told or
    /// stood at first. Kept while the session does not call: something acted
    /// on may wait again, which is no news.
    told: HashMap<SessionId, u64>,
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
    /// sessions stand, not news. A call that was not told yet when its
    /// session's changes, as when the newer of two requests was answered,
    /// goes on waiting as the call that is left.
    fn update(&mut self, calling: Option<Vec<Calling>>, now: Instant) {
        let untold = std::mem::take(&mut self.untold);
        if let (Some(before), Some(calling)) = (&self.calling, &calling) {
            let since = |new: &Calling| {
                let known = before.iter().find(|known| same_reason(known, new));
                let told = self.told.get(&new.session).copied();
                let stood = known.and_then(|known| known.newest_at_ms).max(told);
                if starts(known.map(|known| &known.call), new, stood) {
                    return Some(now);
                }
                let waits = untold.iter().find(|(old, _)| same_reason(old, new));
                waits
                    .filter(|_| starts(/*known*/ None, new, told))
                    .map(|(_, since)| *since)
            };
            self.untold = calling
                .iter()
                .filter_map(|new| Some((new.clone(), since(new)?)))
                .collect();
        } else {
            for calling in calling.iter().flatten() {
                note_told(&mut self.told, calling);
            }
        }
        self.calling = calling;
    }

    /// How many of the counted sessions but `open` call.
    pub(super) fn count_but(&self, open: Option<&str>) -> Option<CallCount> {
        let (mut need, mut failed, mut done) = (0, 0, 0);
        let counted = self
            .calling
            .iter()
            .flatten()
            .filter(|calling| calling.counted);
        for calling in counted.filter(|calling| Some(calling.session.as_str()) != open) {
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
        // The loops ask on each pass.
        if self.untold.is_empty() {
            return Vec::new();
        }
        let is_due = |(untold, since): &(Calling, Instant)| {
            focused || now >= *since + wait_for(&untold.session, open)
        };
        // A turn that ends just after it left something waiting is told with it.
        let due_asks = asking(
            self.untold
                .iter()
                .filter(|call| is_due(call))
                .map(|(it, _)| it),
        );
        let asks = asking(self.calling.iter().flatten());
        let mut due = Vec::new();
        self.untold.retain(|call| {
            let (untold, _) = call;
            let is_open = Some(untold.session.as_str()) == open;
            // It shows it nowhere; another terminal may have it open.
            if focused && !untold.counted && !is_open {
                return false;
            }
            if !is_due(call) && !due_asks.contains(&untold.session) {
                return true;
            }
            let news = match untold.call {
                Call::NeedsYou { .. } | Call::Failed { .. } => true,
                // How the open session's turns end is always told. Of another
                // that still needs the person it is only claimed.
                Call::Done { for_person, .. } => {
                    is_open || (for_person && (focused || !asks.contains(&untold.session)))
                }
            };
            if news {
                if matches!(untold.call, Call::NeedsYou { .. }) {
                    note_told(&mut self.told, untold);
                }
                due.push(untold.clone());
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

/// Notes that what waits on the surfaces of `calling` is no news from now on.
fn note_told(told: &mut HashMap<SessionId, u64>, calling: &Calling) {
    if let Some(at) = calling.newest_at_ms {
        told.insert(calling.session.clone(), at);
    }
}

/// Whether both are the same session's, and it calls for the same reason.
fn same_reason(one: &Calling, other: &Calling) -> bool {
    let reason = |calling: &Calling| std::mem::discriminant(&calling.call);
    one.session == other.session && reason(one) == reason(other)
}

/// Whether `new` is another call than `known`, of the same session and
/// reason: a request that was not the person's before, something on its
/// surfaces that waits since later than `stood`, or a turn's end. One of
/// several answered is none.
fn starts(known: Option<&Call>, new: &Calling, stood: Option<u64>) -> bool {
    match (known, &new.call) {
        (_, Call::NeedsYou { .. }) if new.newest_at_ms > stood => true,
        (
            Some(Call::NeedsYou {
                requests: known, ..
            }),
            Call::NeedsYou { requests: new, .. },
        ) => new.iter().any(|request| !known.contains(request)),
        // With no request, only what waits on its surfaces calls, or a
        // daemon that does not say for what.
        (_, Call::NeedsYou { requests, .. }) => !requests.is_empty() || new.newest_at_ms.is_none(),
        (Some(Call::Failed { ended_at_ms: known }), Call::Failed { ended_at_ms: new })
        | (
            Some(Call::Done {
                ended_at_ms: known, ..
            }),
            Call::Done {
                ended_at_ms: new, ..
            },
        ) => new != known,
        (_, Call::Failed { .. } | Call::Done { .. }) => true,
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
            // The next read that finds a daemon follows its jobs again. It
            // never starts one.
            self.owe_daemon_jobs();
        }
        self.session_calls.update(calls, Instant::now());
    }

    /// Tells the calls that are due, and names the window. Both loops call
    /// it on each pass.
    pub(super) fn tell_session_calls(&mut self) {
        let open = self.info.session.daemon.id();
        let focused = self.notifier.focused();
        let mut due = self.session_calls.take_due(open, focused, Instant::now());
        if self.info.session.no_save {
            // Tells, and claims, its own session alone.
            due.retain(|due| Some(due.session.as_str()) == open);
        }
        // A terminal that never said it has the focus may not have it, and
        // must not keep the others quiet.
        let claims = if focused {
            self.notifier.reports_focus()
        } else {
            self.notifies()
        };
        if claims && !due.is_empty() {
            let calling = self.session_calls.calling.as_deref().unwrap_or_default();
            for claimed in told_calls::claim(due, calling) {
                // Says nothing in a focused terminal.
                self.write_notification(Notification::of(&claimed.call), &claimed.name);
            }
        }
        self.name_window();
    }

    fn name_window(&mut self) {
        let title = self.info.services.settings.window_title.then(|| {
            let name = self.session_name();
            match self.session_calls.need_you() {
                count if count > 0 && !self.info.session.no_save => format!("({count}) {name}"),
                _ => name,
            }
        });
        if let Some(bytes) = self.window_title.show(title) {
            super::notifications::write_to_terminal(&bytes);
        }
    }

    /// The count of the other sessions for the message box's top rule;
    /// `None` when none calls, under `--no-save`, or while a request is
    /// open, whose own keys that rule then carries.
    pub(super) fn session_calls_caption(&self) -> Option<DividerCaption> {
        if self.info.session.no_save || self.input_ui.request_or_composer().is_request() {
            return None;
        }
        let count = self
            .session_calls
            .count_but(self.info.session.daemon.id())?;
        let label = count.label();
        let with_key = self.sessions_key().map(|key| format!("{label} · {key}"));
        DividerCaption::new(with_key.into_iter().chain([label]), count.style())
    }

    /// The key that opens the sessions list, as a person reads it.
    fn sessions_key(&self) -> Option<String> {
        let key = self.info.runtime.keybindings.open_sessions.as_ref()?;
        Some(key.chrome_label())
    }
}

#[cfg(test)]
#[path = "session_calls_tests.rs"]
mod tests;
