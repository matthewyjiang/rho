//! The list's frame: a search line, the rows, the pane beside or below
//! them, and the key hints. It has the size of the pickers' overlay and
//! keeps it, so nothing moves as rows come and go.

use std::{ops::Range, time::Instant};

use crossterm::event::{KeyEvent, MouseButton, MouseEventKind};
use ratatui::{
    layout::{Position, Rect},
    style::Style,
    text::{Line, Span},
};

use super::{
    keys::{Confirm, Dialog, Letters, NewStep},
    nodes::Node,
    pane::{about_lines, pane_lines, pull_request_style, scrolled, AskScroll},
    rows::Row,
    SessionsView,
};
use crate::tui::{
    key_hints,
    line_editor_view::EditorPresentation,
    overlay_panel::{OverlayPanelFrame, PanelBody, PanelKeyOutcome, PanelMouseOutcome, PanelState},
    render::{display_width, fit_line, truncate_one_line, wrap_text_lines},
    session_states::SessionState,
    App, Theme, HISTORY_MOUSE_SCROLL_LINES,
};

const SELECTED: &str = "→ ";
/// The widest state word, and the gap after it.
const STATE_WIDTH: usize = 11;
/// Borders, search, footer, and the rules between them.
const CHROME_ROWS: u16 = 6;
/// The narrowest inside that has room for a pane beside the list, and below
/// it, and the fewest rows for the latter: smaller, what the row wants shows
/// under it.
const BESIDE_WIDTH: usize = 96;
const BELOW_WIDTH: usize = 60;
const BELOW_ROWS: usize = 12;
/// The most rows an ask takes under its row.
const INLINE_ROWS: usize = 6;

/// Where the selected row's pane goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pane {
    Beside,
    Below { rows: usize },
    Inline,
}

/// Where everything is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    outer: Rect,
    /// Between the borders.
    inner: usize,
    body: usize,
    list: Rect,
    /// How many rows `list` has.
    rows: usize,
    /// How wide a row is in `list`: beside the pane its divider ends one,
    /// elsewhere a gap before the border does.
    row: usize,
    pane: Pane,
    /// How many rows the notice takes, below the body.
    notice: usize,
}

impl Layout {
    fn of(area: Rect, view: &SessionsView) -> Self {
        // The margins of the pickers' overlay.
        let horizontal = (area.width / 20).clamp(1, 4);
        let vertical = (area.height / 12).clamp(1, 3);
        let outer = Rect::new(
            area.x + horizontal.min(area.width),
            area.y + vertical.min(area.height),
            area.width.saturating_sub(2 * horizontal),
            area.height.saturating_sub(2 * vertical),
        );
        let inner = usize::from(outer.width.saturating_sub(2));
        let body = usize::from(outer.height.saturating_sub(CHROME_ROWS).max(1));
        let notice = view.notice_lines(inner).len().min(body / 2);
        let below = body >= BELOW_ROWS;
        let body = body - notice;
        let (pane, width, rows) = if inner >= BESIDE_WIDTH {
            (Pane::Beside, inner * 63 / 100, body)
        } else if inner >= BELOW_WIDTH && below {
            let rows = body / 3;
            (Pane::Below { rows }, inner, body - rows - 1)
        } else {
            (Pane::Inline, inner, body)
        };
        Self {
            outer,
            inner,
            body,
            list: Rect::new(
                outer.x + 1,
                outer.y + 3,
                width as u16,
                (rows as u16).min(outer.height.saturating_sub(3)),
            ),
            rows,
            row: match pane {
                Pane::Beside => width,
                Pane::Below { .. } | Pane::Inline => width.saturating_sub(1),
            },
            pane,
            notice,
        }
    }
}

/// Widths of what follows the title.
#[derive(Clone, Copy)]
struct Columns {
    project: usize,
    pull_request: usize,
    time: usize,
}

impl Columns {
    fn of(view: &SessionsView, width: usize) -> Self {
        let widest = |text: fn(&Node) -> usize| {
            view.rows
                .iter()
                .map(|row| text(&view.nodes[row.node]))
                .max()
                .unwrap_or(0)
        };
        let project = widest(|node| display_width(&node.project));
        Self {
            project: project.min(if width < 60 { 9 } else { 14 }),
            // The first to go when there is no room.
            pull_request: if width < 54 {
                0
            } else {
                widest(|node| display_width(&node.pull_request_number()))
            },
            time: widest(|node| display_width(&node.time())),
        }
    }
}

impl Node {
    /// How long: the turn's time while one runs, else since it changed.
    fn time(&self) -> String {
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
    /// The rows on show, `height` lines of them.
    fn list_lines(&self, width: usize, height: usize, inline: bool) -> ListLines {
        let selected = self.selected_row();
        let about: Vec<Line<'static>> = selected
            .filter(|_| inline)
            .map(|at| {
                let indent = display_width(SELECTED) + STATE_WIDTH;
                let room = width.saturating_sub(indent + 1).max(10);
                let node = &self.nodes[self.rows[at].node];
                let mut lines = scrolled(
                    about_lines(node, room),
                    INLINE_ROWS.min(height.saturating_sub(1)).max(1),
                    self.ask_scroll(),
                );
                for line in &mut lines {
                    line.spans.insert(0, Span::raw(" ".repeat(indent)));
                }
                lines
            })
            .unwrap_or_default();
        self.scroll.list_rows.set(height);
        let total = self.rows.len() + about.len();
        let taken = selected.map(|at| at..at + 1 + about.len());
        let top = self.top(total, height, taken);
        let columns = Columns::of(self, width);
        let shown = top..total.min(top + height);
        let about_whole = selected.is_some_and(|at| {
            !about.is_empty() && shown.start <= at + 1 && at + 1 + about.len() <= shown.end
        });
        let lines = shown
            .map(|line| match selected {
                Some(at) if line > at && line <= at + about.len() => {
                    (at, about[line - at - 1].clone())
                }
                Some(at) if line > at => {
                    let row = line - about.len();
                    (row, self.row_line(row, columns, width))
                }
                _ => (line, self.row_line(line, columns, width)),
            })
            .collect();
        ListLines { lines, about_whole }
    }

    /// The first line that shows, moved just far enough for the `selected`
    /// ones while the list follows them.
    fn top(&self, total: usize, height: usize, selected: Option<Range<usize>>) -> usize {
        let mut top = self.scroll.top.get();
        if let Some(selected) = selected.filter(|_| self.scroll.follows.get()) {
            top = top
                .max(selected.end.saturating_sub(height))
                .min(selected.start);
        }
        top = top.min(total.saturating_sub(height));
        self.scroll.top.set(top);
        top
    }

    fn row_line(&self, at: usize, columns: Columns, width: usize) -> Line<'static> {
        let row = &self.rows[at];
        let node = &self.nodes[row.node];
        let selected = Some(&node.key) == self.selected.as_ref();
        let title_style = match (selected, node.state) {
            (true, _) => Theme::accent(),
            (false, SessionState::NeedsYou | SessionState::Failed | SessionState::Done) => {
                Theme::text_strong()
            }
            (false, SessionState::None) => Theme::dim(),
            (false, SessionState::Working | SessionState::Queued | SessionState::Watching) => {
                Theme::text()
            }
        };
        let state = match node.state {
            SessionState::None if node.here => "here",
            state => state.label(),
        };
        let (nesting, fold) = (nesting(row), fold(row));
        let after: usize = [columns.project, columns.pull_request, columns.time]
            .into_iter()
            .filter(|&column| column > 0)
            .map(|column| column + 2)
            .sum();
        let room = width
            .saturating_sub(display_width(SELECTED) + STATE_WIDTH + after)
            .saturating_sub(display_width(&nesting) + display_width(&fold))
            .max(4);
        let title = truncate_one_line(&node.title, room);
        let pad = room.saturating_sub(display_width(&title));
        let mut spans = vec![
            Span::styled(if selected { SELECTED } else { "  " }, Theme::accent()),
            Span::styled(format!("{state:<STATE_WIDTH$}"), node.state.style()),
            Span::styled(nesting, Theme::dim()),
            Span::styled(title, title_style),
            Span::styled(fold, Theme::dim()),
            Span::raw(" ".repeat(pad)),
        ];
        if columns.project > 0 {
            spans.extend(column(&node.project, columns.project, Theme::dim()));
        }
        if columns.pull_request > 0 {
            let style = node
                .pull_request
                .as_ref()
                .map_or(Theme::dim(), |named| pull_request_style(&named.summary));
            spans.extend(column(
                &node.pull_request_number(),
                columns.pull_request,
                style,
            ));
        }
        if columns.time > 0 {
            let time = node.time();
            let pad = columns.time.saturating_sub(display_width(&time));
            spans.push(Span::styled(
                format!("  {}{time}", " ".repeat(pad)),
                Theme::dim(),
            ));
        }
        Line::from(spans)
    }

    fn ask_scroll(&self) -> AskScroll<'_> {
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
    fn empty_line(&self) -> Line<'static> {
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
    fn notice_lines(&self, width: usize) -> Vec<Line<'static>> {
        let Some(notice) = self.notice.clone().or_else(|| self.trouble()) else {
            return Vec::new();
        };
        let mut lines = wrap_text_lines(&notice, width.saturating_sub(2), Theme::warning());
        for line in &mut lines {
            line.spans.insert(0, Span::raw(" "));
        }
        lines
    }

    fn pane(&self, width: usize, rows: usize) -> Vec<Line<'static>> {
        let Some(node) = self.selected_node() else {
            return Vec::new();
        };
        let preview = node
            .session
            .as_ref()
            .and_then(|session| self.previews.get(session));
        pane_lines(node, preview, width, rows, self.ask_scroll())
    }

    /// The line on top: the filter, or what is typed or confirmed instead,
    /// what goes at its right end, and the caret's column.
    fn top_line(&self, width: usize) -> (Line<'static>, Option<usize>) {
        let label = match &self.dialog {
            None => " Search  > ",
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

    fn draw(&self, area: Rect, now: Instant) -> OverlayPanelFrame {
        self.begin_ask();
        let layout = Layout::of(area, self);
        let Layout {
            outer, inner, body, ..
        } = layout;
        let width = usize::from(outer.width);
        let list_width = usize::from(layout.list.width);
        // The list, the border's own column, and the gap before it.
        let divider = (layout.pane == Pane::Beside).then_some(list_width + 2);
        let (top_line, caret) = self.top_line(inner);
        let mut lines = vec![
            border(width, '┌', '┐', self.title()),
            boxed(top_line, inner),
            rule(width, divider, '┬'),
        ];
        let inline = layout.pane == Pane::Inline;
        let list_rows = layout.rows;
        let row_width = layout.row;
        let shown = self.list_lines(row_width, list_rows, inline);
        let about_whole = shown.about_whole;
        let mut list: Vec<Line<'static>> = shown.lines.into_iter().map(|(_, line)| line).collect();
        if list.is_empty() {
            list.push(self.empty_line());
        }
        list.resize(list_rows, Line::default());
        match layout.pane {
            Pane::Beside => {
                let pane_width = inner.saturating_sub(list_width + 4);
                let mut pane = self.pane(pane_width, body);
                pane.resize(body, Line::default());
                for (left, right) in list.into_iter().zip(pane) {
                    let mut line = cell(left, list_width);
                    line.spans.push(Span::styled(" │ ", Theme::dim()));
                    line.spans.extend(cell(right, pane_width).spans);
                    lines.push(boxed(line, inner));
                }
            }
            Pane::Below { rows } => {
                lines.extend(list.into_iter().map(|line| boxed(line, inner)));
                lines.push(rule(width, None, '─'));
                let mut pane = self.pane(inner.saturating_sub(2), rows);
                pane.resize(rows, Line::default());
                for mut line in pane {
                    line.spans.insert(0, Span::raw(" "));
                    lines.push(boxed(line, inner));
                }
            }
            Pane::Inline => lines.extend(list.into_iter().map(|line| boxed(line, inner))),
        }
        // The pane always shows the selected row's; under the row it may
        // have scrolled away. One cut where nothing says so takes no keys.
        let on_screen = !inline || about_whole;
        self.mark_ask(on_screen && self.scroll.ask_rows.get() > 0, now);
        lines.push(rule(width, divider, '┴'));
        let mut notice = self.notice_lines(inner);
        if notice.len() > layout.notice {
            notice.truncate(layout.notice);
            if let Some(last) = notice.last_mut() {
                *last = Line::styled(" …", Theme::warning());
            }
        }
        lines.extend(notice.into_iter().map(|line| boxed(line, inner)));
        let hints = self.footer(inner.saturating_sub(2));
        lines.push(boxed(
            Line::styled(format!(" {hints}"), Theme::dim()),
            inner,
        ));
        lines.push(border(width, '└', '┘', ""));
        lines.truncate(usize::from(outer.height));
        let cursor = caret.map(|caret| {
            Position::new(
                outer.x + 1 + caret.min(inner.saturating_sub(1)) as u16,
                outer.y + 1,
            )
        });
        OverlayPanelFrame::whole(outer, lines, cursor)
    }

    /// The row at a cell of the screen, if one is.
    fn row_at(&self, area: Rect, at: Position) -> Option<usize> {
        let layout = Layout::of(area, self);
        if !layout.list.contains(at) {
            return None;
        }
        let inline = layout.pane == Pane::Inline;
        let line = usize::from(at.y - layout.list.y);
        self.list_lines(layout.row, layout.rows, inline)
            .lines
            .get(line)
            .map(|(row, _)| *row)
    }
}

/// The list's lines on show, each with its row's place.
struct ListLines {
    lines: Vec<(usize, Line<'static>)>,
    /// Whether what the selected row wants shows under it, all of it.
    about_whole: bool,
}

fn nesting(row: &Row) -> String {
    match row.depth {
        0 => String::new(),
        depth => format!(
            "{}{} ",
            "  ".repeat(depth - 1),
            if row.last { '└' } else { '├' }
        ),
    }
}

fn fold(row: &Row) -> String {
    match (row.children, row.unfolded) {
        (0, _) => String::new(),
        (count, false) => format!(" ▸ {count}"),
        (count, true) => format!(" ▾ {count}"),
    }
}

/// `text` in a column `width` wide, after a gap.
fn column(text: &str, width: usize, style: Style) -> [Span<'static>; 3] {
    let text = truncate_one_line(text, width);
    let pad = width.saturating_sub(display_width(&text));
    [
        Span::raw("  "),
        Span::styled(text, style),
        Span::raw(" ".repeat(pad)),
    ]
}

fn rule(width: usize, divider: Option<usize>, junction: char) -> Line<'static> {
    let text: String = (0..width)
        .map(|column| match column {
            0 => '├',
            column if column + 1 == width => '┤',
            column if divider == Some(column) => junction,
            _ => '─',
        })
        .collect();
    Line::styled(text, Theme::dim())
}

fn border(width: usize, left: char, right: char, title: &str) -> Line<'static> {
    let title = match title {
        "" => String::new(),
        title => truncate_one_line(&format!(" {title} "), width.saturating_sub(2)),
    };
    let fill = "─".repeat(width.saturating_sub(display_width(&title) + 2));
    Line::styled(format!("{left}{title}{fill}{right}"), Theme::dim())
}

/// `line` clipped and padded to `width`, its style moved onto its spans so
/// they keep it beside others.
fn cell(line: Line<'static>, width: usize) -> Line<'static> {
    let style = line.style;
    let mut line = fit_line(line, width);
    for span in &mut line.spans {
        span.style = style.patch(span.style);
    }
    line
}

fn boxed(line: Line<'static>, inner: usize) -> Line<'static> {
    let mut line = cell(line, inner);
    line.spans.insert(0, Span::styled("│", Theme::dim()));
    line.spans.push(Span::styled("│", Theme::dim()));
    line
}

impl PanelBody for SessionsView {
    fn state(&self) -> &PanelState {
        &self.panel
    }

    fn state_mut(&mut self) -> &mut PanelState {
        &mut self.panel
    }

    fn title(&self) -> &str {
        &self.title
    }

    fn footer(&self, width: usize) -> std::borrow::Cow<'_, str> {
        key_hints::fit(&self.hints(width), width).into()
    }

    /// Nothing the shared chrome scrolls: the list draws itself.
    fn body_lines(&self, _width: usize, _now: Instant) -> Vec<Line<'static>> {
        Vec::new()
    }

    fn frame(&self, area: Rect, now: Instant) -> Option<OverlayPanelFrame> {
        Some(self.draw(area, now))
    }

    /// The selected session's id, for the shared copy key.
    fn copy_text(&self) -> Option<String> {
        Some(self.selected_node()?.session.as_ref()?.to_string())
    }

    fn handle_key(&mut self, key: KeyEvent) -> PanelKeyOutcome {
        self.key(key)
    }

    fn handle_mouse(
        &mut self,
        kind: MouseEventKind,
        at: Position,
        area: Rect,
        now: Instant,
    ) -> PanelMouseOutcome {
        let scroll = |top: usize| {
            self.scroll.follows.set(false);
            self.scroll.top.set(top);
        };
        let top = self.scroll.top.get();
        match kind {
            // The next frame holds it to the last page.
            MouseEventKind::ScrollUp => scroll(top.saturating_sub(HISTORY_MOUSE_SCROLL_LINES)),
            MouseEventKind::ScrollDown => scroll(top.saturating_add(HISTORY_MOUSE_SCROLL_LINES)),
            // What is being typed stays with its session.
            MouseEventKind::Down(MouseButton::Left) if self.dialog.is_none() => {
                // The first click selected what the second opens, though the
                // rows may have moved since: an ask shows under its row only
                // while that is selected.
                if self.clicks.register(now, at.x, at.y, /*index*/ 0) {
                    return if self.open_selected() {
                        PanelMouseOutcome::Close
                    } else {
                        PanelMouseOutcome::Handled
                    };
                }
                let Some(row) = self.row_at(area, at) else {
                    self.clicks.cancel();
                    return PanelMouseOutcome::Handled;
                };
                self.select_row(row);
            }
            _ => {}
        }
        PanelMouseOutcome::Handled
    }

    fn close(mut self: Box<Self>, app: &mut App) {
        let stays = self.opens.is_none();
        app.sessions_view_opens = self.opens.take();
        app.resume_after_sessions();
        if stays {
            app.gate_unstarted_session();
        }
    }
}
