//! What a list's changes apply to, named on a line above the rows: one of two
//! scopes, where Tab asks the owner for the other one, or the only one there
//! is.

use ratatui::text::{Line, Span};

use super::{TabKey, UiPicker};
use crate::tui::{render::clip_line, theme::Theme};

/// What the changes on a page apply to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) enum PickerScope {
    Either {
        /// Each scope's name, and whether the page shows it.
        scopes: [(String, bool); 2],
        /// The one Tab switches to, as the footer names it.
        other: String,
    },
    /// No choice, and what to say of it.
    Only(String),
}

impl PickerScope {
    /// Two names on one line, the active one marked by its shape and not by
    /// color alone.
    pub(in crate::tui) fn line(&self, width: usize) -> Line<'static> {
        let scopes = match self {
            Self::Either { scopes, .. } => scopes,
            Self::Only(text) => {
                let line = Line::from(Span::styled(format!("  {text}"), Theme::text()));
                return clip_line(line, width);
            }
        };
        let mut spans = Vec::new();
        for (name, active) in scopes {
            let (mark, style) = if *active {
                ("●", Theme::text_strong())
            } else {
                ("○", Theme::dim())
            };
            spans.push(Span::raw(if spans.is_empty() { "  " } else { "   " }));
            spans.push(Span::styled(format!("{mark} {name}"), style));
        }
        clip_line(Line::from(spans), width)
    }
}

impl UiPicker {
    /// Shows `scope` above the rows, and binds Tab to switching it when there
    /// are two.
    pub(in crate::tui) fn with_scope(mut self, scope: PickerScope) -> Self {
        if let PickerScope::Either { .. } = &scope {
            self.key_hints.tab = TabKey::SwitchScope;
        }
        self.scope = Some(Box::new(scope));
        self
    }

    pub(in crate::tui) fn scope(&self) -> Option<&PickerScope> {
        self.scope.as_deref()
    }
}
