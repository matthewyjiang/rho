//! In-place read-only view of a background process's output, opened from
//! its activity-rail row or from `/background`.

use std::{borrow::Cow, time::Instant};

use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use super::{
    host_view::View,
    notices::Notices,
    process_panel::{self, ProcessPeekTarget},
    render::{truncate_one_line, wrap_line_hard},
    scrollbar::{HistoryScrollChrome, ScrollbarMouseInput},
    theme::Theme,
    App, HistoryScroll, HISTORY_MOUSE_SCROLL_LINES, HISTORY_SCROLLBAR_REVEAL_DURATION,
};
use rho_other_agents::subagent;
use rho_sessions::tools::process::{
    Chunk, HostProcessView, LiveProcessSummary, Snapshot, State, Stream,
};
use rho_tui_parts::Scrollbar;

const FOOTER_HINT: &str = "↑↓ scroll · c copy · Esc back";
const EVICTED_NOTICE: &str = "earlier output evicted";
/// Shown when the daemon keeps no output of the process: one that ran before
/// the daemon last started, or that ended a while ago.
const NO_OUTPUT_KEPT: &str = "output no longer kept";
const STDERR_TAG: &str = "stderr ";

/// Result of routing one terminal event through the peek view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PeekInput {
    Stay,
    Leave,
    Quit,
    Copy,
}

/// One logical output line before wrap, or the eviction notice.
#[derive(Clone, Debug, PartialEq, Eq)]
enum PeekBodyLine {
    Evicted,
    Output { stream: Stream, text: String },
}

/// Whether the daemon may still have output the view does not hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reading {
    Following,
    /// The process ended and the view holds all its output.
    Complete,
    /// The daemon keeps none of its output.
    Gone,
}

/// How a process is, or ended, as `/background` lists it. The view shows it
/// while no answer of the daemon says more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Listed {
    pub(super) label: Cow<'static, str>,
    pub(super) style: Style,
    pub(super) live: bool,
    /// Seconds it ran; `None` when unknown.
    pub(super) ran: Option<u64>,
}

/// The peeked process runs in the daemon, which is asked for its output
/// from [`ProcessPeekView::daemon_cursor`] on; each answer goes to
/// [`ProcessPeekView::extend`].
pub(super) struct ProcessPeekView {
    process_id: String,
    view: HostProcessView,
    /// Stands in for the status in `view`, when that is not known.
    listed: Option<Listed>,
    /// Set until a refresh has shown the last answer.
    fresh: bool,
    reading: Reading,
    scroll: HistoryScrollChrome,
    last_drawn_elapsed_secs: Option<u64>,
    viewport_height: usize,
    history_area: Rect,
    content_len: usize,
}

impl ProcessPeekView {
    /// A view of the session's process as its rail row `process` has it,
    /// with no output until the daemon's first answer.
    pub(super) fn of_daemon(process: &LiveProcessSummary) -> Self {
        let view = HostProcessView {
            snapshot: Snapshot {
                process_id: process.process_id.clone(),
                command: process.command.clone(),
                state: process.state,
                runtime_seconds: process.elapsed_seconds as f64,
                first_cursor: 0,
                next_cursor: 0,
                available_cursor: 0,
                truncated: false,
                output_pending: false,
                chunks: Vec::new(),
                exit_code: process.exit_code,
                terminal_detail: None,
                note: None,
            },
            elapsed_seconds: process.elapsed_seconds,
            quiet_seconds: process.quiet_seconds,
        };
        Self {
            process_id: view.snapshot.process_id.clone(),
            view,
            listed: None,
            fresh: false,
            reading: Reading::Following,
            scroll: HistoryScrollChrome::default(),
            last_drawn_elapsed_secs: None,
            viewport_height: 0,
            history_area: Rect::default(),
            content_len: 0,
        }
    }

    /// A view of a process the rail may no longer have.
    fn of_listed(process_id: String, command: String, listed: Listed) -> Self {
        let mut view = Self::of_daemon(&LiveProcessSummary {
            process_id,
            command,
            // `listed` shows in its place, until an answer replaces both.
            state: if listed.live {
                State::Running
            } else {
                State::Exited
            },
            elapsed_seconds: listed.ran.unwrap_or_default(),
            quiet_seconds: None,
            exit_code: None,
        });
        view.listed = Some(listed);
        view
    }

    /// The process this view shows and the cursor its output is read from
    /// next.
    pub(super) fn daemon_cursor(&self) -> (&str, u64) {
        (&self.process_id, self.view.snapshot.next_cursor)
    }

    /// Whether more output may come, so it is read again.
    pub(super) fn reads_on(&self) -> bool {
        self.reading == Reading::Following
    }

    /// Takes the daemon's answer that it knows no such process. What was
    /// read of its output stays.
    pub(super) fn output_gone(&mut self) {
        self.reading = Reading::Gone;
        if self.view.snapshot.state.is_live() {
            // It ended out of the daemon's sight.
            self.view.snapshot.state = State::Exited;
            let ran = match &self.listed {
                Some(listed) => listed.ran,
                None => Some(self.view.elapsed_seconds),
            };
            self.listed = Some(Listed {
                label: "ended".into(),
                style: Theme::dim(),
                live: false,
                ran,
            });
        }
        self.fresh = true;
    }

    /// Takes the daemon's answer to a read from [`Self::daemon_cursor`]:
    /// `next` holds the chunks from that cursor on, which follow the ones
    /// held that the daemon still retains.
    pub(super) fn extend(&mut self, mut next: HostProcessView) {
        if !next.snapshot.state.is_live() && next.snapshot.chunks.is_empty() {
            self.reading = Reading::Complete;
        }
        let mut chunks = std::mem::take(&mut self.view.snapshot.chunks);
        chunks.retain(|chunk| chunk.cursor >= next.snapshot.first_cursor);
        chunks.append(&mut next.snapshot.chunks);
        next.snapshot.chunks = chunks;
        // As a read from the start reports it.
        next.snapshot.truncated = next.snapshot.first_cursor > 0;
        self.view = next;
        self.listed = None;
        self.fresh = true;
    }

    pub(super) fn should_redraw(&self, now: Instant) -> bool {
        self.scroll.should_render(now) || self.live_elapsed_secs() != self.last_drawn_elapsed_secs
    }

    fn note_drawn(&mut self) {
        self.last_drawn_elapsed_secs = self.live_elapsed_secs();
    }

    fn live_elapsed_secs(&self) -> Option<u64> {
        self.view
            .snapshot
            .state
            .is_live()
            .then_some(self.view.elapsed_seconds)
    }

    /// Whether an answer arrived since the last refresh.
    pub(super) fn refresh(&mut self) -> bool {
        std::mem::take(&mut self.fresh)
    }

    fn handle_event(&mut self, event: Event) -> PeekInput {
        let now = Instant::now();
        match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    PeekInput::Quit
                }
                KeyCode::Char('q') | KeyCode::Esc => PeekInput::Leave,
                KeyCode::Char('c') => PeekInput::Copy,
                KeyCode::Up => {
                    self.scroll_lines(now, -1);
                    PeekInput::Stay
                }
                KeyCode::Down => {
                    self.scroll_lines(now, 1);
                    PeekInput::Stay
                }
                KeyCode::PageUp => {
                    self.scroll_lines(now, -(self.viewport_height.max(1) as isize));
                    PeekInput::Stay
                }
                KeyCode::PageDown => {
                    self.scroll_lines(now, self.viewport_height.max(1) as isize);
                    PeekInput::Stay
                }
                KeyCode::Home => {
                    self.scroll
                        .set_top_line(self.content_len, self.viewport_height, 0);
                    if !matches!(self.scroll.scroll(), HistoryScroll::Bottom) {
                        self.scroll.reveal(now, HISTORY_SCROLLBAR_REVEAL_DURATION);
                    }
                    PeekInput::Stay
                }
                KeyCode::End => {
                    self.scroll.scroll_to_bottom();
                    PeekInput::Stay
                }
                _ => PeekInput::Stay,
            },
            Event::Mouse(mouse) => {
                self.scroll.handle_scrollbar_mouse(
                    mouse.kind,
                    mouse.column,
                    mouse.row,
                    ScrollbarMouseInput {
                        now,
                        reveal_duration: HISTORY_SCROLLBAR_REVEAL_DURATION,
                        scrollbar: self.history_scrollbar(),
                        content_len: self.content_len,
                        viewport_len: self.viewport_height,
                        wheel_lines: HISTORY_MOUSE_SCROLL_LINES,
                    },
                );
                PeekInput::Stay
            }
            Event::Resize(_, _) => PeekInput::Stay,
            _ => PeekInput::Stay,
        }
    }

    /// The output held, as plain text.
    fn output_text(&self) -> String {
        peek_body_model(&self.view.snapshot.chunks, /*truncated*/ false)
            .into_iter()
            .filter_map(|line| match line {
                PeekBodyLine::Output { text, .. } => Some(text),
                PeekBodyLine::Evicted => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn scroll_lines(&mut self, now: Instant, delta: isize) {
        self.scroll
            .scroll_by(self.content_len, self.viewport_height, delta);
        if !matches!(self.scroll.scroll(), HistoryScroll::Bottom) {
            self.scroll.reveal(now, HISTORY_SCROLLBAR_REVEAL_DURATION);
        }
    }

    fn history_scrollbar(&self) -> Option<Scrollbar> {
        Scrollbar::new(
            self.history_area,
            self.content_len,
            self.scroll
                .visible_start(self.content_len, self.viewport_height),
        )
    }

    fn draw(&mut self, frame: &mut Frame<'_>) {
        let area = frame.area();
        let chunks = Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(1),
            Constraint::Length(2),
        ])
        .split(area);
        let width = area.width as usize;
        let header = peek_header_lines(&self.view, self.listed.as_ref(), width);
        frame.render_widget(Paragraph::new(header), chunks[0]);

        let mut body = peek_output_lines(
            &self.view.snapshot.chunks,
            self.view.snapshot.truncated,
            width,
        );
        if self.reading == Reading::Gone {
            body.push(Line::styled(
                truncate_one_line(NO_OUTPUT_KEPT, width),
                Theme::dim(),
            ));
        }
        self.history_area = chunks[1];
        self.viewport_height = chunks[1].height as usize;
        self.content_len = body.len();
        self.scroll.clamp(self.content_len, self.viewport_height);
        let start = self
            .scroll
            .visible_start(self.content_len, self.viewport_height);
        let end = start.saturating_add(self.viewport_height).min(body.len());
        frame.render_widget(Paragraph::new(body[start..end].to_vec()), chunks[1]);

        let now = Instant::now();
        if let Some(scrollbar) = self
            .history_scrollbar()
            .filter(|_| self.scroll.should_render(now))
        {
            scrollbar.draw(frame, &Theme::scrollbar(), self.scroll.drag().is_some());
        }

        let footer = vec![
            Line::styled("─".repeat(width.max(1)), Theme::dim()),
            Line::styled(truncate_one_line(FOOTER_HINT, width), Theme::dim()),
        ];
        frame.render_widget(Paragraph::new(footer).style(Style::default()), chunks[2]);
    }
}

impl App {
    pub(super) fn draw_peek_screen(&mut self, frame: &mut Frame<'_>) -> bool {
        let Some(view) = self.window.focused_mut().peek_view_mut() else {
            return false;
        };
        view.draw(frame);
        view.note_drawn();
        // Its first row of output is right below the box, so nothing else goes
        // there.
        let now = Instant::now();
        let copied = self.chat.copy_notice();
        Notices {
            copied: copied.filter(|notice| notice.is_visible(now)),
            ..Default::default()
        }
        .draw(frame, frame.area());
        true
    }

    pub(super) fn activate_process_row(&mut self, target: &ProcessPeekTarget) {
        // The row may have left since the press.
        if let Some(process) = self.process_panel.process(&target.process_id) {
            let view = ProcessPeekView::of_daemon(process);
            self.open_peek_view(view);
        }
    }

    /// Shows the output of a process `/background` lists over the session.
    pub(super) fn open_listed_process(&mut self, id: String, command: String, listed: Listed) {
        let view = match self.process_panel.process(&id) {
            Some(process) => ProcessPeekView::of_daemon(process),
            None => ProcessPeekView::of_listed(id, command, listed),
        };
        self.open_peek_view(view);
    }

    fn open_peek_view(&mut self, view: ProcessPeekView) {
        // Its output is read with the rail's next refresh: now.
        self.daemon_rail.processes.owe();
        let command = process_panel::command_identity(&view.view.snapshot.command).to_owned();
        self.window.show(View::Peek {
            view: Box::new(view),
        });
        self.notify_status(format!("peeking {command}"));
    }

    pub(super) fn leave_peek_view(&mut self) {
        if matches!(self.window.focused(), View::Peek { .. }) {
            self.window.close_whole();
        }
    }

    pub(super) fn route_peek_event(&mut self, event: Event) -> bool {
        let resize = matches!(event, Event::Resize(_, _));
        let Some(view) = self.window.focused_mut().peek_view_mut() else {
            return resize;
        };
        match view.handle_event(event) {
            PeekInput::Leave => self.leave_peek_view(),
            PeekInput::Quit => {
                self.leave_peek_view();
                self.left_view_by_ctrl_c("peek view");
            }
            PeekInput::Copy => {
                let text = view.output_text();
                if !text.is_empty() {
                    self.copy_text(&text, Instant::now());
                }
            }
            PeekInput::Stay => {}
        }
        resize
    }
}

fn peek_header_lines(
    view: &HostProcessView,
    listed: Option<&Listed>,
    width: usize,
) -> Vec<Line<'static>> {
    let command = process_panel::command_identity(&view.snapshot.command);
    let (status, ran) = match listed {
        Some(listed) => (Span::styled(listed.label.clone(), listed.style), listed.ran),
        None => {
            let (status, style) = process_panel::process_activity_for(
                view.snapshot.state,
                view.quiet_seconds,
                view.snapshot.exit_code,
            );
            (Span::styled(status, style), Some(view.elapsed_seconds))
        }
    };
    let mut meta = vec![status];
    if let Some(ran) = ran {
        meta.push(Span::styled(
            format!(" · {}", subagent::format_elapsed_secs(ran)),
            Theme::dim(),
        ));
    }
    if let Some(quiet) = view
        .quiet_seconds
        .filter(|quiet| listed.is_none() && *quiet < process_panel::QUIET_LABEL_AFTER)
    {
        meta.push(Span::styled(
            format!(" · quiet {}", subagent::format_elapsed_secs(quiet)),
            Theme::dim(),
        ));
    }
    vec![
        Line::from(vec![
            Span::styled(super::activity::PROCESS_GLYPH, Theme::text_strong()),
            Span::styled(
                truncate_one_line(command, width.saturating_sub(2)),
                Theme::text_strong(),
            ),
        ]),
        Line::from(meta),
        Line::styled("─".repeat(width.max(1)), Theme::dim()),
    ]
}

fn peek_body_model(chunks: &[Chunk], truncated: bool) -> Vec<PeekBodyLine> {
    let mut lines = Vec::new();
    if truncated {
        lines.push(PeekBodyLine::Evicted);
    }
    let mut pending: Option<(Stream, String)> = None;
    for chunk in chunks {
        match pending.as_mut() {
            Some((stream, text))
                if *stream == chunk.stream && !text.ends_with('\n') && !text.ends_with('\r') =>
            {
                text.push_str(&chunk.text);
            }
            _ => {
                flush_pending_chunk(&mut lines, pending.take());
                pending = Some((chunk.stream, chunk.text.clone()));
            }
        }
    }
    flush_pending_chunk(&mut lines, pending);
    lines
}

fn flush_pending_chunk(lines: &mut Vec<PeekBodyLine>, pending: Option<(Stream, String)>) {
    let Some((stream, text)) = pending else {
        return;
    };
    for raw in text.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\n', '\r']).to_owned();
        if line.is_empty() && !raw.ends_with('\n') && !raw.ends_with('\r') {
            continue;
        }
        lines.push(PeekBodyLine::Output { stream, text: line });
    }
}

fn peek_output_lines(chunks: &[Chunk], truncated: bool, width: usize) -> Vec<Line<'static>> {
    if width == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    for item in peek_body_model(chunks, truncated) {
        match item {
            PeekBodyLine::Evicted => {
                lines.push(Line::styled(
                    truncate_one_line(EVICTED_NOTICE, width),
                    Theme::dim(),
                ));
            }
            PeekBodyLine::Output { stream, text } => {
                lines.extend(render_output_line(stream, &text, width));
            }
        }
    }
    lines
}

fn render_output_line(stream: Stream, text: &str, width: usize) -> Vec<Line<'static>> {
    match stream {
        Stream::Stdout => wrap_line_hard(text, width)
            .into_iter()
            .map(|part| Line::raw(part.to_owned()))
            .collect(),
        Stream::Stderr => {
            let tag_width = super::render::display_width(STDERR_TAG);
            let body_width = width.saturating_sub(tag_width).max(1);
            wrap_line_hard(text, body_width)
                .into_iter()
                .enumerate()
                .map(|(index, part)| {
                    if index == 0 {
                        Line::from(vec![
                            Span::styled(STDERR_TAG, Theme::dim()),
                            Span::raw(part.to_owned()),
                        ])
                    } else {
                        Line::from(vec![
                            Span::raw(" ".repeat(tag_width)),
                            Span::raw(part.to_owned()),
                        ])
                    }
                })
                .collect()
        }
    }
}

#[cfg(test)]
#[path = "process_peek_tests.rs"]
mod tests;
