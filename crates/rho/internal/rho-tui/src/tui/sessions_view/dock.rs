use super::{
    keys::Do,
    pane::{about_lines, scrolled},
    Node, Row, SessionsView,
};
use crate::tui::{
    panels::{Click, Paint, Panel},
    render::{display_width, truncate_one_line},
    session_states::SessionState,
    Theme,
};
use ratatui::style::Style;
use ratatui::{
    layout::Rect,
    text::{Line, Span},
    Frame,
};
use rho_tui_parts::{Pane, Viewport};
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

impl SessionsView {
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

    pub(super) fn draw_list(
        &mut self,
        frame: &mut Frame<'_>,
        pane: &mut Pane,
        paint: Paint<'_, Self>,
    ) {
        let Paint {
            focused,
            pointer,
            now,
            clicks,
        } = paint;
        let width = usize::from(pane.body.width);
        let (filter, caret) = if self.dialog.is_none() && self.filter.is_empty() {
            (Line::styled(" / Filter", Theme::dim()), None)
        } else {
            self.top_line(width)
        };
        let back = self.offers(Do::Back).then_some(Click {
            row: None,
            action: Do::Back,
        });
        pane.field(
            frame,
            filter,
            caret.filter(|_| focused),
            back.map(|back| (&mut *clicks, back)),
        );
        if self.rows.is_empty() {
            pane.empty(frame, self.empty_line());
        }
        let (viewport, detail) = self.list_frame(pane.body, now);
        if !focused {
            self.mark_ask(/*on_screen*/ false, now);
        }
        let selected = self.selected_row();
        let open = self.dialog.is_none();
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
                viewport.paint::<Click<Self>>(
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
                Theme::list_hover()
            } else {
                Style::default()
            };
            viewport.paint(
                frame,
                start,
                lines,
                style,
                open.then(|| {
                    let row = Some(node.key.clone());
                    let action = Do::Open;
                    (&mut *clicks, Click { row, action })
                }),
            );
        }
    }
}
