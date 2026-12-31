//! Puts back together a paste whose opening crossterm lost.
//!
//! crossterm 0.29 reads `ESC ESC` as one Esc key and drops both bytes. When a
//! terminal sends Esc as a bare `ESC` and a bracketed paste (`ESC [200~`)
//! follows in the same read, the second `ESC` was the paste's, so its text
//! arrives as keys: Esc, `[200~`, then every pasted character. A newline in it
//! would submit a prompt, and a letter could run a vim command (rho #2658).
//!
//! [`LostPaste`] recognizes that opening by the keys and by how fast they
//! follow each other, and turns what comes after into one [`Event::Paste`].
//! crossterm drops the closing `ESC [201~` without an event, so a pause has to
//! end the paste. Escape sequences inside it are already decoded or dropped,
//! and cannot be restored. A crossterm that keeps the second `ESC` makes this
//! file unnecessary (rho #2698).

use std::{collections::VecDeque, time::Duration};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use tokio::time::Instant;

/// What remains of a paste's opening once its `ESC` is lost.
const OPENING: &[u8] = b"[200~";

/// The paste's end. crossterm drops it unless a read ended after its `ESC`.
const CLOSING: &str = "\x1b[201~";

/// Longest wait between the keys of the opening. They come from one read, so
/// only crossterm's hand-over between threads separates them: 7 ms at most
/// over 126,000 keys, measured partly with two busy loops per core. This
/// leaves room for a worse stall and is still faster than anyone types them. A
/// `[` typed right after Esc is held back this long at most.
const OPENING_GAP: Duration = Duration::from_millis(100);

/// The pause that ends the paste. It has to outlast a stall in the middle,
/// after which the rest would be typed: a lost packet makes Linux wait at
/// least 200 ms before it resends (`TCP_RTO_MIN`), plus the way there. The
/// paste shows only after the pause, so nobody answers it with Enter earlier.
/// A key pressed blindly within the pause joins the paste, so Enter becomes a
/// newline, which is the safe mistake.
const PASTE_GAP: Duration = Duration::from_millis(300);

#[derive(Default)]
pub(super) struct LostPaste {
    state: State,
    /// When the wait for the next event began. Counted only from the moment
    /// someone listens, so time the caller spends elsewhere is not a pause.
    waiting_since: Option<Instant>,
    ready: VecDeque<Event>,
}

#[derive(Default)]
enum State {
    #[default]
    Passing,
    /// After Esc: this many keys of [`OPENING`] have arrived and are held.
    Opening { matched: usize },
    /// The text pasted so far.
    Pasting(String),
}

impl LostPaste {
    /// The next event to handle. The wait starts over after it: what arrives
    /// while the caller handles it only shows once someone listens again.
    pub(super) fn pop(&mut self) -> Option<Event> {
        let event = self.ready.pop_front()?;
        self.waiting_since = None;
        Some(event)
    }

    /// When to call [`Self::pause`] if no event arrives, for a caller that
    /// starts waiting at `now`. `None` while nothing depends on a pause.
    pub(super) fn deadline(&mut self, now: Instant) -> Option<Instant> {
        let gap = match self.state {
            State::Passing => return None,
            State::Opening { .. } => OPENING_GAP,
            State::Pasting(_) => PASTE_GAP,
        };
        Some(*self.waiting_since.get_or_insert(now) + gap)
    }

    /// Takes the next event from the terminal.
    pub(super) fn push(&mut self, event: Event) {
        // The terminal reports these whenever they happen, also in the middle
        // of a paste, and they are not part of it.
        match event {
            Event::Resize(..) | Event::FocusGained | Event::FocusLost => {
                self.ready.push_back(event);
                return;
            }
            // May also be decoded from the pasted text, which must not click.
            // It starts no new wait, or a moving mouse would keep the paste open.
            Event::Mouse(_) if matches!(self.state, State::Pasting(_)) => return,
            Event::Mouse(_) | Event::Key(_) | Event::Paste(_) => {}
        }
        self.waiting_since = None;
        match &mut self.state {
            State::Opening { matched } if event == typed(OPENING[*matched]) => {
                *matched += 1;
                if *matched == OPENING.len() {
                    self.state = State::Pasting(String::new());
                }
            }
            State::Pasting(text) => match event {
                Event::Key(key) => {
                    push_key_text(text, key);
                    if text.ends_with(CLOSING) {
                        text.truncate(text.len() - CLOSING.len());
                        self.pause();
                    }
                }
                // A whole paste of its own: the lost one ended before it.
                event => {
                    self.pause();
                    self.ready.push_back(event);
                }
            },
            State::Passing | State::Opening { .. } => {
                self.pause();
                if event == Event::Key(KeyCode::Esc.into()) {
                    self.state = State::Opening { matched: 0 };
                }
                self.ready.push_back(event);
            }
        }
    }

    /// Nothing more belongs together: releases what was held back.
    pub(super) fn pause(&mut self) {
        self.waiting_since = None;
        match std::mem::take(&mut self.state) {
            State::Passing => {}
            State::Opening { matched } => self
                .ready
                .extend(OPENING[..matched].iter().copied().map(typed)),
            State::Pasting(text) => self.ready.push_back(Event::Paste(text)),
        }
    }
}

/// The event crossterm reports for a typed ASCII character of [`OPENING`].
fn typed(byte: u8) -> Event {
    Event::Key(KeyCode::Char(char::from(byte)).into())
}

/// Appends the bytes crossterm decoded `key` from. Keys that only escape
/// sequences give, such as arrows, have no text.
fn push_key_text(text: &mut String, key: KeyEvent) {
    if key.kind == KeyEventKind::Release {
        return;
    }
    let ch = match key.code {
        KeyCode::Enter => '\r',
        KeyCode::Tab => '\t',
        KeyCode::Backspace => '\x7f',
        KeyCode::Esc => '\x1b',
        KeyCode::Char(ch) if key.modifiers.contains(KeyModifiers::CONTROL) => match ch {
            ' ' => '\0',
            'a'..='z' => char::from(ch as u8 - b'a' + 1),
            '4'..='7' => char::from(ch as u8 - b'4' + 0x1c),
            _ => return,
        },
        KeyCode::Char(ch) => ch,
        _ => return,
    };
    if key.modifiers.contains(KeyModifiers::ALT) {
        text.push('\x1b');
    }
    text.push(ch);
}

#[cfg(test)]
#[path = "lost_paste_tests.rs"]
mod tests;
