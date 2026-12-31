//! How a session's state shows on its row.

use ratatui::style::{Modifier, Style};

use crate::tui::{session_states::SessionState, Theme};

impl SessionState {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::NeedsYou => "needs you",
            Self::Failed => "failed",
            Self::Done => "done",
            Self::Working => "working",
            Self::Queued => "queued",
            Self::Watching => "watching",
            Self::None => "",
        }
    }

    pub(super) fn style(self) -> Style {
        match self {
            Self::NeedsYou => Theme::warning().add_modifier(Modifier::BOLD),
            Self::Failed => Theme::error(),
            Self::Done => Theme::success(),
            Self::Working => Theme::accent(),
            Self::Queued | Self::Watching | Self::None => Theme::dim(),
        }
    }
}
