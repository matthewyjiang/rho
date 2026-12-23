//! Who has the keyboard while a request for the person is open: an
//! approval, a questionnaire, or a secret ask.
//!
//! - A request that opens over an empty message box takes the keyboard. One
//!   that opens beside a draft waits, drawn above it: `Tab` goes to the
//!   request, and back.
//! - A key pressed before the person could have read the request was not
//!   meant for it, so it never answers ([`KeyHold`]). Text typed then, or
//!   text the request has no field for, goes to the message box, and the
//!   keyboard with it.
//!
//! The draft itself lives in [`InputUi`] beside the composer mode, so
//! nothing here saves or restores it.

use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

use super::{app_state::InputUi, App, ComposerMode};
use crate::keybindings::ReservedComposerKey;

/// How long a drawn request ignores the keyboard, and how long a pause ends
/// the typing it interrupted. The mean gap between two keystrokes is 239 ms,
/// with a standard deviation of 112 ms (Dhakal et al., "Observations on
/// Typing from 136 Million Keystrokes", CHI 2018), so this spans the gap to
/// the next key of most typing, and is over before a request can be read.
const KEY_HOLD: Duration = Duration::from_millis(350);

/// Whether an open request takes keys yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum KeyHold {
    #[default]
    Released,
    /// Not on screen yet, as clicks wait for too.
    UntilDrawn,
    Until(Instant),
}

impl KeyHold {
    fn holds(self, now: Instant) -> bool {
        match self {
            Self::Released => false,
            Self::UntilDrawn => true,
            Self::Until(end) => now < end,
        }
    }

    fn drawn(&mut self, now: Instant) {
        if *self == Self::UntilDrawn {
            *self = Self::Until(now + KEY_HOLD);
        }
    }

    /// A key ignored at `now` says the typing goes on.
    fn key_ignored(&mut self, now: Instant) {
        if matches!(self, Self::Until(_)) {
            *self = Self::Until(now + KEY_HOLD);
        }
    }
}

/// What had the keyboard when the request opened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Interrupted {
    /// The message box: text not meant for the request is the message's.
    Message,
    /// `/side`, which comes back once the request closes.
    Side,
    /// Any other prompt. Its text may be a key or a password, so it never
    /// reaches the message box.
    #[default]
    Other,
}

/// Where the open request stands with the keyboard.
#[derive(Debug, Default)]
pub(in crate::tui) struct RequestFocus {
    /// The request while the message box has the keyboard.
    beside: Option<ComposerMode>,
    interrupted: Interrupted,
    hold: KeyHold,
}

/// What the keyboard does for an open request, which its key hints say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum RequestKeys {
    /// Its own keys work.
    Active,
    /// It ignores keys for a moment, as it just opened.
    Held,
    /// The message box has the keyboard.
    InMessage,
}

impl RequestKeys {
    /// The request's own key hints, blank while its keys do nothing. The
    /// rows stay, so nothing moves as the keyboard does.
    pub(in crate::tui) fn hints(self, hints: String) -> String {
        match self {
            Self::Active => hints,
            Self::Held | Self::InMessage => String::new(),
        }
    }
}

impl InputUi {
    fn open_request(&mut self, request: ComposerMode, interrupted: Interrupted) {
        let beside_draft = interrupted == Interrupted::Message && self.has_pending_draft();
        let beside = if beside_draft {
            Some(request)
        } else {
            self.set_composer(request);
            None
        };
        *self.request_focus_mut() = RequestFocus {
            beside,
            interrupted,
            hold: KeyHold::UntilDrawn,
        };
    }

    /// The open request, whether or not it has the keyboard; else the
    /// composer mode, which then is no request.
    pub(in crate::tui) fn request_or_composer(&self) -> &ComposerMode {
        self.request_focus()
            .beside
            .as_ref()
            .unwrap_or(self.composer())
    }

    /// [`Self::request_or_composer`], to change it.
    pub(in crate::tui) fn request_or_composer_mut(&mut self) -> &mut ComposerMode {
        if self.request_focus().beside.is_none() {
            return self.composer_mut();
        }
        self.request_focus_mut()
            .beside
            .as_mut()
            .expect("checked just above")
    }

    /// The request to draw above the message box: one that waits beside it,
    /// or one the person went to from a draft.
    pub(in crate::tui) fn request_above_message(&self) -> Option<&ComposerMode> {
        self.request_focus().beside.as_ref().or_else(|| {
            (self.composer().is_request() && self.has_pending_draft()).then(|| self.composer())
        })
    }

    /// Whether the message box is on screen without the keyboard, which the
    /// request above it has.
    pub(in crate::tui) fn message_below_request(&self) -> bool {
        self.composer().is_request() && self.has_pending_draft()
    }

    pub(in crate::tui) fn request_keys(&self, now: Instant) -> RequestKeys {
        if self.request_focus().hold.holds(now) {
            RequestKeys::Held
        } else if self.request_focus().beside.is_some() {
            RequestKeys::InMessage
        } else {
            RequestKeys::Active
        }
    }

    /// Whether the open request still ignores keys, so a frame must follow
    /// once it no longer does.
    pub(in crate::tui) fn request_holds_keys(&self, now: Instant) -> bool {
        self.request_or_composer().is_request() && self.request_keys(now) == RequestKeys::Held
    }

    pub(in crate::tui) fn mark_request_drawn(&mut self, now: Instant) {
        self.request_focus_mut().hold.drawn(now);
    }

    /// Whether the open request reached the screen, so a click can mean it.
    pub(in crate::tui) fn request_drawn(&self) -> bool {
        self.request_focus().hold != KeyHold::UntilDrawn
    }

    /// Moves the keyboard from the message box to the request beside it.
    pub(in crate::tui) fn focus_request(&mut self) {
        if !matches!(self.composer(), ComposerMode::Input) {
            return;
        }
        let Some(mut request) = self.request_focus_mut().beside.take() else {
            return;
        };
        // Going to the form is the first touch of it.
        if let ComposerMode::Questionnaire(questionnaire) = &mut request {
            questionnaire.pause_timeout();
        }
        self.set_composer(request);
        self.request_focus_mut().hold = KeyHold::Released;
        // It was on screen already, so the click that chose it counts.
        self.mark_composer_painted();
    }

    /// Moves the keyboard from the open request to the message box.
    pub(in crate::tui) fn focus_message(&mut self) {
        if !self.composer().is_request() {
            return;
        }
        let request = self.take_composer();
        let focus = self.request_focus_mut();
        focus.beside = Some(request);
        // The person typing the message has seen, or will find, the request.
        focus.hold = KeyHold::Released;
    }
}

impl App {
    /// Opens `request`, which takes the keyboard unless a draft has it.
    pub(super) fn open_request(&mut self, request: ComposerMode) {
        // A paste burst still pending belongs to the composer it began in.
        self.flush_pending_paste_burst();
        let interrupted = match self.input_ui.composer() {
            ComposerMode::Input if !self.surfaces.has_keyboard() => Interrupted::Message,
            ComposerMode::Side => Interrupted::Side,
            _ => Interrupted::Other,
        };
        self.input_ui.open_request(request, interrupted);
    }

    /// Closes the open request and returns it. The keyboard goes back to
    /// the message box, or to `/side` when the request replaced it.
    pub(super) fn close_request(&mut self) -> Option<ComposerMode> {
        let RequestFocus {
            beside,
            interrupted,
            hold: _,
        } = std::mem::take(self.input_ui.request_focus_mut());
        if beside.is_some() {
            return beside;
        }
        if !self.input_ui.composer().is_request() {
            return None;
        }
        let request = self.input_ui.take_composer();
        if interrupted == Interrupted::Side && self.side_chat.is_some() {
            self.input_ui.set_composer(ComposerMode::Side);
        }
        Some(request)
    }

    /// Settles whether `key` is meant for the open request that has the
    /// keyboard, before anything handles it. Returns true when it is used
    /// up: ignored, or a `Tab` to the message box. Text meant for the
    /// message box moves the keyboard there and goes on.
    pub(super) fn settle_request_key(&mut self, key: KeyEvent, now: Instant) -> bool {
        if !self.input_ui.composer().is_request() {
            return false;
        }
        let held = self.input_ui.request_holds_keys(now);
        if let Some(ReservedComposerKey::TextInput(ch)) = ReservedComposerKey::from_key(key) {
            let mut encoded = [0; 4];
            if self.message_takes_text(ch.encode_utf8(&mut encoded), now) {
                self.input_ui.focus_message();
                return false;
            }
        }
        if held {
            self.input_ui.request_focus_mut().hold.key_ignored(now);
            return true;
        }
        if self.input_ui.has_pending_draft() && self.request_ends_at_tab(key) {
            self.input_ui.focus_message();
            self.ctrl_c_streak = 0;
            return true;
        }
        if let ComposerMode::Questionnaire(questionnaire) = self.input_ui.composer_mut() {
            questionnaire.observe_input(&Event::Key(key));
        }
        false
    }

    /// Whether `text`, typed or pasted while a request has the keyboard, is
    /// the message's instead: it came before the request could be read, or
    /// the request has no field for it. A secret prompt keeps whatever is
    /// pasted into it.
    fn message_takes_text(&self, text: &str, now: Instant) -> bool {
        if self.input_ui.request_focus().interrupted != Interrupted::Message {
            return false;
        }
        self.input_ui.request_holds_keys(now)
            || match self.input_ui.composer() {
                ComposerMode::Approval(_) => true,
                ComposerMode::Questionnaire(questionnaire) => !questionnaire.takes_text(text),
                _ => false,
            }
    }

    /// Moves the keyboard to the message box when a paste of `text` is
    /// meant for it.
    pub(super) fn settle_request_paste(&mut self, text: &str) {
        let secret = matches!(self.input_ui.composer(), ComposerMode::SecretAsk(_));
        if !secret && self.message_takes_text(text, Instant::now()) {
            self.input_ui.focus_message();
        }
    }

    /// Whether `key` leaves the request that has the keyboard: `Tab`, past
    /// the last question of a form, or `Shift+Tab` before its first.
    fn request_ends_at_tab(&self, key: KeyEvent) -> bool {
        let back = key.code == KeyCode::BackTab
            || (key.code == KeyCode::Tab && key.modifiers.contains(KeyModifiers::SHIFT));
        let forward = key.code == KeyCode::Tab && key.modifiers.is_empty();
        match self.input_ui.composer() {
            ComposerMode::Approval(_) => forward,
            // A closed one holds the keyboard until dismissed.
            ComposerMode::SecretAsk(ask) => forward && ask.asking(),
            ComposerMode::Questionnaire(questionnaire) => {
                (forward && questionnaire.on_last_question())
                    || (back && questionnaire.on_first_question())
            }
            _ => false,
        }
    }

    /// `Tab` in the message box goes to the request above it. An open
    /// palette keeps its `Tab`.
    pub(super) fn handle_request_tab(&mut self, key: KeyEvent) -> bool {
        let waits = matches!(self.input_ui.composer(), ComposerMode::Input)
            && self.input_ui.request_or_composer().is_request();
        if !waits
            || key.code != KeyCode::Tab
            || !key.modifiers.is_empty()
            || self.active_palette().is_some()
        {
            return false;
        }
        if !self.input_ui.request_holds_keys(Instant::now()) {
            self.input_ui.focus_request();
        }
        self.input_ui.clear_paste_burst();
        self.ctrl_c_streak = 0;
        true
    }
}

#[cfg(test)]
#[path = "request_focus_tests.rs"]
mod tests;
