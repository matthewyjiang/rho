//! `/triggers`: the machine's triggers in one list, across projects. Enter
//! opens the selected one's session, `r` runs it, `p` pauses or resumes it,
//! and `d` deletes it once Enter confirmed.
//!
//! The list is `rho/triggers/list`, asked for again every [`RAIL_POLL`]
//! while the view is open and after each key that changed something.
//! Requests run beside the view, which hears of their answers on a channel.

use std::{borrow::Cow, future::Future, ops::Range, sync::Arc, time::Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use rho_protocol::{
    methods::{TriggersList, TriggersPause, TriggersRemove, TriggersRun},
    ListedTrigger, SessionId, TriggerRunAnswer, TriggerTarget, TriggersListParams,
    TriggersPauseParams, TriggersRemoveParams, TriggersRunParams,
};
use tokio::sync::mpsc;

use super::{
    agent_rail::ChildTarget,
    daemon_jobs::RAIL_POLL,
    display_width,
    overlay_panel::{reveal_panel_cursor, terminal_area, PanelBody, PanelKeyOutcome, PanelState},
    panel_text::indented_wrapped_lines,
    render::truncate_one_line,
    App, ComposerMode, DefaultTerminal, PanelOverlay, Theme,
};
use crate::app::daemon_client::Daemon;
use rho_other_agents::subagent::unix_now_secs;
use rho_sessions::app::triggers::{facts, when, Standing};

/// An answer to a request of the view's.
enum Answer {
    Listed(Vec<ListedTrigger>),
    /// The triggers could not be read, and why.
    Unreadable(String),
    /// A key's request ended, which may leave something to say.
    Done(Option<String>),
}

/// The `/triggers` overlay.
pub(super) struct TriggersView {
    daemon: Arc<Daemon>,
    /// The session this TUI follows, which is open already.
    followed: Option<SessionId>,
    answers: mpsc::UnboundedReceiver<Answer>,
    answer: mpsc::UnboundedSender<Answer>,
    /// When the list was last asked for.
    asked: Option<Instant>,
    /// The triggers by name; `None` before the first answer.
    triggers: Option<Vec<ListedTrigger>>,
    unreadable: Option<String>,
    /// The selected trigger's name.
    selected: Option<String>,
    /// The trigger `d` asked to delete, until Enter or Esc.
    confirming: Option<String>,
    /// What the last key came to, until the next.
    notice: Option<String>,
    /// The session closing the view opens.
    open: Option<SessionId>,
    panel: PanelState,
}

impl std::fmt::Debug for TriggersView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TriggersView")
            .field("selected", &self.selected)
            .field("confirming", &self.confirming)
            .finish_non_exhaustive()
    }
}

impl TriggersView {
    fn new(daemon: Arc<Daemon>, followed: Option<SessionId>) -> Self {
        let (answer, answers) = mpsc::unbounded_channel();
        Self {
            daemon,
            followed,
            answers,
            answer,
            asked: None,
            triggers: None,
            unreadable: None,
            selected: None,
            confirming: None,
            notice: None,
            open: None,
            panel: PanelState::default(),
        }
    }

    /// Runs `request` beside the view, which takes its answer later.
    fn send<F>(&self, request: impl FnOnce(Arc<Daemon>) -> F)
    where
        F: Future<Output = Answer> + Send + 'static,
    {
        let answer = self.answer.clone();
        let request = request(Arc::clone(&self.daemon));
        tokio::spawn(async move {
            // Nobody hears it once the view closed.
            let _ = answer.send(request.await);
        });
    }

    /// Takes the answers that arrived and asks for the list when it is due.
    /// Returns whether anything changed.
    fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(answer) = self.answers.try_recv() {
            changed = true;
            match answer {
                Answer::Listed(triggers) => self.show(triggers),
                Answer::Unreadable(why) => self.unreadable = Some(why),
                Answer::Done(notice) => {
                    self.notice = notice;
                    self.asked = None;
                }
            }
        }
        if self.asked.is_none_or(|asked| asked.elapsed() >= RAIL_POLL) {
            self.asked = Some(Instant::now());
            self.send(|daemon| async move {
                match daemon
                    .ask::<TriggersList>(&TriggersListParams::default())
                    .await
                {
                    Ok(list) => Answer::Listed(list.triggers),
                    Err(error) => Answer::Unreadable(error.brief()),
                }
            });
        }
        changed
    }

    /// Takes the latest list, keeping the selection on its trigger.
    fn show(&mut self, triggers: Vec<ListedTrigger>) {
        let at = self.selected_index().unwrap_or_default();
        self.triggers = Some(triggers);
        self.unreadable = None;
        if self.selected_index().is_none() {
            self.select(at);
        }
        let there = |name: &String| self.rows().iter().any(|row| &row.trigger.name == name);
        self.confirming = self.confirming.clone().filter(there);
    }

    fn rows(&self) -> &[ListedTrigger] {
        self.triggers.as_deref().unwrap_or_default()
    }

    fn selected_index(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.rows()
            .iter()
            .position(|row| &row.trigger.name == selected)
    }

    fn selected_row(&self) -> Option<&ListedTrigger> {
        self.rows().get(self.selected_index()?)
    }

    fn select(&mut self, index: usize) {
        let last = self.rows().len().saturating_sub(1);
        let row = self.rows().get(index.min(last));
        self.selected = row.map(|row| row.trigger.name.clone());
    }

    /// Asks to open the selected trigger's session: the one it runs in, or
    /// the one its last run started.
    fn open_selected(&mut self) -> PanelKeyOutcome {
        let Some(row) = self.selected_row() else {
            return PanelKeyOutcome::Handled;
        };
        let session = match &row.trigger.target {
            TriggerTarget::Session { session } => Some(session),
            _ => row.last_run.as_ref().map(|run| &run.session),
        };
        let Some(session) = session.cloned() else {
            self.notice = Some("could not open session: it did not run yet".to_owned());
            return PanelKeyOutcome::Handled;
        };
        self.open = Some(session).filter(|session| self.followed.as_ref() != Some(session));
        // The shared keys close the view, which then opens the session.
        PanelKeyOutcome::Unhandled
    }

    fn run_selected(&self) {
        let Some(name) = self.selected.clone() else {
            return;
        };
        self.send(|daemon| async move {
            let params = TriggersRunParams::new(name, /*text*/ None);
            Answer::Done(match daemon.ask::<TriggersRun>(&params).await {
                Ok(TriggerRunAnswer::NothingNew) => {
                    Some("the check printed nothing new".to_owned())
                }
                Ok(_) => None,
                Err(error) => Some(format!("could not run trigger: {}", error.brief())),
            })
        });
    }

    fn pause_selected(&self) {
        let Some(row) = self.selected_row() else {
            return;
        };
        let params = TriggersPauseParams::new(row.trigger.name.clone(), !row.trigger.paused);
        self.send(|daemon| async move {
            let paused = daemon.ask::<TriggersPause>(&params).await;
            Answer::Done(paused.err().map(|error| {
                let what = if params.paused { "pause" } else { "resume" };
                format!("could not {what} trigger: {}", error.brief())
            }))
        });
    }

    fn confirm_key(&mut self, key: KeyEvent) -> PanelKeyOutcome {
        match (key.modifiers, key.code) {
            (KeyModifiers::CONTROL, KeyCode::Char('c')) => return PanelKeyOutcome::Unhandled,
            (_, KeyCode::Enter) => {
                if let Some(name) = self.confirming.take() {
                    self.send(|daemon| async move {
                        let params = TriggersRemoveParams::new(name);
                        let removed = daemon.ask::<TriggersRemove>(&params).await;
                        Answer::Done(
                            removed.err().map(|error| {
                                format!("could not delete trigger: {}", error.brief())
                            }),
                        )
                    });
                }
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
            (KeyModifiers::NONE, KeyCode::Enter) => return self.open_selected(),
            (KeyModifiers::NONE, KeyCode::Char('r')) => self.run_selected(),
            (KeyModifiers::NONE, KeyCode::Char('p')) => self.pause_selected(),
            (KeyModifiers::NONE, KeyCode::Char('d')) => {
                self.confirming = self.selected_row().map(|row| row.trigger.name.clone());
            }
            // Close and page keys.
            _ => return PanelKeyOutcome::Unhandled,
        }
        PanelKeyOutcome::Handled
    }

    /// The body's rows at `width`, and those the selection takes.
    fn lines(&self, width: usize) -> (Vec<Line<'static>>, Option<Range<usize>>) {
        let empty = match (&self.unreadable, &self.triggers) {
            (Some(why), _) => Some((format!("could not list triggers: {why}"), Theme::warning())),
            (None, None) => Some(("Loading".to_owned(), Theme::dim())),
            (None, Some(triggers)) if triggers.is_empty() => {
                let how = "No triggers. Ask Rho to do something every day, or when CI fails.";
                Some((how.to_owned(), Theme::dim()))
            }
            (None, Some(_)) => None,
        };
        if let Some((text, style)) = empty {
            return (indented_wrapped_lines(&text, 1, width, style), None);
        }
        let (mut lines, mut selected_lines) = (Vec::new(), None);
        for row in self.rows() {
            let selected = self.selected.as_ref() == Some(&row.trigger.name);
            let first = lines.len();
            lines.extend(row_lines(row, selected, width));
            if selected {
                selected_lines = Some(first..lines.len());
            }
        }
        (lines, selected_lines)
    }
}

fn standing_style(standing: Standing<'_>) -> Style {
    match standing {
        Standing::NeedsYou(_) => Theme::warning().add_modifier(Modifier::BOLD),
        Standing::CheckFailed(_) | Standing::NotOpened(_) | Standing::Failed => Theme::error(),
        Standing::LimitReached { .. } => Theme::warning(),
        Standing::Running | Standing::Waiting => Theme::accent(),
        Standing::Paused | Standing::Ready => Theme::dim(),
    }
}

/// How the trigger stands, its name and when it runs; under that its
/// [`facts`]; under that what went wrong, or why it asks.
fn row_lines(row: &ListedTrigger, selected: bool, width: usize) -> Vec<Line<'static>> {
    const INDENT: usize = 17;
    let standing = Standing::of(row);
    let marker = if selected { "→" } else { " " };
    let lead = format!("{marker} {:<13}  ", standing.label());
    let time = when(row.trigger.when.as_ref());
    let room = width.saturating_sub(display_width(&lead) + display_width(&time) + 2);
    let name = truncate_one_line(&row.trigger.name, room.max(1));
    let gap =
        width.saturating_sub(display_width(&lead) + display_width(&name) + display_width(&time));
    let name_style = if selected {
        Theme::text_strong().add_modifier(Modifier::BOLD)
    } else {
        Theme::text()
    };
    let now = unix_now_secs();
    let under = |text: &str, style| {
        let text = truncate_one_line(text, width.saturating_sub(INDENT).max(1));
        Line::styled(format!("{}{text}", " ".repeat(INDENT)), style)
    };
    let facts = facts(row, now, &chrono::Local);
    let mut lines = vec![
        Line::from(vec![
            Span::styled(lead, standing_style(standing)),
            Span::styled(name, name_style),
            Span::raw(" ".repeat(gap)),
            Span::styled(time, Theme::dim()),
        ]),
        under(&facts.join(" · "), Theme::dim()),
    ];
    if let Some(why) = standing.why(now, &chrono::Local) {
        lines.push(under(&why, Theme::warning()));
    }
    lines
}

impl PanelBody for TriggersView {
    fn state(&self) -> &PanelState {
        &self.panel
    }

    fn state_mut(&mut self) -> &mut PanelState {
        &mut self.panel
    }

    fn title(&self) -> &str {
        "Triggers"
    }

    fn footer(&self, _width: usize) -> Cow<'_, str> {
        if self.confirming.is_some() {
            return "Enter delete · Esc cancel".into();
        }
        match self.selected_row() {
            None => "Esc close",
            Some(row) if row.trigger.paused => {
                "Enter open · r run · p resume · d delete · Esc close"
            }
            Some(_) => "Enter open · r run · p pause · d delete · Esc close",
        }
        .into()
    }

    fn body_lines(&self, width: usize, _now: Instant) -> Vec<Line<'static>> {
        self.lines(width).0
    }

    fn pinned_lines(&self, width: usize) -> Vec<Line<'static>> {
        if let Some(name) = &self.confirming {
            let name = truncate_one_line(name, width.saturating_sub(9));
            return vec![
                Line::default(),
                Line::styled(format!(" Delete {name}?"), Theme::text()),
            ];
        }
        self.notice.as_ref().map_or_else(Vec::new, |notice| {
            indented_wrapped_lines(notice, 1, width, Theme::warning())
        })
    }

    fn cursor_rows(&self, width: usize) -> Option<Range<usize>> {
        self.lines(width).1
    }

    fn handle_key(&mut self, key: KeyEvent) -> PanelKeyOutcome {
        self.notice = None;
        match self.confirming {
            Some(_) => self.confirm_key(key),
            None => self.browse_key(key),
        }
    }

    fn close(self: Box<Self>, app: &mut App) {
        app.sessions_view_opens = self.open.map(ChildTarget::Session);
    }
}

impl App {
    /// Opens `/triggers`.
    pub(super) fn execute_triggers_command(&mut self) -> anyhow::Result<()> {
        let session = &self.info.session.daemon;
        // One that was stopped stays so, though the view asks on and on.
        let daemon = Arc::new(Daemon::for_frontend_if_running());
        let mut view = TriggersView::new(daemon, session.id().map(SessionId::new));
        view.poll();
        self.input_ui
            .set_composer(ComposerMode::Panel(PanelOverlay::Triggers(Box::new(view))));
        self.set_status_quiet("triggers");
        Ok(())
    }

    pub(super) fn triggers_view_open(&self) -> bool {
        matches!(
            self.input_ui.composer(),
            ComposerMode::Panel(PanelOverlay::Triggers(_))
        )
    }

    /// Brings an open `/triggers` up to date, its selection in view.
    /// Returns whether it changed.
    pub(super) fn refresh_triggers_view(&mut self, terminal: &DefaultTerminal) -> bool {
        let ComposerMode::Panel(PanelOverlay::Triggers(view)) = self.input_ui.composer_mut() else {
            return false;
        };
        let changed = view.poll();
        if let (true, Some(area)) = (changed, terminal_area(terminal)) {
            reveal_panel_cursor(view.as_mut(), area);
        }
        changed
    }
}
