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
use rho_other_agents::presentation::age::Age;
impl Node {
    /// How long: the turn's time while one runs, else since it changed.
    pub(super) fn time(&self) -> String {
        match (self.state, self.turn) {
            (SessionState::Working, Some(turn)) if turn.as_secs() < 60 => {
                format!("{}s", turn.as_secs())
            }
            (SessionState::Working, Some(turn)) => Age::from(turn).bare(),
            _ if self.since == 0 => String::new(),
            _ => Age::since(self.since, rho_other_agents::subagent::unix_now_secs()).bare(),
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
        let room = width.saturating_sub(used + 1);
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
        let spans = vec![
            Span::styled(label, label_style),
            Span::styled(text, Theme::text_strong()),
        ];
        (Line::from(spans), caret.map(|caret| used + caret))
    }
}
