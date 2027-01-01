//! Who has the keyboard while a request for the person is open: an
//! approval, a questionnaire, or a secret ask.
//!
//! - A request that opens over an empty message box takes the keyboard. One
//!   that opens beside a draft waits, drawn above it: `Tab` goes to the
//!   request, and back. What the bot asks always waits so.
//! - `Esc` leaves an approval or a form open and goes to the message box,
//!   where it means what it always does. It never answers.
//! - One that opens while the keyboard is on the transcript's cards waits
//!   the same way, so no key pressed for a card answers it.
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
use rho_sessions::keybindings::ReservedComposerKey;

/// How long a drawn request ignores the keyboard, and how long a pause ends
/// the typing it interrupted. The mean gap between two keystrokes is 239 ms,
/// with a standard deviation of 112 ms (Dhakal et al., "Observations on
/// Typing from 136 Million Keystrokes", CHI 2018), so this spans the gap to
/// the next key of most typing, and is over before a request can be read.
pub(super) const KEY_HOLD: Duration = Duration::from_millis(350);

/// Whether an open request takes keys yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::tui) enum KeyHold {
    #[default]
    Released,
    /// Not on screen yet, as clicks wait for too.
    UntilDrawn,
    Until(Instant),
}

impl KeyHold {
    /// For a question opened at `now` by a key, which is drawn at once.
    pub(in crate::tui) fn opened(now: Instant) -> Self {
        Self::Until(now + KEY_HOLD)
    }

    pub(in crate::tui) fn holds(self, now: Instant) -> bool {
        match self {
            Self::Released => false,
            Self::UntilDrawn => true,
            Self::Until(end) => now < end,
        }
    }

    /// When the pause under way ends.
    pub(in crate::tui) fn until(self) -> Option<Instant> {
        match self {
            Self::Until(end) => Some(end),
            Self::Released | Self::UntilDrawn => None,
        }
    }

    /// A frame begun at `now` shows the request.
    pub(in crate::tui) fn drawn(&mut self, now: Instant) {
        match *self {
            Self::UntilDrawn => *self = Self::Until(now + KEY_HOLD),
            Self::Until(end) if now >= end => *self = Self::Released,
            Self::Until(_) | Self::Released => {}
        }
    }

    /// A key or paste ignored at `now` says the typing goes on, so what
    /// follows it is not the request's either.
    pub(in crate::tui) fn key_ignored(&mut self, now: Instant) {
        if *self != Self::UntilDrawn {
            *self = Self::Until(now + KEY_HOLD);
        }
    }
}

/// What had the keyboard when the request opened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Interrupted {
    /// Text not meant for the request is the message's.
    Message,
    /// The cards keep the keyboard even with an empty draft.
    Cards,
    /// `/side`, which comes back once the request closes, unless the person
    /// went to the message box since.
    Side,
    /// A dock, which stays open. The request takes the
    /// keyboard once it closes.
    Dock,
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
    /// The message box, or the cards above it, has had the keyboard since the
    /// request opened. The box then stays on screen though empty, so the request's choices never move
    /// under the pointer.
    left: bool,
    interrupted: Interrupted,
    hold: KeyHold,
}

impl RequestFocus {
    /// Whatever the request interrupted, the person is at the message now.
    fn at_message(&mut self) {
        self.left = true;
        self.interrupted = Interrupted::Message;
    }
}

/// What the keyboard does for an open request, which its key hints say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum RequestKeys {
    /// Its own keys work.
    Active,
    /// Its own keys work, and `Tab` ends at the message box below it.
    AboveMessage,
    /// It ignores keys for a moment, as it just opened.
    Held { above_message: bool },
    /// The message box has the keyboard.
    InMessage,
}

impl RequestKeys {
    /// The request's own key hints, blank while its keys do nothing. The
    /// rows stay, so nothing moves as the keyboard does.
    pub(in crate::tui) fn hints(self, hints: String) -> String {
        match self {
            Self::Active | Self::AboveMessage => hints,
            Self::Held { .. } | Self::InMessage => String::new(),
        }
    }
}

/// Where text goes that is typed or pasted while a request has the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextTarget {
    Request,
    Message,
    /// Nowhere: it was meant for the prompt the request interrupted.
    Nowhere,
}

/// Whether `request` leaves the keyboard to the message box also when that
/// is empty.
fn waits_beside(request: &ComposerMode) -> bool {
    matches!(request, ComposerMode::Approval(approval) if approval.waits_beside())
}

impl InputUi {
    fn open_request(&mut self, request: ComposerMode, interrupted: Interrupted) {
        let waits = match interrupted {
            Interrupted::Message => self.message_has_content() || waits_beside(&request),
            // It shows the request too, and holds what is typed there.
            Interrupted::Dock | Interrupted::Cards => true,
            Interrupted::Side | Interrupted::Other => false,
        };
        let beside = if waits {
            Some(request)
        } else {
            self.set_composer(request);
            None
        };
        let left = waits && matches!(interrupted, Interrupted::Message | Interrupted::Cards);
        // The `/side` that a request answered in the list had interrupted.
        let interrupted = match (interrupted, self.request_focus().interrupted) {
            (Interrupted::Dock, Interrupted::Side) => Interrupted::Side,
            (interrupted, _) => interrupted,
        };
        *self.request_focus_mut() = RequestFocus {
            beside,
            left,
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
    /// or one the person went to from a draft. Another prompt opened since
    /// has the rows and the clicks to itself until it closes.
    pub(in crate::tui) fn request_above_message(&self) -> Option<&ComposerMode> {
        match self.composer() {
            ComposerMode::Input => self.request_focus().beside.as_ref(),
            composer => self.message_below_request().then_some(composer),
        }
    }

    /// Whether the message box is on screen without the keyboard, which the
    /// request above it has.
    pub(in crate::tui) fn message_below_request(&self) -> bool {
        self.composer().is_request() && (self.message_has_content() || self.request_focus().left)
    }

    pub(in crate::tui) fn request_keys(&self, now: Instant) -> RequestKeys {
        if self.request_focus().hold.holds(now) {
            RequestKeys::Held {
                above_message: self.request_above_message().is_some(),
            }
        } else if self.request_focus().beside.is_some() {
            RequestKeys::InMessage
        } else if self.message_below_request() {
            RequestKeys::AboveMessage
        } else {
            RequestKeys::Active
        }
    }

    /// Whether the open request still ignores keys.
    fn request_holds_keys(&self, now: Instant) -> bool {
        self.composer().is_request() && self.request_focus().hold.holds(now)
    }

    /// Whether the session's screen shows the open request.
    fn request_on_screen(&self) -> bool {
        self.composer().is_request() || self.request_above_message().is_some()
    }

    /// Whether a key pressed at `now` in the message box may still be one
    /// held down for a request that just closed. Each such key starts the
    /// pause again.
    pub(in crate::tui) fn key_meant_for_closed_request(&mut self, now: Instant) -> bool {
        let held = self.request_focus().hold.holds(now);
        if held {
            self.request_focus_mut().hold.key_ignored(now);
        }
        held
    }

    /// The frame begun at `now` shows the open request, if one is on screen.
    pub(in crate::tui) fn mark_request_drawn(&mut self, now: Instant) {
        if self.request_on_screen() {
            self.request_focus_mut().hold.drawn(now);
        }
    }

    /// Whether the open request reached the screen, so a click can mean it.
    pub(in crate::tui) fn request_drawn(&self) -> bool {
        self.request_focus().hold != KeyHold::UntilDrawn
    }

    /// Moves the keyboard from the message box to the request beside it.
    fn focus_request(&mut self) {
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
    }

    /// Gives the keyboard back to a request that waited while the list of all
    /// sessions or the transcript's cards had it, as if the request just
    /// opened: not from a draft the person was at, and not to a key meant for
    /// the list or a card.
    pub(in crate::tui) fn resume_request(&mut self) {
        if !matches!(self.composer(), ComposerMode::Input) {
            return;
        }
        let from_message = matches!(
            self.request_focus().interrupted,
            Interrupted::Message | Interrupted::Cards | Interrupted::Dock
        );
        let waits = self
            .request_focus()
            .beside
            .as_ref()
            .is_some_and(waits_beside);
        if from_message && (waits || self.message_has_content()) {
            self.request_focus_mut().at_message();
        } else if let Some(request) = self.request_focus_mut().beside.take() {
            self.set_composer(request);
            self.request_focus_mut().hold = KeyHold::UntilDrawn;
        }
    }

    /// Moves the keyboard from the open request to the message box.
    fn focus_message(&mut self) {
        if !self.composer().is_request() {
            return;
        }
        self.put_request_aside();
        let focus = self.request_focus_mut();
        focus.at_message();
        // The person typing the message has seen, or will find, the request.
        focus.hold = KeyHold::Released;
    }

    /// Takes the keyboard from the open request, which waits.
    fn put_request_aside(&mut self) {
        if self.composer().is_request() {
            let request = self.take_composer();
            self.request_focus_mut().beside = Some(request);
        }
    }
}

impl App {
    /// Whether the request on screen still says it ignores keys, so a frame
    /// must follow, also one drawn just before the pause ended.
    pub(super) fn request_awaits_keys(&self) -> bool {
        self.request_band_visible()
            && !matches!(
                self.input_ui.pointer_map(),
                Some(
                    super::pointer_map::PointerMap::Sessions(_)
                        | super::pointer_map::PointerMap::Right(_)
                )
            )
            && self.input_ui.request_on_screen()
            && matches!(self.input_ui.request_focus().hold, KeyHold::Until(_))
    }

    /// The list of all sessions closed: the keyboard goes back to the request
    /// that waited, or to the `/side` that a request answered meanwhile had
    /// interrupted. A first Ctrl+C from before the list does not count there.
    pub(super) fn resume_after_sessions(&mut self) {
        self.ctrl_c_streak = 0;
        let focus = self.input_ui.request_focus_mut();
        if focus.beside.is_some() {
            self.input_ui.resume_request();
        } else if std::mem::take(&mut focus.interrupted) == Interrupted::Side
            && self.side_chat.is_some()
        {
            self.input_ui.set_composer(ComposerMode::Side);
        }
    }

    /// Opens `request`, which takes the keyboard unless a draft has it.
    pub(super) fn open_request(&mut self, request: ComposerMode) {
        // A paste burst still pending belongs to the composer it began in,
        // and so does a first Ctrl+C.
        self.flush_pending_paste_burst();
        self.ctrl_c_streak = 0;
        let interrupted = if matches!(
            self.window.focused(),
            super::host_view::View::Right(_) | super::host_view::View::Sessions(_)
        ) {
            Interrupted::Dock
        } else if self.take_panel().is_some() || self.chat.focus.searching() {
            Interrupted::Other
        } else {
            match self.input_ui.composer() {
                ComposerMode::Input if self.chat.focus.on_cards() => Interrupted::Cards,
                ComposerMode::Input if !self.surfaces.has_keyboard() || waits_beside(&request) => {
                    Interrupted::Message
                }
                ComposerMode::Side => Interrupted::Side,
                _ => Interrupted::Other,
            }
        };
        self.close_transcript_search();
        self.input_ui.open_request(request, interrupted);
        if self.input_ui.composer().is_request() {
            self.turn.disarm_stop();
        }
    }

    /// Closes the open request and returns it. The keyboard goes back to
    /// the message box, or to `/side` when the request replaced it.
    pub(super) fn close_request(&mut self) -> Option<ComposerMode> {
        let RequestFocus {
            beside,
            left: _,
            interrupted,
            hold: _,
        } = std::mem::take(self.input_ui.request_focus_mut());
        if beside.is_some() || self.input_ui.composer().is_request() {
            self.input_ui.request_focus_mut().hold = KeyHold::opened(Instant::now());
        }
        if beside.is_some() {
            // `/side` comes back once the list of sessions closes.
            if matches!(
                self.window.focused(),
                super::host_view::View::Right(_) | super::host_view::View::Sessions(_)
            ) {
                self.input_ui.request_focus_mut().interrupted = interrupted;
            }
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
    /// up: ignored, or a `Tab` or `Esc` to the message box. Text meant for the
    /// message box moves the keyboard there and goes on.
    pub(super) fn settle_request_key(&mut self, key: KeyEvent, now: Instant) -> bool {
        if !self.input_ui.composer().is_request() {
            return false;
        }
        if let Some(ReservedComposerKey::TextInput(ch)) = ReservedComposerKey::from_key(key) {
            let mut encoded = [0; 4];
            match self.text_target(ch.encode_utf8(&mut encoded), now) {
                TextTarget::Request => {}
                TextTarget::Message => {
                    self.touch_request(now);
                    self.go_to_message();
                    return false;
                }
                TextTarget::Nowhere => {
                    self.touch_request(now);
                    self.input_ui.request_focus_mut().hold.key_ignored(now);
                    return true;
                }
            }
        }
        if self.input_ui.request_holds_keys(now) {
            self.input_ui.request_focus_mut().hold.key_ignored(now);
            return true;
        }
        if self.input_ui.message_below_request() && self.request_ends_at_tab(key) {
            self.go_to_message();
            return true;
        }
        if let ComposerMode::Questionnaire(questionnaire) = self.input_ui.composer_mut() {
            questionnaire.observe_input(&Event::Key(key));
        }
        if key.code == KeyCode::Esc && self.request_ends_at_esc() {
            self.go_to_message();
            return true;
        }
        false
    }

    /// Text arrived at `now` that the open request has no use for. Once a
    /// form takes keys, that pauses its countdown too, as its hint says.
    fn touch_request(&mut self, now: Instant) {
        if self.input_ui.request_holds_keys(now) {
            return;
        }
        if let ComposerMode::Questionnaire(questionnaire) = self.input_ui.composer_mut() {
            questionnaire.pause_timeout();
        }
    }

    /// Whose `text` is, typed or pasted while a request has the keyboard. It
    /// is not the request's when it came before the request could be read,
    /// or the request has no field for it.
    fn text_target(&self, text: &str, now: Instant) -> TextTarget {
        let meant_for_request = !self.input_ui.request_holds_keys(now)
            && match self.input_ui.composer() {
                ComposerMode::Approval(_) => false,
                ComposerMode::Questionnaire(questionnaire) => questionnaire.takes_text(text),
                _ => true,
            };
        if meant_for_request {
            return TextTarget::Request;
        }
        match self.input_ui.request_focus().interrupted {
            Interrupted::Message | Interrupted::Cards | Interrupted::Dock => TextTarget::Message,
            Interrupted::Side | Interrupted::Other => TextTarget::Nowhere,
        }
    }

    /// Settles whether a paste of `text` is meant for the open request that
    /// has the keyboard, as [`Self::settle_request_key`] does a key. Returns
    /// true when it is dropped.
    pub(super) fn settle_request_paste(&mut self, text: &str, now: Instant) -> bool {
        if !self.input_ui.composer().is_request() {
            return false;
        }
        match self.text_target(text, now) {
            TextTarget::Request => {
                if let ComposerMode::Questionnaire(questionnaire) = self.input_ui.composer_mut() {
                    questionnaire.pause_timeout();
                }
                false
            }
            // It may be the secret already, which is masked in its prompt
            // and given only on `Enter`, and would be readable in the message.
            // Its own `Enter` still waits out the pause.
            TextTarget::Message
                if matches!(self.input_ui.composer(), ComposerMode::SecretAsk(_)) =>
            {
                self.input_ui.request_focus_mut().hold.key_ignored(now);
                false
            }
            TextTarget::Message => {
                self.touch_request(now);
                self.go_to_message();
                false
            }
            TextTarget::Nowhere => {
                self.touch_request(now);
                self.input_ui.request_focus_mut().hold.key_ignored(now);
                true
            }
        }
    }

    /// Moves the keyboard to the message box. Keys still pending as a paste
    /// burst go to the request they were typed into first, and a first
    /// Ctrl+C there does not count here.
    pub(super) fn go_to_message(&mut self) {
        if self.finish_request_keys() {
            self.input_ui.focus_message();
            // A surface the request interrupted would take the message's keys.
            self.leave_surface();
        }
    }

    /// Puts the open request aside for the list of all sessions, after which
    /// [`Self::resume_after_sessions`] goes on where the person was.
    pub(super) fn put_request_aside(&mut self) {
        if self.finish_request_keys() {
            self.input_ui.put_request_aside();
        }
    }

    /// Settles what was typed in the open request before the keyboard leaves
    /// it. Returns whether there is one to come back to: a secret prompt
    /// whose request is over closes instead.
    fn finish_request_keys(&mut self) -> bool {
        self.flush_pending_paste_burst();
        self.ctrl_c_streak = 0;
        let over =
            matches!(self.input_ui.composer(), ComposerMode::SecretAsk(ask) if !ask.asking());
        if over {
            self.close_request();
        }
        !over
    }

    /// Moves the keyboard to the request that waits, as
    /// [`Self::go_to_message`] does back.
    pub(super) fn go_to_request(&mut self) {
        self.flush_pending_paste_burst();
        self.leave_cards();
        self.input_ui.focus_request();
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

    /// Whether `Esc` leaves the request that has the keyboard. A secret ask
    /// has its own, which declines; a focused queue row takes it first.
    fn request_ends_at_esc(&self) -> bool {
        matches!(
            self.input_ui.composer(),
            ComposerMode::Approval(_) | ComposerMode::Questionnaire(_)
        ) && !self.pending_input_focused()
    }

    /// Whether a plain `Tab` goes from the request to the message box, as the
    /// caption between them says.
    pub(super) fn tab_goes_to_message(&self) -> bool {
        self.input_ui.request_keys(Instant::now()) == RequestKeys::AboveMessage
            && self.request_ends_at_tab(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE))
    }

    /// `Tab` in the message box goes to the request above it, and nowhere
    /// while it may still be held down for one that closed. An open
    /// palette keeps its `Tab`, and so does `!` shell mode, which completes
    /// paths with it: the `Enter` after that must not answer.
    pub(super) fn handle_request_tab(&mut self, key: KeyEvent, now: Instant) -> bool {
        if !self.message_focused()
            || key.code != KeyCode::Tab
            || !key.modifiers.is_empty()
            || self.input_ui.shell_mode().is_some()
            || self.active_palette().is_some()
        {
            return false;
        }
        self.ctrl_c_streak = 0;
        if !self.input_ui.request_or_composer().is_request() {
            return self.input_ui.key_meant_for_closed_request(now);
        }
        self.go_to_waiting_request(now);
        true
    }

    /// `Tab` to the request that waits, once the person could have read it.
    pub(super) fn go_to_waiting_request(&mut self, now: Instant) {
        if !self.input_ui.request_focus().hold.holds(now) {
            self.go_to_request();
        }
    }
}

#[cfg(test)]
#[path = "request_focus_tests.rs"]
mod tests;
