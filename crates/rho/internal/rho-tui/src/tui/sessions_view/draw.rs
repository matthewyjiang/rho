//! Text for the sessions list and its inline prompt.
use super::{
    keys::{Confirm, Dialog, Letters, NewStep},
    nodes::Node,
    pane::AskScroll,
    SessionState, SessionsView,
};
use crate::tui::{
    line_editor_view::EditorPresentation,
    render::{display_width, truncate_one_line, wrap_text_lines},
    Theme,
};
use ratatui::text::{Line, Span};
impl Node {
    /// How long: the turn's time while one runs, else since it changed.
    pub(super) fn time(&self) -> String {
        let secs = match (self.state, self.turn) {
            (SessionState::Working, Some(turn)) => turn.as_secs(),
            _ if self.since == 0 => return String::new(),
            _ => rho_other_agents::subagent::unix_now_secs().saturating_sub(self.since),
        };
        match secs {
            0..60 => format!("{secs}s"),
            60..3_600 => format!("{}m", secs / 60),
            3_600..86_400 => format!("{}h", secs / 3_600),
            _ => format!("{}d", secs / 86_400),
        }
    }
}

impl SessionsView {
    pub(super) fn ask_scroll(&self) -> AskScroll<'_> {
        AskScroll {
            top: &self.scroll.ask_top,
            rows: &self.scroll.ask_rows,
            cut: &self.scroll.ask_cut,
            more: match self.letters {
                Letters::Act => "… PgDn for more",
                Letters::Filter => "… Tab, PgDn for more",
            },
        }
    }

    /// What an empty list says; why it could not be read is the notice's.
    pub(super) fn empty_line(&self) -> Line<'static> {
        let text = match (self.loading(), self.trouble(), self.filter.is_empty()) {
            (true, ..) => "  loading…",
            (false, _, false) => "  no matches",
            (false, Some(_), true) => "",
            (false, None, true) => "  no sessions",
        };
        Line::styled(text, Theme::dim())
    }

    /// Why something was refused, or why the list may lack sessions, in
    /// full in `width` columns.
    pub(super) fn notice_lines(&self, width: usize) -> Vec<Line<'static>> {
        let Some(notice) = self.notice.clone().or_else(|| self.trouble()) else {
            return Vec::new();
        };
        let mut lines = wrap_text_lines(&notice, width.saturating_sub(2), Theme::warning());
        for line in &mut lines {
            line.spans.insert(0, Span::raw(" "));
        }
        lines
    }

    pub(super) fn top_line(&self, width: usize) -> (Line<'static>, Option<usize>) {
        let label = match &self.dialog {
            None => " / ",
            Some(Dialog::Message { .. }) => " Message > ",
            Some(Dialog::Rename { .. }) => " Title   > ",
            Some(Dialog::New { step, .. }) => match step {
                NewStep::Folder => " Folder  > ",
                NewStep::Prompt => " Prompt  > ",
            },
            Some(Dialog::Confirm { what, .. }) => match what {
                Confirm::Stop => " Stop ",
                Confirm::Delete => " Delete ",
            },
        };
        let used = display_width(label);
        let choice = match &self.dialog {
            Some(Dialog::New { new, .. }) if new.worktree => Some("new worktree"),
            _ => None,
        };
        let taken = choice.map_or(1, |choice| display_width(choice) + 2);
        let room = width.saturating_sub(used + taken);
        let (text, caret) = match (&self.dialog, self.letters) {
            (None, Letters::Filter) => {
                let shown = crate::tui::render::truncate_keep_end(&self.filter, room);
                let caret = display_width(&shown);
                (shown, Some(caret))
            }
            // Without a caret: letters go elsewhere.
            (None, Letters::Act) => (truncate_one_line(&self.filter, room), None),
            (Some(Dialog::Confirm { title, .. }), _) => {
                let title = truncate_one_line(title, room.saturating_sub(1));
                (format!("{title}?"), None)
            }
            (Some(dialog), _) => dialog
                .field()
                .map(|field| field.viewport(EditorPresentation::Plain, room))
                .map_or((String::new(), None), |shown| {
                    (shown.value, Some(shown.cursor_column))
                }),
        };
        let label_style = match &self.dialog {
            Some(Dialog::Confirm { .. }) => Theme::warning(),
            _ => Theme::dim(),
        };
        let gap = room.saturating_sub(display_width(&text)) + usize::from(choice.is_some());
        let mut spans = vec![
            Span::styled(label, label_style),
            Span::styled(text, Theme::text_strong()),
        ];
        if let Some(choice) = choice {
            spans.push(Span::raw(" ".repeat(gap)));
            spans.push(Span::styled(choice, Theme::dim()));
        }
        (Line::from(spans), caret.map(|caret| used + caret))
    }
}
