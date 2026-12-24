//! Where the keyboard is: the composer, a control of a surface, or the
//! text of one of its fields.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::tree::{Control, Focusable, Reach, SurfaceTree, Target};
use crate::tui::line_editor::LineEditor;

/// A pause this long between two presses says the key was let go. Desktops
/// wait at most a second before a held key repeats (Windows' longest delay;
/// X11 starts with 660 ms), and repeat it far faster from then on.
const LET_GO: Duration = Duration::from_secs(1);

/// The keyboard's place among the surfaces. `index` counts the surface's
/// focusable controls, in the order they are drawn.
#[derive(Clone, Debug, Default)]
pub(in crate::tui) enum SurfaceFocus {
    /// On the composer.
    #[default]
    Idle,
    /// Back on the composer, but Enter and Space do nothing yet: the
    /// control they were meant for took an answer, or is gone. Holds the
    /// last such press, or `None` when even the first is still to come.
    Disarmed { pressed: Option<Instant> },
    /// On a control: keys move among controls and operate them.
    Navigating { surface: String, index: usize },
    /// In a field: keys edit its text.
    Editing {
        surface: String,
        index: usize,
        editor: LineEditor,
        /// Why the text is not the field's value yet.
        invalid: Option<&'static str>,
    },
}

impl SurfaceFocus {
    /// The control the keyboard was on is gone, or stands for something else.
    pub(super) const LOST: Self = Self::Disarmed { pressed: None };

    /// A key pressed at `now` sent an answer.
    pub(super) fn pressed(now: Instant) -> Self {
        Self::Disarmed { pressed: Some(now) }
    }

    /// Whether a surface that waits for the user may take the keyboard: it
    /// is on the composer, and no key held since an answer would press what
    /// comes into view.
    pub(super) fn is_free(&self, now: Instant) -> bool {
        match self {
            Self::Idle => true,
            Self::Disarmed { pressed } => {
                pressed.is_some_and(|last| now.duration_since(last) >= LET_GO)
            }
            Self::Navigating { .. } | Self::Editing { .. } => false,
        }
    }

    /// Whether Enter or Space at `now` is still meant for a control that is
    /// gone, and so must not send the composer's draft.
    pub(super) fn ignores_press(&mut self, now: Instant) -> bool {
        let Self::Disarmed { pressed } = self else {
            return false;
        };
        pressed
            .replace(now)
            .is_none_or(|last| now.duration_since(last) < LET_GO)
    }

    /// An index only belongs to one tree. Never transfer it to the next
    /// tree: Enter could approve a different answer after a row vanishes.
    pub(super) fn follow(&mut self, previous: &Focusable, tree: Option<&SurfaceTree>) {
        let same = |candidate: &Focusable| {
            candidate.reach != Reach::Never
                && match (&previous.control, &candidate.control) {
                    // The item may have another place now.
                    (Control::Answer { .. }, Control::Answer { .. }) => {
                        candidate.control.asks_the_same(&previous.control)
                    }
                    (Control::Collapsible { .. }, Control::Collapsible { .. })
                    | (Control::Tabs { .. }, Control::Tabs { .. }) => {
                        candidate.target == previous.target
                    }
                    (old, new) => candidate.target == previous.target && old == new,
                }
        };
        let Some((_, index)) = self.place() else {
            return;
        };
        // A component drawn in two places has two stops: stay on this one.
        let next = tree.and_then(|tree| {
            let stays = tree.focusables.get(index).is_some_and(same);
            stays
                .then_some(index)
                .or_else(|| tree.focusables.iter().position(same))
        });
        let Some(next) = next else {
            self.lose(previous, tree);
            return;
        };
        match self {
            Self::Navigating { index, .. } | Self::Editing { index, .. } => *index = next,
            Self::Idle | Self::Disarmed { .. } => {}
        }
    }

    /// The control the keyboard was on is another one now, or gone. From a
    /// row of a list the keyboard goes back to the row, which then has to be
    /// disarmed: the key about to come was meant for that control.
    pub(super) fn lose(&mut self, previous: &Focusable, tree: Option<&SurfaceTree>) {
        let list = match &previous.reach {
            Reach::Inside(list) => list_at(tree, list),
            Reach::Always | Reach::Never => None,
        };
        *self = match (list, self.place()) {
            (Some(index), Some((surface, _))) => Self::Navigating {
                surface: surface.to_owned(),
                index,
            },
            _ => Self::LOST,
        };
    }

    /// The surface and control the keyboard is on.
    pub(super) fn place(&self) -> Option<(&str, usize)> {
        match self {
            Self::Idle | Self::Disarmed { .. } => None,
            Self::Navigating { surface, index } | Self::Editing { surface, index, .. } => {
                Some((surface, *index))
            }
        }
    }
}

/// The index of the list `target`.
pub(super) fn list_at(tree: Option<&SurfaceTree>, target: &Target) -> Option<usize> {
    let is_list =
        |control: &Focusable| matches!(control.control, Control::List) && control.target == *target;
    tree?.focusables.iter().position(is_list)
}

/// Whether `key` is the chord that moves the keyboard from the composer
/// to the latest surface.
pub(super) fn is_focus_chord(key: KeyEvent) -> bool {
    key.modifiers == KeyModifiers::ALT && key.code == KeyCode::Char('u')
}

/// What a key asks of the control the keyboard is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NavKey {
    Next,
    Previous,
    Left,
    Right,
    Activate,
    Leave,
    /// A character, which starts typing in a field.
    Type(char),
}

impl NavKey {
    /// The request `key` makes while the keyboard is on a control, or
    /// `None` for a key the surface leaves to the rest of the TUI.
    pub(super) fn of(key: KeyEvent) -> Option<Self> {
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match key.code {
            KeyCode::BackTab => Some(Self::Previous),
            _ if !plain => None,
            KeyCode::Tab | KeyCode::Down => Some(Self::Next),
            KeyCode::Up => Some(Self::Previous),
            KeyCode::Left => Some(Self::Left),
            KeyCode::Right => Some(Self::Right),
            KeyCode::Enter | KeyCode::Char(' ') => Some(Self::Activate),
            KeyCode::Esc => Some(Self::Leave),
            KeyCode::Char(ch) => Some(Self::Type(ch)),
            _ => None,
        }
    }
}

/// What a key asks of the field being edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EditKey {
    /// A change to the text or the caret, already applied.
    Edited,
    /// Stop editing and stay on the field.
    Done,
    /// Stop editing and move to the next or previous control.
    DoneThen(NavKey),
}

impl EditKey {
    /// Applies `key` to `editor`, or returns `None` for a key the field
    /// leaves to the rest of the TUI. A character the field does not
    /// `accept` is dropped: the composer has no use for it either while
    /// the keyboard is here.
    pub(super) fn apply(
        key: KeyEvent,
        editor: &mut LineEditor,
        accepts: impl Fn(char) -> bool,
    ) -> Option<Self> {
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match key.code {
            KeyCode::BackTab => return Some(Self::DoneThen(NavKey::Previous)),
            _ if !plain => return None,
            KeyCode::Enter | KeyCode::Esc => return Some(Self::Done),
            KeyCode::Tab | KeyCode::Down => return Some(Self::DoneThen(NavKey::Next)),
            KeyCode::Up => return Some(Self::DoneThen(NavKey::Previous)),
            KeyCode::Char(ch) if accepts(ch) => editor.insert_char(ch),
            KeyCode::Char(_) => {}
            KeyCode::Backspace => editor.backspace(),
            KeyCode::Delete => editor.delete(),
            KeyCode::Left => editor.move_cursor_left(),
            KeyCode::Right => editor.move_cursor_right(),
            KeyCode::Home => editor.move_cursor_home(),
            KeyCode::End => editor.move_cursor_end(),
            _ => return None,
        }
        Some(Self::Edited)
    }
}
