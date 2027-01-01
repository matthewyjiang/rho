use super::{
    pane::{about_lines, scrolled},
    Letters, Node, Row, SessionsView,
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
    layout::Rect,
    text::{Line, Span},
    Frame,
};
use rho_tui_parts::{Hits, Pane, Viewport};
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

    fn dock_item(&self, width: usize, row: Row) -> Vec<Line<'static>> {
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
        } else if self.talk.is_some()
            && !self.here
            && matches!(self.state, SessionState::Done | SessionState::Failed)
        {
            let mark = if self.state == SessionState::Done {
                "✓"
            } else {
                "✗"
            };
            (mark.to_owned(), self.state.style())
        } else if self.talk.is_some() {
            (
                (if self.in_progress { "typing" } else { "" }).to_owned(),
                Theme::dim(),
            )
        } else {
            (self.time(), Theme::dim())
        };
        let inset = 1 + (row.depth * 2).min(width / 2);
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
            let mut number = self.pull_request_number();
            if row.children > 0 {
                if !number.is_empty() {
                    number.push(' ');
                }
                let arrow = if row.unfolded { "▾" } else { "▸" };
                number.push_str(&format!("{arrow} {}", row.children));
            }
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
        let mut pane = Pane::draw(
            frame,
            area,
            Theme::surface(),
            Theme::dim().add_modifier(Modifier::DIM),
            pointer,
        );
        let width = usize::from(pane.body.width);
        let title = truncate_one_line(&self.title, width.saturating_sub(8));
        pane.header(
            frame,
            Span::styled(title, Theme::text_strong()),
            Span::styled("+ New", Theme::warning()),
            self.dialog.is_none().then_some((&mut targets, Target::New)),
        );
        let (filter, caret) = if self.dialog.is_none() && self.filter.is_empty() {
            (Line::styled(" / Filter", Theme::dim()), None)
        } else {
            self.top_line(width)
        };
        pane.field(
            frame,
            filter,
            caret.filter(|_| focused),
            self.dialog
                .is_none()
                .then_some((&mut targets, Target::Filter)),
        );
        let mut notice = self.notice_lines(width);
        if focused {
            let hint = crate::tui::key_hints::fit(&self.hints(), width.saturating_sub(2));
            notice.push(Line::styled(format!(" {hint}"), Theme::dim()));
        }
        pane.footer(frame, notice);
        if self.rows.is_empty() {
            pane.empty(frame, self.empty_line());
        }
        let (viewport, detail) = self.list_frame(pane.body, now);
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
            let mut lines = node.dock_item(width, row);
            let selected = selected == Some(at);
            if selected {
                lines.extend_from_slice(&detail);
            }
            let style = if focused && selected {
                Theme::list_selection()
            } else if pointer.is_some_and(|point| viewport.contains(start, lines.len(), point)) {
                Style::default().add_modifier(Modifier::UNDERLINED)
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
