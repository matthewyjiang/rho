//! Setup state for a session, and the header copy that follows from it.
//!
//! What mostly decides how a running session presents itself is whether the
//! active provider has usable credentials. The session header and the
//! statusline badge read the same [`SetupState`], so a login or a logout
//! changes them together instead of letting them drift apart.
//!
//! [`SetupEntry`] is the separate question of whether this launch opens the
//! full-screen setup at all, and at which step. See [`super::setup_screen`].

use ratatui::{style::Style, text::Span};
use rho_protocol::SessionCapability;
use rho_sessions::keybindings::{KeyBinding, Keybindings};
use std::borrow::Cow;

use super::theme::Theme;

/// How much weight a header hint carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HintTone {
    /// Reference material the user can read at leisure.
    Reference,
    /// The one step that unblocks the session.
    NextStep,
}

impl HintTone {
    fn style(self) -> Style {
        match self {
            Self::Reference => Theme::dim(),
            Self::NextStep => Theme::accent(),
        }
    }
}

/// One line of the header hint block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Hint {
    pub(super) text: Cow<'static, str>,
    pub(super) tone: HintTone,
}

impl Hint {
    const fn reference(text: &'static str) -> Self {
        Self {
            text: Cow::Borrowed(text),
            tone: HintTone::Reference,
        }
    }

    const fn next_step(text: &'static str) -> Self {
        Self {
            text: Cow::Borrowed(text),
            tone: HintTone::NextStep,
        }
    }

    pub(super) fn style(&self) -> Style {
        self.tone.style()
    }
}

const REASONING_HINT: Hint = Hint::reference(" shift+tab    Cycle reasoning level");

/// Hints for a session that can already run a turn, below
/// [`REASONING_HINT`] when it takes a reasoning level.
const READY_HINTS: &[Hint] = &[
    Hint::reference(" ctrl+p       Cycle pinned models"),
    Hint::reference(" ctrl+c       Clear the composer"),
    Hint::reference(" /            Show available commands"),
    Hint::reference(" !            Run a shell command"),
];

/// Hints for a session with no usable credentials. Login leads, because every
/// other action fails until it succeeds.
const SIGNED_OUT_HINTS: &[Hint] = &[
    Hint::next_step(" /login       Sign in to a provider"),
    Hint::reference(" /model       Choose a model"),
    Hint::reference(" /            Show available commands"),
];

/// The one headline the session header can carry. A first launch says its
/// welcome on the setup screen, so the header never repeats it.
const SIGNED_OUT_HEADLINE: &str = " Not signed in. Rho needs a provider before it can answer.";

/// Whether the session header shows its keyboard hint block, from
/// `show_header_hints` in `clients/tui.toml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum HeaderHints {
    Shown {
        sessions: Option<KeyBinding>,
        background: Option<KeyBinding>,
    },
    Hidden,
}

impl HeaderHints {
    pub(super) fn from_enabled(enabled: bool, keys: &Keybindings) -> Self {
        if enabled {
            Self::Shown {
                sessions: keys.open_sessions.clone(),
                background: keys.open_background.clone(),
            }
        } else {
            Self::Hidden
        }
    }
}

/// Which step a launch opens the first-run setup screen at.
///
/// A real first launch asks for [`SetupEntry::NoLaunchModel`]. The rest exist
/// so the flow can be reviewed on a machine that is already configured; the
/// named steps, because `Auto` would skip sign-in there, where models are
/// already available.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupEntry {
    /// [`Self::Auto`], unless the session the launch opened names a model.
    /// The launch has none, but a resumed session runs on its own: another
    /// runtime's, or the one it was saved with.
    NoLaunchModel,
    /// Whichever step can do something.
    Auto,
    /// Sign-in, even when the session could already list models.
    SignIn,
    /// Model choice, even when no login has happened on this machine.
    ChooseModel,
}

/// Where a session sits in provider setup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SetupState {
    /// The active provider resolved to usable credentials.
    pub(super) signed_in: bool,
    /// The session's runtime leaves its model's reasoning level to Rho.
    pub(super) takes_reasoning: bool,
}

impl Default for SetupState {
    /// A session that can run a turn, which is what most sessions are.
    fn default() -> Self {
        Self {
            signed_in: true,
            takes_reasoning: true,
        }
    }
}

impl SetupState {
    /// Copy above the hint block, shown only when the session cannot run a
    /// turn. A session that works needs no announcement.
    pub(super) fn headline(self) -> Option<Span<'static>> {
        (!self.signed_in).then(|| Span::styled(SIGNED_OUT_HEADLINE, Theme::warning()))
    }

    /// Header hint lines. Hiding hints only drops the ready-session reference
    /// block; a signed-out session keeps `/login`, the step that unblocks it.
    pub(super) fn hints(self, header_hints: &HeaderHints) -> Vec<Hint> {
        match (self.signed_in, header_hints) {
            (false, _) => SIGNED_OUT_HINTS.to_vec(),
            (
                true,
                HeaderHints::Shown {
                    sessions,
                    background,
                },
            ) => self
                .takes_reasoning
                .then_some(REASONING_HINT)
                .into_iter()
                .chain(READY_HINTS.iter().cloned())
                .chain(
                    [
                        (sessions, "Show all sessions"),
                        (background, "Show background work"),
                    ]
                    .into_iter()
                    .filter_map(|(binding, label)| {
                        let key = binding.as_ref()?.to_string();
                        Some(Hint {
                            text: Cow::Owned(format!(" {key:<12} {label}")),
                            tone: HintTone::Reference,
                        })
                    }),
                )
                .collect(),
            (true, HeaderHints::Hidden) => Vec::new(),
        }
    }
}

impl super::App {
    /// The session's live setup state. Login and logout clear or set
    /// `auth_unavailable`, so every read reflects the current credentials.
    pub(super) fn setup_state(&self) -> SetupState {
        SetupState {
            signed_in: self.info.services.auth_unavailable.is_none(),
            takes_reasoning: self
                .session_engine
                .unavailable(SessionCapability::ModelSettings)
                .is_none(),
        }
    }

    /// A prompt submitted with no credentials opens the login picker instead of
    /// failing a turn, and the composer holds the prompt so one enter sends it
    /// once a provider is live.
    ///
    /// The prompt is written back rather than left alone, because a template or
    /// skill command clears the composer while it expands. Writing back the
    /// resolved text keeps that work instead of dropping it, and it is the text
    /// the turn would have sent.
    pub(super) fn offer_login_instead_of_turn(
        &mut self,
        turn: super::TurnPrompt,
    ) -> anyhow::Result<()> {
        self.input_ui.set_text(turn.display);
        self.input_ui.set_cursor(self.input_ui.char_len());
        // Open the picker first; it sets its own chrome status, then replace
        // the toast with the held-prompt notice the user needs to see.
        self.open_login_picker(super::provider_picker::LoginPurpose::RhoModels);
        self.notify_status("not signed in yet; your prompt is still in the composer");
        Ok(())
    }

    /// Point a freshly signed-in user back at the prompt they were holding.
    pub(super) fn announce_held_prompt_after_login(&mut self) {
        if self.setup_state().signed_in && !self.input_ui.text().trim().is_empty() {
            self.notify_status("press enter to send the prompt you were holding");
        }
    }
}

#[cfg(test)]
#[path = "first_run_tests.rs"]
mod tests;
