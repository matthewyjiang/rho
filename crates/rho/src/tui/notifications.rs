//! Whether the person sees the session: desktop notifications for when a turn
//! ends or needs them while the terminal is unfocused, and when to tell the
//! daemon they saw it (`rho/session/seen`).
//!
//! Approval and questionnaire prompts notify at once. How a turn ended
//! ([`TerminalNotifier::turn_ended`]) is held until the event loop is about
//! to wait for input ([`TerminalNotifier::take_ready`]), so queued follow-ups
//! notify once at the end instead of after every turn. A session at rest is
//! held the same way until the person looks at it
//! ([`TerminalNotifier::take_seen`]).
//!
//! These say only what happens in the open session, for a daemon that does
//! not say which sessions call the person; `session_calls.rs` has the rest.

use std::io::{self, Write};

use crossterm::event::Event;

use super::{session_states::Call, UserWait};

/// How the host terminal is asked to get the user's attention.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NotificationChannel {
    /// OSC 9 desktop notification (iTerm2, WezTerm, Ghostty, kitty).
    Osc9,
    /// Plain BEL. Terminals and multiplexers map it to a sound, dock bounce,
    /// or tab marker.
    Bell,
}

impl NotificationChannel {
    /// Picks a channel from the terminal's environment. Multiplexers come
    /// first: they swallow OSC 9 but forward BEL, and they inherit variables
    /// such as `KITTY_WINDOW_ID` from the outer terminal.
    pub(super) fn detect(get_var: impl Fn(&str) -> Option<String>) -> Self {
        let var = |key| get_var(key).unwrap_or_default();
        if !var("TMUX").is_empty() || !var("STY").is_empty() {
            return Self::Bell;
        }
        if !var("KITTY_WINDOW_ID").is_empty() {
            return Self::Osc9;
        }
        let osc9 = matches!(
            var("TERM_PROGRAM").as_str(),
            "iTerm.app" | "WezTerm" | "ghostty"
        ) || matches!(var("TERM").as_str(), "xterm-kitty" | "xterm-ghostty");
        if osc9 {
            Self::Osc9
        } else {
            Self::Bell
        }
    }

    /// Bytes that deliver `message` about `session` on this channel. The
    /// name goes last, where a terminal may cut it.
    fn encode(self, message: &str, session: &str) -> Vec<u8> {
        match self {
            Self::Osc9 => {
                // A control character would end the sequence early.
                let session = session.replace(char::is_control, " ");
                format!("\x1b]9;rho: {message} · {session}\x07").into_bytes()
            }
            Self::Bell => b"\x07".to_vec(),
        }
    }
}

/// What a notification says happened in the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Notification {
    TurnFinished,
    TurnFailed,
    /// A prompt now waits on the user.
    Wait(UserWait),
}

impl Notification {
    /// What to say of a session's `call`.
    pub(super) const fn of(call: &Call) -> Self {
        match call {
            Call::NeedsYou { wait, .. } => Self::Wait(*wait),
            Call::Failed { .. } => Self::TurnFailed,
            Call::Done { .. } => Self::TurnFinished,
        }
    }

    const fn message(self) -> &'static str {
        match self {
            Self::TurnFinished => "turn finished",
            Self::TurnFailed => "turn failed",
            Self::Wait(wait) => wait.message(),
        }
    }
}

/// Decides when to notify and when the session was seen. Owned by the TUI
/// app; holds no terminal handle. Whether notifications are enabled at all is
/// the caller's policy.
#[derive(Debug)]
pub(super) struct TerminalNotifier {
    channel: NotificationChannel,
    /// Terminals report focus changes, not the initial focus. The user just
    /// launched Rho, so start focused; terminals without focus reporting
    /// never notify, and count as watched.
    focused: bool,
    /// Whether the terminal ever said where the focus is.
    reports_focus: bool,
    /// How the last turn ended, if the event loop has not waited for input
    /// since.
    ended_turn: Option<Notification>,
    /// The session came to rest, and the person has not looked at it since.
    unseen: bool,
}

impl TerminalNotifier {
    pub(super) fn new(channel: NotificationChannel) -> Self {
        Self {
            channel,
            focused: true,
            reports_focus: false,
            ended_turn: None,
            unseen: false,
        }
    }

    /// Tracks terminal focus. Call for every terminal event before any
    /// exclusive screen consumes it.
    pub(super) fn observe_focus(&mut self, event: &Event) {
        match event {
            Event::FocusGained | Event::FocusLost => {
                self.focused = *event == Event::FocusGained;
                self.reports_focus = true;
            }
            Event::Key(_) | Event::Mouse(_) | Event::Paste(_) | Event::Resize(..) => {}
        }
    }

    pub(super) fn focused(&self) -> bool {
        self.focused
    }

    pub(super) fn reports_focus(&self) -> bool {
        self.reports_focus
    }

    /// Holds what to say of the turn that just ended, in place of any turn
    /// before it: `None` for one the user stopped.
    pub(super) fn turn_ended(&mut self, says: Option<Notification>) {
        self.ended_turn = says;
    }

    /// What to say of the last turn once the event loop is about to wait for
    /// input.
    pub(super) fn take_ready(&mut self) -> Option<Notification> {
        self.ended_turn.take()
    }

    /// Bytes that tell an unfocused terminal of `notification` in the
    /// session named `session`.
    pub(super) fn encode(&self, notification: Notification, session: &str) -> Option<Vec<u8>> {
        (!self.focused).then(|| self.channel.encode(notification.message(), session))
    }

    /// The followed session shows at rest: attached so, or its turn ended.
    pub(super) fn session_rested(&mut self) {
        self.unseen = true;
    }

    /// Whether the person now sees the session for the first time since it
    /// came to rest. `on_screen` is whether the terminal shows it.
    pub(super) fn take_seen(&mut self, on_screen: bool) -> bool {
        self.focused && on_screen && std::mem::take(&mut self.unseen)
    }
}

/// Writes cursor-neutral terminal reports straight to the terminal. OSC 9,
/// OSC 7501, and BEL do not move the cursor, so this is safe between frames.
pub(super) fn write_to_terminal(bytes: &[u8]) {
    let mut stdout = io::stdout().lock();
    // Best effort: a lost report is not worth failing the turn over.
    let _ = stdout.write_all(bytes).and_then(|()| stdout.flush());
}

#[cfg(test)]
#[path = "notifications_tests.rs"]
mod tests;
