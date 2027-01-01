use super::{
    pane::{about_lines, scrolled},
    Letters, Node, SessionsView,
};
use crate::tui::{
    render::{display_width, truncate_one_line},
    session_states::SessionState,
    Theme,
};
use crossterm::event::{MouseButton, MouseEventKind};
use ratatui::{
    layout::Position,
    style::{Modifier, Style},
};
use ratatui::{
    layout::{Margin, Rect},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
    Frame,
};
use rho_tui_parts::{Hits, Viewport};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Group {
    Bots,
    NeedsYou,
    Working,
    Recent,
}

impl Node {
    pub(super) fn group(&self) -> Group {
        if self.talk.is_some() {
            return Group::Bots;
        }
        match self.state {
            SessionState::NeedsYou => Group::NeedsYou,
            SessionState::Working | SessionState::Queued => Group::Working,
            SessionState::None
            | SessionState::Failed
            | SessionState::Done
            | SessionState::Watching => Group::Recent,
        }
    }

    fn dock_item(&self, width: usize, depth: usize) -> Vec<Line<'static>> {
        let (mark, style) = if self.talk == Some(super::nodes::Talk::Channel) {
            ("#", Theme::dim())
        } else if self.talk.is_some() {
            ("◆", Theme::warning())
        } else {
            (
                match self.state {
                    SessionState::NeedsYou => "!",
                    SessionState::Failed => "✗",
                    SessionState::Done => "✓",
                    SessionState::Working => "●",
                    SessionState::Queued => "○",
                    SessionState::Watching => "◌",
                    SessionState::None => " ",
                },
                self.state.style(),
            )
        };
        let (badge, tone) = if self.asks() {
            ("asks".to_owned(), Theme::warning())
        } else if self.talk.is_some() {
            (
                (if self.in_progress { "typing" } else { "" }).to_owned(),
                Theme::dim(),
            )
        } else {
            (self.time(), Theme::dim())
        };
        let inset = 1 + (depth * 2).min(width / 2);
        let room = width.saturating_sub(inset + 3 + display_width(&badge));
        let title = truncate_one_line(&self.title, room.saturating_sub(1));
        let gap = room.saturating_sub(display_width(&title));
        let mut lines = vec![Line::from(vec![
            Span::raw(" ".repeat(inset)),
            Span::styled(format!("{mark} "), style),
            Span::styled(
                title,
                if self.here {
                    Theme::text_strong()
                } else {
                    Theme::text()
                },
            ),
            Span::raw(" ".repeat(gap)),
            Span::styled(badge, tone),
        ])];
        if self.talk.is_none() {
            let number = self.pull_request_number();
            let project = truncate_one_line(
                &self.project,
                width.saturating_sub(
                    inset + 3 + display_width(&number) + usize::from(!number.is_empty()),
                ),
            );
            let project = if number.is_empty() {
                project
            } else {
                format!("{project} {number}")
            };
            lines.push(Line::styled(
                format!("{}{}", " ".repeat(inset + 2), project),
                Theme::dim(),
            ));
        }
        lines
    }
}

#[derive(Debug)]
pub(in crate::tui) struct DockHits {
    pub(in crate::tui) area: Rect,
    targets: Hits<Target>,
}

#[derive(Debug)]
enum Target {
    New,
    Filter,
    Row(String),
}

impl SessionsView {
    pub(in crate::tui) fn pointer(
        &mut self,
        hits: &DockHits,
        at: Position,
        kind: MouseEventKind,
    ) -> bool {
        let step = crate::tui::HISTORY_MOUSE_SCROLL_LINES as isize;
        match kind {
            MouseEventKind::ScrollUp => self.scroll.list.by(-step),
            MouseEventKind::ScrollDown => self.scroll.list.by(step),
            MouseEventKind::Down(MouseButton::Left) if self.dialog.is_none() => {
                match hits.targets.at(at) {
                    Some(Target::New) => self.begin_new(),
                    Some(Target::Filter) => self.letters = Letters::Filter,
                    Some(Target::Row(key)) => {
                        if let Some(index) = self
                            .rows
                            .iter()
                            .position(|row| self.nodes[row.node].key == *key)
                        {
                            self.select_row(index);
                            return self.open_selected();
                        }
                    }
                    None => {}
                }
            }
            _ => {}
        }
        false
    }

    pub(super) fn list_frame(
        &mut self,
        area: Rect,
        now: Instant,
    ) -> (Viewport, Vec<Line<'static>>) {
        self.begin_ask();
        let selected = self.selected_row();
        let room = usize::from(area.height.saturating_sub(2));
        let detail = if let Some(node) = self
            .selected_node()
            .filter(|_| room > 0 && self.dialog.is_none())
        {
            scrolled(
                about_lines(node, usize::from(area.width)),
                room,
                self.ask_scroll(),
            )
        } else {
            Vec::new()
        };
        let viewport = self
            .list
            .viewport(area, &mut self.scroll.list, selected, detail.len());
        self.mark_ask(
            !detail.is_empty() && viewport.selected_visible && self.scroll.ask_rows.get() > 0,
            now,
        );
        self.scroll.list_rows.set(viewport.items.len());
        (viewport, detail)
    }

    pub(in crate::tui) fn draw_dock(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        focus: crate::tui::window::Focus,
        pointer: Option<Position>,
        now: Instant,
    ) -> DockHits {
        let focused = focus == crate::tui::window::Focus::Left;
        let mut targets = Hits::default();
        frame.render_widget(Clear, area);
        let border = if frame.area() == area {
            Borders::NONE
        } else {
            Borders::RIGHT
        };
        let block = Block::new()
            .borders(border)
            .border_style(Theme::dim().add_modifier(Modifier::DIM))
            .style(Theme::surface());
        let body = block.inner(area).inner(Margin::new(1, 1));
        frame.render_widget(block, area);
        let width = usize::from(body.width);
        let title = truncate_one_line(&self.title, width.saturating_sub(8));
        let gap = width.saturating_sub(display_width(&title) + 7);
        let new = Rect::new(body.right().saturating_sub(6), body.y, 5, 1).intersection(body);
        let mut button = Theme::warning();
        if self.dialog.is_none() {
            targets.push(new, Target::New);
            targets.push_row(body, 2, Target::Filter);
            if pointer.is_some_and(|at| new.contains(at)) {
                button = button.add_modifier(Modifier::UNDERLINED);
            }
        }
        let header = Line::from(vec![
            Span::styled(format!(" {title}"), Theme::text_strong()),
            Span::raw(" ".repeat(gap)),
            Span::styled("+ New", button),
        ]);
        let (filter, caret) = if self.dialog.is_none() && self.filter.is_empty() {
            (Line::styled(" / Filter", Theme::dim()), None)
        } else {
            self.top_line(width)
        };
        frame.render_widget(Paragraph::new(vec![header, Line::default(), filter]), body);
        if let Some(column) = caret.filter(|column| focused && *column < width && body.height >= 3)
        {
            frame.set_cursor_position(Position::new(body.x + column as u16, body.y + 2));
        }
        let mut rows = Rect::new(
            body.x,
            body.y + 4,
            body.width,
            body.height.saturating_sub(4),
        );
        let mut notice = self.notice_lines(width);
        if focused {
            let hint = crate::tui::key_hints::fit(&self.hints(), width.saturating_sub(2));
            notice.push(Line::styled(format!(" {hint}"), Theme::dim()));
        }
        let bottom = notice.len().min(usize::from(rows.height / 2)) as u16;
        rows.height -= bottom;
        frame.render_widget(
            Paragraph::new(notice),
            Rect::new(rows.x, rows.bottom(), rows.width, bottom),
        );
        if self.rows.is_empty() {
            frame.render_widget(self.empty_line(), rows);
        }
        let (viewport, detail) = self.list_frame(rows, now);
        if !focused {
            self.mark_ask(false, now);
        }
        let selected = self.selected_row();
        for at in viewport.items.clone() {
            let row = self.rows[at];
            let node = &self.nodes[row.node];
            let start = self.list.start(at)
                + if selected.is_some_and(|s| s < at) {
                    detail.len()
                } else {
                    0
                };
            if let Some(group) = row.heading {
                let label = match group {
                    Group::Bots => " Bots",
                    Group::NeedsYou => " Needs you",
                    Group::Working => " Working",
                    Group::Recent => " Recent",
                };
                viewport.paint::<Target>(
                    frame,
                    start - 1,
                    vec![Line::styled(label, Theme::dim())],
                    Style::default(),
                    None,
                );
            }
            let mut lines = node.dock_item(width, row.depth);
            let selected = selected == Some(at);
            if selected {
                lines.extend_from_slice(&detail);
            }
            let style = if focused && selected {
                Theme::list_selection()
            } else {
                Style::default()
            };
            viewport.paint(
                frame,
                start,
                lines,
                style,
                Some((&mut targets, Target::Row(node.key.clone()))),
            );
        }
        DockHits { area, targets }
    }
}
