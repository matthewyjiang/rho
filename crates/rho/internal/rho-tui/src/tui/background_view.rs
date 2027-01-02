//! `/background`: what the session runs in the background and what ended,
//! in one list. Enter opens the selected one, a process's output, a
//! subagent or a workflow run, and `s` stops it once Enter confirmed.
//!
//! The rows come from `daemon_background`; this owns the selection and the
//! keys. A process or a subagent opens over the list, which is there again
//! once the person leaves it.

use std::{borrow::Cow, sync::LazyLock};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    layout::Position,
    style::{Modifier, Style},
    text::{Line, Span},
};

use super::{
    activity::{AGENT_GLYPH, PROCESS_GLYPH},
    agent_rail::SubagentAttachTarget,
    daemon_background::{WorkId, WorkKind, WorkRow, WorkState},
    display_width,
    panel_text::indented_wrapped_lines,
    panels::{docked, then, Click, Kind, Offered, Paint, Panel, Row, Section, Then, Typing, View},
    process_panel::command_identity,
    process_peek::Listed,
    render::truncate_one_line,
    window::Side,
    App, Theme,
};
use ratatui::Frame;
use rho_other_agents::subagent::format_elapsed_secs;
use rho_tui_parts::{Pane, Scroll};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Do {
    Step(isize),
    First,
    Last,
    Page(isize),
    Open,
    AskToStop,
    Stop,
    KeepRunning,
}

static SECTIONS: LazyLock<Vec<Section<Do>>> = LazyLock::new(|| {
    use Do::*;
    use KeyCode::*;
    vec![
        Section::new(
            "Background",
            [
                Row::new(
                    [
                        (Up, Step(-1)),
                        (Down, Step(1)),
                        (Char('j'), Step(1)),
                        (Char('k'), Step(-1)),
                    ],
                    "Select",
                ),
                Row::new([(Home, First), (End, Last)], "First or last"),
                Row::new([(PageUp, Page(-1)), (PageDown, Page(1))], "Scroll a page"),
                Row::new([(Enter, Open)], "Open").in_footer(2),
                Row::new([(Char('s'), AskToStop)], "Stop").in_footer(5),
            ],
        ),
        Section::prompts([
            Row::new([(Enter, Stop)], "Stop").in_footer(5),
            Row::new([(Esc, KeepRunning)], "Keep running").in_footer(4),
        ]),
    ]
});

const NAME: &str = "Background";

pub(super) const KIND: Kind = Kind {
    name: Cow::Borrowed(NAME),
    side: Side::Right,
    open: |app| {
        app.read_ended_background();
        let mut view = BackgroundView::default();
        view.show(
            app.background_rows(),
            app.daemon_rail.background.ended_unread(),
        );
        docked(view)
    },
};

#[derive(Default)]
pub(super) struct BackgroundView {
    rows: Vec<WorkRow>,
    /// What ended is still on its way.
    loading: bool,
    selected: Option<WorkId>,
    /// The work `s` asked to stop, until Enter or Esc.
    confirming: Option<WorkRow>,
    /// Why the last key did nothing, until the next.
    notice: Option<String>,
    scroll: Scroll,
}

impl BackgroundView {
    /// Takes the latest rows, keeping the selection on its work. Returns
    /// what that changed.
    fn show(&mut self, rows: Vec<WorkRow>, loading: bool) -> bool {
        if self.rows == rows && self.loading == loading {
            return false;
        }
        let selected_before = self.selected_index();
        self.rows = rows;
        self.loading = loading;
        if self.selected_row().is_none() {
            self.selected = self.rows.first().map(|row| row.id.clone());
        }
        // Nothing left to stop once it ended by itself.
        let confirming = self.confirming.take();
        self.confirming = confirming.filter(|asked| {
            self.rows
                .iter()
                .any(|row| row.id == asked.id && row.state.is_running())
        });
        if self.selected_index() != selected_before {
            self.scroll.follow();
        }
        true
    }

    fn selected_index(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.rows.iter().position(|row| &row.id == selected)
    }

    fn selected_row(&self) -> Option<&WorkRow> {
        self.rows.get(self.selected_index()?)
    }

    /// The selected row, while a stop can be asked for.
    fn stoppable(&self) -> Option<&WorkRow> {
        self.selected_row()
            .filter(|row| row.state.is_running() && row.state != WorkState::Stopping)
    }

    fn select_index(&mut self, index: usize) {
        let last = self.rows.len().saturating_sub(1);
        self.selected = self.rows.get(index.min(last)).map(|row| row.id.clone());
    }
}

impl View for BackgroundView {
    fn scroll(&mut self, _at: Position) -> &mut Scroll {
        &mut self.scroll
    }

    fn typing(&self) -> Typing {
        match self.confirming {
            Some(_) => Typing::Everything,
            None => Typing::Nothing,
        }
    }

    fn text(&mut self, _key: KeyEvent) {
        self.notice = None;
    }

    fn pinned(&self, width: usize) -> Vec<Line<'static>> {
        if let Some(row) = &self.confirming {
            let title = truncate_one_line(work_title(row), width.saturating_sub(7));
            return vec![
                Line::default(),
                Line::styled(format!(" Stop {title}?"), Theme::text()),
            ];
        }
        self.notice.as_ref().map_or_else(Vec::new, |notice| {
            indented_wrapped_lines(notice, 1, width, Theme::warning())
        })
    }
}

impl Panel for BackgroundView {
    type Action = Do;
    type Row = WorkId;

    fn sections(&self) -> &[Section<Do>] {
        &SECTIONS
    }

    fn offers(&self, action: Do) -> bool {
        if self.confirming.is_some() {
            return matches!(action, Do::Stop | Do::KeepRunning);
        }
        match action {
            Do::Step(_) | Do::First | Do::Last | Do::Page(_) => true,
            Do::Open => self.selected_row().is_some(),
            Do::AskToStop => self.stoppable().is_some(),
            Do::Stop | Do::KeepRunning => false,
        }
    }

    fn act(&mut self, action: Offered<Do>) -> Then {
        self.notice = None;
        let at = self.selected_index().unwrap_or_default();
        match action.action() {
            Do::Page(pages) => {
                self.scroll.page(pages);
                return None;
            }
            Do::Step(by) => self.select_index(at.saturating_add_signed(by)),
            Do::First => self.select_index(0),
            Do::Last => self.select_index(usize::MAX),
            Do::Open => {
                let row = self.selected_row()?.clone();
                return then(move |app| app.open_background_work(&row));
            }
            Do::AskToStop => self.confirming = self.stoppable().cloned(),
            Do::KeepRunning => self.confirming = None,
            Do::Stop => {
                let id = self.confirming.take()?.id;
                return then(move |app| {
                    app.stop_background(id);
                    app.refresh_background_view();
                });
            }
        }
        self.scroll.follow();
        None
    }

    fn select(&mut self, row: WorkId) -> bool {
        self.selected = Some(row);
        self.selected_row().is_some()
    }

    fn draw(&mut self, frame: &mut Frame<'_>, pane: &mut Pane, paint: Paint<'_, Self>) {
        let width = usize::from(pane.body.width);
        if self.rows.is_empty() {
            let empty = if self.loading {
                " Loading"
            } else {
                " Nothing in the background"
            };
            pane.empty(frame, Line::styled(empty, Theme::dim()));
            return;
        }
        let selected = self.selected_index();
        let visible = self.scroll.visible(
            self.rows.len(),
            usize::from(pane.body.height),
            selected.map(|at| at..at + 1),
        );
        pane.bar(frame, pane.body, &mut self.scroll);
        for (y, index) in visible.enumerate() {
            let row = &self.rows[index];
            let line = row_line(row, selected == Some(index), width);
            let target = self.confirming.is_none().then(|| {
                (
                    &mut *paint.clicks,
                    Click {
                        row: Some(row.id.clone()),
                        action: Do::Open,
                    },
                    Theme::list_hover(),
                )
            });
            pane.row(frame, y, line, target);
        }
    }
}

/// A command's first line, or the title as it is.
fn work_title(row: &WorkRow) -> &str {
    command_identity(&row.title)
}

fn state_label(state: WorkState) -> (Cow<'static, str>, Style) {
    match state {
        WorkState::Running => ("running".into(), Theme::accent()),
        WorkState::NeedsInput => (
            "needs input".into(),
            Theme::warning().add_modifier(Modifier::BOLD),
        ),
        WorkState::Stopping => ("stopping".into(), Theme::dim()),
        WorkState::Done => ("done".into(), Theme::dim()),
        WorkState::Exited(Some(code)) => (format!("exit {code}").into(), Theme::error()),
        WorkState::Exited(None) => ("exited".into(), Theme::error()),
        WorkState::Failed => ("failed".into(), Theme::error()),
        WorkState::Stopped => ("stopped".into(), Theme::dim()),
        WorkState::Lost => ("ended".into(), Theme::dim()),
    }
}

fn row_line(row: &WorkRow, selected: bool, width: usize) -> Line<'static> {
    let (label, state_style) = state_label(row.state);
    let marker = if selected { "→" } else { " " };
    let lead = format!(" {marker} {label:<11} ");
    let name = match row.kind_glyph() {
        Some(glyph) => format!("{glyph}{}", work_title(row)),
        None => format!("workflow {}", work_title(row)),
    };
    let time = match (row.ended_ago, row.ran) {
        (Some(ago), _) => format!("{} ago", format_elapsed_secs(ago)),
        (None, Some(ran)) => format_elapsed_secs(ran),
        (None, None) => String::new(),
    };
    let width = width.saturating_sub(1);
    let room = width.saturating_sub(display_width(&lead) + display_width(&time) + 2);
    let name = truncate_one_line(&name, room.max(1));
    let gap =
        width.saturating_sub(display_width(&lead) + display_width(&name) + display_width(&time));
    let name_style = if selected {
        Theme::text_strong().add_modifier(Modifier::BOLD)
    } else {
        Theme::text()
    };
    Line::from(vec![
        Span::styled(lead, state_style),
        Span::styled(name, name_style),
        Span::raw(" ".repeat(gap)),
        Span::styled(time, Theme::dim()),
    ])
}

impl WorkRow {
    /// The glyph the rails give its kind; a workflow says so in words.
    fn kind_glyph(&self) -> Option<&'static str> {
        match self.id.kind {
            WorkKind::Process => Some(PROCESS_GLYPH),
            WorkKind::Agent => Some(AGENT_GLYPH),
            WorkKind::Workflow => None,
        }
    }
}

impl App {
    pub(super) fn execute_background_command(&mut self) -> anyhow::Result<()> {
        self.toggle_panel(NAME);
        Ok(())
    }

    pub(super) fn refresh_background_view(&mut self) -> bool {
        if !self.background_view_open() {
            return false;
        }
        let rows = self.background_rows();
        let loading = self.daemon_rail.background.ended_unread();
        self.window
            .docked_mut::<BackgroundView>()
            .is_some_and(|view| view.show(rows, loading))
    }

    pub(super) fn background_view_open(&self) -> bool {
        self.window.docked::<BackgroundView>().is_some()
    }

    /// What opens `/background`, as a hint names it: the command, while the
    /// key would open another panel.
    pub(super) fn background_hint(&self) -> Option<String> {
        Some(
            self.panel_key(NAME)
                .unwrap_or_else(|| "/background".to_owned()),
        )
    }

    /// Says `notice` in an open `/background`, until its next key.
    pub(super) fn say_in_background_view(&mut self, notice: String) {
        if let Some(view) = self.window.docked_mut::<BackgroundView>() {
            view.notice = Some(notice);
        }
    }

    fn open_background_work(&mut self, row: &WorkRow) {
        match row.id.kind {
            WorkKind::Process => {
                let (label, style) = state_label(row.state);
                self.open_listed_process(
                    row.id.id.clone(),
                    row.title.clone(),
                    Listed {
                        label,
                        style,
                        live: row.state.is_running(),
                        ran: row.ran,
                    },
                );
            }
            WorkKind::Agent => {
                let target = SubagentAttachTarget {
                    run_id: row.id.id.clone(),
                    agent_id: "agent".into(),
                };
                if let Err(error) = self.enter_attach_view(&target) {
                    self.say_in_background_view(format!("could not open agent: {error}"));
                }
            }
            // Watching a run takes the whole terminal, which would leave
            // the turn's questions unseen.
            WorkKind::Workflow if self.is_ui_busy() => self.say_in_background_view(
                "could not open workflow: a model turn is running".to_owned(),
            ),
            WorkKind::Workflow => {
                self.close_side(Side::Right);
                self.workflow_panel.request_watch(row.id.id.clone());
            }
        }
    }
}

#[cfg(test)]
#[path = "background_view_tests.rs"]
mod tests;
