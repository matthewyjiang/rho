//! `/background`: what the session runs in the background and what ended,
//! in one list. Enter opens the selected one, a process's output, a
//! subagent or a workflow run, and `s` stops it once Enter confirmed.
//!
//! The rows come from `daemon_background`; this owns the selection and the
//! keys. A process or a subagent opens over the list, which is there again
//! once the person leaves it.

use std::{borrow::Cow, ops::Range, time::Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use super::{
    activity::{AGENT_GLYPH, PROCESS_GLYPH},
    agent_rail::SubagentAttachTarget,
    daemon_background::{WorkId, WorkKind, WorkRow, WorkState},
    display_width,
    overlay_panel::{reveal_panel_cursor, terminal_area, PanelBody, PanelKeyOutcome, PanelState},
    panel_text::indented_wrapped_lines,
    process_panel::command_identity,
    process_peek::Listed,
    render::truncate_one_line,
    App, ComposerMode, DefaultTerminal, PanelOverlay, Theme,
};
use rho_other_agents::subagent::format_elapsed_secs;
use rho_sessions::keybindings::KeyBinding;

/// What the last key asked of the app, which the view cannot do itself.
#[derive(Debug)]
enum Action {
    Close,
    Open(WorkRow),
    Stop(WorkId),
}

/// What the latest rows changed of an open list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    Same,
    Changed,
    /// The selection is on another line, which may be out of view.
    SelectionMoved,
}

#[derive(Debug)]
pub(super) struct BackgroundView {
    /// The key that opens the list closes it too.
    toggle: Option<KeyBinding>,
    rows: Vec<WorkRow>,
    /// What ended is still on its way.
    loading: bool,
    selected: Option<WorkId>,
    /// The work `s` asked to stop, until Enter or Esc.
    confirming: Option<WorkRow>,
    /// Why the last key did nothing, until the next.
    notice: Option<String>,
    action: Option<Action>,
    panel: PanelState,
}

impl BackgroundView {
    fn new(toggle: Option<KeyBinding>) -> Self {
        Self {
            toggle,
            rows: Vec::new(),
            loading: true,
            selected: None,
            confirming: None,
            notice: None,
            action: None,
            panel: PanelState::default(),
        }
    }

    /// Takes the latest rows, keeping the selection on its work. Returns
    /// what that changed.
    fn show(&mut self, rows: Vec<WorkRow>, loading: bool) -> Shown {
        if self.rows == rows && self.loading == loading {
            return Shown::Same;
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
        if self.selected_index() == selected_before {
            Shown::Changed
        } else {
            Shown::SelectionMoved
        }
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

    fn select(&mut self, index: usize) {
        let last = self.rows.len().saturating_sub(1);
        self.selected = self.rows.get(index.min(last)).map(|row| row.id.clone());
    }

    fn confirm_key(&mut self, key: KeyEvent) -> PanelKeyOutcome {
        match (key.modifiers, key.code) {
            (KeyModifiers::CONTROL, KeyCode::Char('c')) => return PanelKeyOutcome::Unhandled,
            (_, KeyCode::Enter) => {
                self.action = self.confirming.take().map(|row| Action::Stop(row.id));
            }
            (_, KeyCode::Esc) => self.confirming = None,
            _ => {}
        }
        PanelKeyOutcome::Handled
    }

    fn browse_key(&mut self, key: KeyEvent) -> PanelKeyOutcome {
        let at = self.selected_index().unwrap_or_default();
        match (key.modifiers, key.code) {
            (KeyModifiers::NONE, KeyCode::Up | KeyCode::Char('k')) => {
                self.select(at.saturating_sub(1));
            }
            (KeyModifiers::NONE, KeyCode::Down | KeyCode::Char('j')) => self.select(at + 1),
            (_, KeyCode::Home) => self.select(0),
            (_, KeyCode::End) => self.select(usize::MAX),
            (KeyModifiers::NONE, KeyCode::Char('s')) => {
                self.confirming = self.stoppable().cloned();
            }
            (KeyModifiers::NONE, KeyCode::Enter) => {
                self.action = self.selected_row().cloned().map(Action::Open);
            }
            // Close and page keys.
            _ => return PanelKeyOutcome::Unhandled,
        }
        PanelKeyOutcome::Handled
    }
}

impl PanelBody for BackgroundView {
    fn state(&self) -> &PanelState {
        &self.panel
    }

    fn state_mut(&mut self) -> &mut PanelState {
        &mut self.panel
    }

    fn title(&self) -> &str {
        "Background"
    }

    fn footer(&self, _width: usize) -> Cow<'_, str> {
        if self.confirming.is_some() {
            "Enter stop · Esc cancel"
        } else if self.stoppable().is_some() {
            "Enter open · s stop · Esc close"
        } else if self.selected_row().is_some() {
            "Enter open · Esc close"
        } else {
            "Esc close"
        }
        .into()
    }

    fn body_lines(&self, width: usize, _now: Instant) -> Vec<Line<'static>> {
        if self.rows.is_empty() {
            let empty = if self.loading {
                " Loading"
            } else {
                " Nothing in the background"
            };
            return vec![Line::styled(empty, Theme::dim())];
        }
        let selected = self.selected_index();
        self.rows
            .iter()
            .enumerate()
            .map(|(index, row)| row_line(row, selected == Some(index), width))
            .collect()
    }

    fn pinned_lines(&self, width: usize) -> Vec<Line<'static>> {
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

    fn cursor_rows(&self, _width: usize) -> Option<Range<usize>> {
        self.selected_index().map(|index| index..index + 1)
    }

    fn handle_key(&mut self, key: KeyEvent) -> PanelKeyOutcome {
        self.notice = None;
        if self
            .toggle
            .as_ref()
            .is_some_and(|toggle| toggle.matches(key))
        {
            self.action = Some(Action::Close);
            PanelKeyOutcome::Handled
        } else if self.confirming.is_some() {
            self.confirm_key(key)
        } else {
            self.browse_key(key)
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
    let lead = format!("{marker} {label:<11}  ");
    let name = match row.kind_glyph() {
        Some(glyph) => format!("{glyph}{}", work_title(row)),
        None => format!("workflow {}", work_title(row)),
    };
    let time = match (row.ended_ago, row.ran) {
        (Some(ago), _) => format!("{} ago", format_elapsed_secs(ago)),
        (None, Some(ran)) => format_elapsed_secs(ran),
        (None, None) => String::new(),
    };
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
    /// Opens `/background`.
    pub(super) fn execute_background_command(&mut self) -> anyhow::Result<()> {
        let toggle = self.info.runtime.keybindings.open_background.clone();
        self.input_ui
            .set_composer(ComposerMode::Panel(PanelOverlay::Background(Box::new(
                BackgroundView::new(toggle),
            ))));
        self.read_ended_background();
        self.update_background_view();
        self.set_status_quiet("background");
        Ok(())
    }

    pub(super) fn background_view_mut(&mut self) -> Option<&mut BackgroundView> {
        match self.input_ui.composer_mut() {
            ComposerMode::Panel(PanelOverlay::Background(view)) => Some(view),
            _ => None,
        }
    }

    /// Brings an open `/background` up to date with the daemon's lists and
    /// the rails' clocks, its selection in view. Returns whether it changed.
    pub(super) fn refresh_background_view(&mut self, terminal: &DefaultTerminal) -> bool {
        let shown = self.update_background_view();
        if shown == Shown::SelectionMoved {
            if let (Some(view), Some(area)) = (self.background_view_mut(), terminal_area(terminal))
            {
                reveal_panel_cursor(view, area);
            }
        }
        shown != Shown::Same
    }

    fn update_background_view(&mut self) -> Shown {
        if !self.background_view_open() {
            return Shown::Same;
        }
        let rows = self.background_rows();
        let loading = self.daemon_rail.background.ended_unread();
        self.background_view_mut()
            .map_or(Shown::Same, |view| view.show(rows, loading))
    }

    pub(super) fn background_view_open(&self) -> bool {
        matches!(
            self.input_ui.composer(),
            ComposerMode::Panel(PanelOverlay::Background(_))
        )
    }

    /// The key that opens `/background`, as a hint names it.
    pub(super) fn background_hint(&self) -> Option<String> {
        let key = self.info.runtime.keybindings.open_background.as_ref()?;
        Some(key.hint())
    }

    /// Says `notice` in an open `/background`, until its next key.
    pub(super) fn say_in_background_view(&mut self, notice: String) {
        if let Some(view) = self.background_view_mut() {
            view.notice = Some(notice);
        }
    }

    /// Does what the last key in `/background` asked for.
    pub(super) fn act_on_background_view(&mut self, terminal: &DefaultTerminal) {
        let Some(action) = self
            .background_view_mut()
            .and_then(|view| view.action.take())
        else {
            return;
        };
        match action {
            Action::Close => self.close_panel_overlay(),
            Action::Open(row) => self.open_background_work(&row),
            Action::Stop(id) => {
                self.stop_background(id);
                self.refresh_background_view(terminal);
            }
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
                self.close_panel_overlay();
                self.workflow_panel.request_watch(row.id.id.clone());
            }
        }
    }
}
