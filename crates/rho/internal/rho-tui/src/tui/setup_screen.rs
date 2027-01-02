//! Full-screen setup shown on a first launch.
//!
//! A first launch has nothing to read and nothing to say, so the session
//! chrome is noise: history is empty, the statusline names a model the user
//! never chose, and the hints describe a composer they cannot use yet. The
//! setup screen replaces all of it with two steps, sign in and choose a model,
//! and hands off to the normal session once they are done.
//!
//! The steps drive the existing pickers rather than a parallel UI. Login and
//! model selection keep their own flows; this module owns only where the user
//! is in the sequence and how the screen is laid out.

mod recovery;
pub(super) use recovery::provider_name;
use rho_protocol::{ModelListKind, ModelListRefresh, ModelRefreshOutcome};
use rho_providers::model::catalog::LoginTarget;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::{
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::{Clear, Paragraph},
    Frame,
};

use super::{
    first_run::SetupEntry,
    host_view::View,
    render::{truncate_one_line, wrap_text_lines},
    status_overlay::should_toast,
    theme::Theme,
    view_composer::ComposerFrame,
    App, ComposerMode,
};

/// Widest content column the screen uses. Wider terminals centre this rather
/// than stretching the copy across the full width.
const CONTENT_WIDTH: u16 = 88;

/// Rows of empty space above the welcome block, on a roomy screen.
const TOP_PADDING: u16 = 2;

/// Rows from which the screen has its padding and welcome. They take 4, so
/// below this the picker would have fewer rows than on a 24-row terminal
/// without them.
const ROOMY_ROWS: u16 = 28;

/// What Esc does on a step's own picker, for its footer.
pub(super) const SETUP_ESCAPE_VERB: &str = "skip setup";

/// The setup screen: its step, and what the last sign-in had to say. The
/// transcript, where a session says it, is not on screen.
pub(super) struct SetupScreen {
    step: SetupStep,
    notice: Option<SetupNotice>,
    initial_model: Option<rho_protocol::ModelRef>,
    login: Option<Box<LoginTarget>>,
    progress: LoginProgress,
    /// Esc cancels a login, not the store edit the next login needs to see.
    pub(super) store_needs_read: bool,
}

/// Keep an unresolved sign-in through Back, until another login replaces it.
#[derive(Default)]
struct LoginProgress {
    unchecked: Option<String>,
    refresh: Option<ModelListRefresh>,
    recovery: Option<super::daemon_login::LoginModel>,
}

impl SetupScreen {
    pub(super) fn at(step: SetupStep) -> Self {
        Self {
            step,
            notice: None,
            initial_model: None,
            login: None,
            progress: LoginProgress::default(),
            store_needs_read: false,
        }
    }

    pub(super) fn record_login(&mut self, unchecked: Option<&LoginTarget>) {
        self.progress = LoginProgress {
            unchecked: unchecked
                .map(|target| format!("Saved key for {}, not checked.", provider_name(target))),
            refresh: None,
            recovery: None,
        };
    }

    pub(super) fn step(&self) -> SetupStep {
        self.step
    }

    /// Drops the notice once the person moves on from it: with Enter or
    /// Esc, the keys that leave the picker or form it was shown over.
    pub(super) fn observe(&mut self, event: &Event) {
        if self.login.is_some() && matches!(event, Event::Key(_) | Event::Paste(_)) {
            self.notice = None;
        }
        if let Event::Key(KeyEvent {
            code: KeyCode::Enter | KeyCode::Esc,
            kind: KeyEventKind::Press,
            ..
        }) = event
        {
            self.notice = None;
        }
    }
}

struct SetupNotice {
    tone: NoticeTone,
    text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NoticeTone {
    Info,
    Error,
}

impl NoticeTone {
    fn style(self) -> Style {
        match self {
            Self::Info => Theme::text(),
            Self::Error => Theme::error(),
        }
    }
}

/// Where the user is in the first-launch sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SetupStep {
    /// Choosing a provider and finishing its login.
    SignIn,
    /// Choosing the model the session starts with.
    ChooseModel,
}

impl SetupStep {
    fn index(self) -> usize {
        match self {
            Self::SignIn => 0,
            Self::ChooseModel => 1,
        }
    }
}

/// One row of the step list, and how far the user has got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StepState {
    Done,
    Current,
    Pending,
}

impl StepState {
    fn marker(self) -> &'static str {
        match self {
            Self::Done => "✓",
            Self::Current => "▸",
            Self::Pending => " ",
        }
    }

    fn style(self) -> Style {
        match self {
            Self::Done => Theme::success(),
            Self::Current => Theme::accent(),
            Self::Pending => Theme::dim(),
        }
    }
}

const STEP_LABELS: [&str; 2] = ["Sign in to a provider", "Choose a model"];

impl App {
    pub(super) fn setup_step(&self) -> Option<SetupStep> {
        self.window.focused().setup_step()
    }

    fn enter_setup(&mut self, step: SetupStep) {
        let mut screen = SetupScreen::at(step);
        screen.initial_model = self
            .daemon_options
            .as_ref()
            .map(|o| o.model.current.clone());
        self.window.show(View::Setup(screen));
    }

    pub(super) fn login_refreshes(&mut self, lists: &[ModelListRefresh]) {
        let View::Setup(screen) = self.window.focused_mut() else {
            self.show_model_list_refreshes(lists);
            return;
        };
        // A retry without a chat response cannot confirm the old list was
        // empty. Keep only a real failure to explain the problem on Skip.
        let previous = screen.progress.refresh.take();
        screen.progress.refresh = lists
            .iter()
            .find(|list| list.list == ModelListKind::Chat)
            .cloned()
            .or_else(|| {
                previous.filter(|list| matches!(list.outcome, ModelRefreshOutcome::Failed { .. }))
            });
        for list in lists.iter().filter(|list| list.list != ModelListKind::Chat) {
            self.show_model_list_refreshes(std::slice::from_ref(list));
        }
    }

    fn leave_setup(&mut self) {
        if matches!(self.window.focused(), View::Setup(_)) {
            self.cancel_setup_retry();
            self.window.close_whole();
        }
    }

    /// Open the setup screen at the step this launch asked for.
    ///
    /// [`SetupEntry::NoLaunchModel`] opens it only over a session that needs
    /// it: over one that runs on its own model, setup would hide the
    /// conversation and any question it asks. While `--resume`'s list is
    /// yet to open, which session that is isn't known.
    ///
    /// [`SetupEntry::Auto`] picks the first step that can do anything: models
    /// come from the credentials available to the session, stored or from the
    /// environment, so a launch with none to offer starts at sign-in, and one
    /// that can already list models skips a login that is done. The named
    /// entries override that so either step can be opened on demand.
    pub(super) fn start_setup_screen(&mut self, terminal: &mut super::DefaultTerminal) {
        let Some(entry) = self.info.services.first_run else {
            return;
        };
        let step = match entry {
            SetupEntry::NoLaunchModel
                if self.info.session.open_sessions_at_start
                    || self.daemon_session_names_model() =>
            {
                return
            }
            SetupEntry::SignIn => SetupStep::SignIn,
            SetupEntry::ChooseModel => SetupStep::ChooseModel,
            SetupEntry::NoLaunchModel | SetupEntry::Auto => {
                if self.daemon_setup_can_choose_model() {
                    SetupStep::ChooseModel
                } else {
                    SetupStep::SignIn
                }
            }
        };
        self.enter_setup(step);
        match step {
            SetupStep::SignIn => self.open_setup_step(step),
            SetupStep::ChooseModel => self.open_setup_model_picker(terminal),
        }
    }

    /// Opens `step`'s picker.
    pub(super) fn open_setup_step(&mut self, step: SetupStep) {
        match step {
            SetupStep::SignIn => {
                self.open_login_picker(super::provider_picker::LoginPurpose::RhoModels)
            }
            SetupStep::ChooseModel => self.show_setup_model_picker(),
        }
    }

    /// Says `text` on the setup screen, if it is open.
    pub(super) fn note_in_setup(&mut self, tone: NoticeTone, text: impl Into<String>) {
        if let View::Setup(screen) = self.window.focused_mut() {
            screen.notice = Some(SetupNotice {
                tone,
                text: text.into(),
            });
        }
    }

    /// Closes a login method picker whose choice ended with something to
    /// say, so that setup goes back to its provider list. Such a picker
    /// stays open while its choice runs, and the Enter that made the choice
    /// cleared any earlier notice.
    pub(super) fn close_ended_setup_choice(&mut self) {
        let View::Setup(SetupScreen {
            notice: Some(_), ..
        }) = self.window.focused()
        else {
            return;
        };
        if matches!(self.input_ui.composer(), ComposerMode::Picker(_)) {
            self.input_ui.set_composer(ComposerMode::Input);
        }
    }

    /// Brings the step's picker back when a sign-in ended without opening
    /// anything: setup has no use for the plain composer, which would take
    /// no key there. Runs on every loop pass, so no way a sign-in ends has
    /// to remember to. Returns whether anything changed.
    pub(super) fn keep_setup_usable(&mut self) -> bool {
        let View::Setup(screen) = self.window.focused() else {
            return false;
        };
        if !matches!(self.input_ui.composer(), ComposerMode::Input) {
            return false;
        }
        if screen.login.is_some() {
            self.show_model_recovery();
            return true;
        }
        let (step, silent) = (screen.step, screen.notice.is_none());
        if self.show_hidden_daemon_login() {
            return true;
        }
        if silent && should_toast(self.status()) {
            let status = self.status().to_owned();
            self.note_in_setup(NoticeTone::Info, status);
        }
        self.open_setup_step(step);
        true
    }

    /// Move from sign-in to the model step once a login succeeds.
    pub(super) fn advance_setup_screen_after_login(
        &mut self,
        terminal: &mut super::DefaultTerminal,
    ) {
        // A login from the model step or from a normal session changes
        // credentials, not which step the user is on.
        if let View::Setup(
            screen @ SetupScreen {
                step: SetupStep::SignIn,
                ..
            },
        ) = self.window.focused_mut()
        {
            // The notice stays: it says when a key was saved unchecked.
            screen.step = SetupStep::ChooseModel;
            self.open_setup_model_picker(terminal);
        }
    }

    /// Close the screen once a model is live. The session takes over from here.
    ///
    /// The status is left as the caller set it, so a config-save failure during
    /// the model switch still reaches the user.
    pub(super) fn finish_setup_screen(&mut self) {
        match self.setup_step() {
            Some(SetupStep::ChooseModel) => self.leave_setup(),
            Some(SetupStep::SignIn) | None => {}
        }
    }

    /// Leave setup when the user backs out of its picker.
    ///
    /// Called from the one place a picker collapses to the plain composer, so
    /// Esc always leads somewhere instead of stranding an empty screen. Every
    /// step exits the same way, so this needs no per-step handling.
    ///
    /// Distinct from [`Self::restore_after_cancelled_login`]: Esc on the
    /// picker leaves setup, Esc on a pending login stays here and reopens
    /// this step's picker.
    pub(super) fn dismiss_setup_screen(&mut self) {
        let View::Setup(screen) = self.window.focused_mut() else {
            return;
        };
        let progress = std::mem::take(&mut screen.progress);
        let unchanged =
            screen.initial_model.as_ref() == self.daemon_options.as_ref().map(|o| &o.model.current);
        self.leave_setup();
        let missing = !self.daemon_session_names_model();
        if let Some(note) = progress.unchecked.filter(|_| missing || unchanged) {
            self.insert_entry(&super::Entry::Notice(note));
        }
        if missing {
            self.show_model_list_refreshes(progress.refresh.as_slice());
        }
    }

    /// Reopen the current setup step after a login overlay is cancelled.
    ///
    /// Escaping a pending login, API-key prompt, or custom-host step is not
    /// the same as escaping the picker: the picker Esc path calls
    /// [`Self::dismiss_setup_screen`] and leaves setup entirely. This path
    /// keeps `exclusive` as Setup and restores that step's picker. A normal
    /// `/login` (no setup step) still returns to the plain composer.
    pub(super) fn restore_after_cancelled_login(&mut self) {
        match self.setup_step() {
            Some(step) => {
                self.note_in_setup(NoticeTone::Info, "login cancelled");
                self.open_setup_step(step);
            }
            None => {
                self.input_ui.set_composer(ComposerMode::Input);
                // A daemon's login is cancelled once the daemon says so
                // (see `daemon_login.rs`); a new one is refused until then.
                self.set_status(if self.daemon_login_cancelling() {
                    "cancelling login"
                } else {
                    "login cancelled"
                });
            }
        }
    }

    /// The model picker for this session, or `None` when the available
    /// credentials offer no models to choose between.
    fn setup_model_picker(&mut self) -> Option<super::UiPicker> {
        self.refresh_available_auths();
        // A session not opened yet lists the models of a login's
        // credentials once its options show; show them now, so the step
        // after a login does not offer the list from before it.
        if let Some(options) = self.info.session.daemon.draft_options() {
            self.show_daemon_options(options);
        }
        let picker = self.conversation_model_picker();
        (!picker.items.is_empty()).then_some(picker)
    }

    /// Open the model picker without the `/model` command's loading redraw,
    /// which would paint session chrome over the setup screen.
    fn open_setup_model_picker(&mut self, terminal: &mut super::DefaultTerminal) {
        self.show_setup_model_picker();
        let _ = self.paint(terminal);
    }

    pub(super) fn retry_setup_login(&mut self, notice: impl Into<String>) {
        self.enter_setup(SetupStep::SignIn);
        self.open_setup_step(SetupStep::SignIn);
        self.note_in_setup(NoticeTone::Error, notice);
    }

    pub(super) fn show_setup_model_picker(&mut self) {
        let Some(picker) = self.setup_model_picker() else {
            self.retry_setup_login("Couldn't load the list of models.");
            return;
        };
        self.input_ui.set_composer(ComposerMode::Picker(picker));
        self.set_status("select model");
    }

    pub(super) fn draw_setup_screen(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let now = std::time::Instant::now();
        let Some(SetupLayout {
            column,
            header,
            body: origin,
        }) = self.setup_layout(area)
        else {
            return;
        };
        frame.render_widget(Clear, area);
        frame.render_widget(Paragraph::new("").style(Theme::surface()), area);
        if column.height == 0 {
            return;
        }

        let mut body = self.setup_body_frame(origin.width as usize, origin.height);
        self.retain_composer_window(&mut body, 0..usize::from(origin.height));
        let cursor = match self.input_ui.composer() {
            ComposerMode::Picker(_)
            | ComposerMode::ProxyMonitor(_)
            | ComposerMode::SecretAsk(_)
            | ComposerMode::TextInput(_) => Some(body.cursor),
            ComposerMode::InlineChoice(modal) if modal.edits_text() => Some(body.cursor),
            ComposerMode::Input
            | ComposerMode::InteractivePending(_)
            | ComposerMode::InlineChoice(_)
            | ComposerMode::Questionnaire(_)
            | ComposerMode::Approval(_)
            | ComposerMode::Side => None,
        }
        .filter(|cursor| cursor.x < origin.width && cursor.y < origin.height);

        frame.render_widget(Paragraph::new(header).style(Theme::surface()), column);
        frame.render_widget(Paragraph::new(body.lines).style(Theme::surface()), origin);
        self.input_ui
            .record_pointer_map(super::pointer_map::PointerMap::Setup {
                body: origin,
                copy: body.copy_hit.map(Into::into),
            });
        // Setup draws only what has the keyboard, never a request beside it.
        if self.input_ui.composer().is_request() {
            self.input_ui.mark_request_drawn(now);
        }
        if let Some(cursor) = cursor {
            frame.set_cursor_position(ratatui::layout::Position {
                x: origin.x.saturating_add(cursor.x),
                y: origin.y.saturating_add(cursor.y),
            });
        }
    }

    /// The active composer, or a progress line while a login is in flight.
    fn setup_body_frame(&mut self, width: usize, height: u16) -> ComposerFrame {
        match self.input_ui.composer() {
            // While a sign-in is checked the composer is briefly plain. Report
            // what the session is doing instead of the "type a message" prompt.
            ComposerMode::Input => ComposerFrame::new(
                vec![Line::from(Span::styled(
                    truncate_one_line(self.status(), width),
                    Theme::dim(),
                ))],
                ratatui::layout::Position::default(),
            ),
            _ => self.composer_frame(width, height as usize),
        }
    }

    /// Where the setup screen paints its parts in `area`, if it is open.
    pub(super) fn setup_layout(&self, area: Rect) -> Option<SetupLayout> {
        let View::Setup(screen) = self.window.focused() else {
            return None;
        };
        let roomy = area.height >= ROOMY_ROWS;
        let column = content_column(area, if roomy { TOP_PADDING } else { 0 });
        let width = column.width as usize;
        let mut header = title_lines(roomy, width);
        if let (Some(target), ComposerMode::Picker(_)) = (&screen.login, self.input_ui.composer()) {
            if !roomy {
                header.clear();
            }
            let provider = provider_name(target);
            header.extend(wrap_text_lines(
                &format!("▸ Choose a model from {provider}"),
                width,
                Theme::accent(),
            ));
        } else {
            let mut steps = step_lines(screen.step, width);
            if let (Some(_), Some(unchecked)) = (&screen.login, &screen.progress.unchecked) {
                steps.splice(..1, wrap_text_lines(unchecked, width, Theme::text()));
            }
            header.extend(steps);
        }
        header.push(Line::raw(""));
        if let Some(notice) = &screen.notice {
            header.extend(notice_lines(notice, width, usize::from(column.height / 3)));
            header.push(Line::raw(""));
        }
        let body_row = header.len() as u16;
        Some(SetupLayout {
            column,
            header,
            body: Rect {
                y: column.y.saturating_add(body_row),
                height: column.height.saturating_sub(body_row),
                ..column
            },
        })
    }
}

/// The setup screen's parts: the header at the top of `column`, and the
/// composer in `body` below it.
pub(super) struct SetupLayout {
    column: Rect,
    header: Vec<Line<'static>>,
    pub(super) body: Rect,
}

/// Centre the content column so wide terminals do not stretch the copy.
fn content_column(area: Rect, top_padding: u16) -> Rect {
    let width = area.width.min(CONTENT_WIDTH);
    Rect {
        x: area.x.saturating_add(area.width.saturating_sub(width) / 2),
        y: area.y.saturating_add(top_padding),
        width,
        height: area.height.saturating_sub(top_padding),
    }
}

fn title_lines(roomy: bool, width: usize) -> Vec<Line<'static>> {
    let mut lines = vec![
        Line::from(vec![
            Span::styled("rho", Theme::brand()),
            Span::styled("  v", Theme::dim()),
            Span::styled(super::smoke_injection::display_version(), Theme::success()),
        ]),
        Line::raw(""),
    ];
    if roomy {
        lines.push(Line::from(Span::styled(
            truncate_one_line("Welcome. Two steps and you are ready to work.", width),
            Theme::text_strong(),
        )));
        lines.push(Line::raw(""));
    }
    lines
}

/// `notice` in at most `max_rows` rows, so that a long one leaves room for
/// the picker; an ellipsis marks the cut.
fn notice_lines(notice: &SetupNotice, width: usize, max_rows: usize) -> Vec<Line<'static>> {
    let mut lines = wrap_text_lines(&notice.text, width, notice.tone.style());
    if lines.len() > max_rows.max(1) {
        lines.truncate(max_rows.saturating_sub(1));
        lines.push(Line::from(Span::styled("…", notice.tone.style())));
    }
    lines
}

fn step_lines(step: SetupStep, width: usize) -> Vec<Line<'static>> {
    STEP_LABELS
        .iter()
        .enumerate()
        .map(|(index, label)| {
            let state = match index.cmp(&step.index()) {
                std::cmp::Ordering::Less => StepState::Done,
                std::cmp::Ordering::Equal => StepState::Current,
                std::cmp::Ordering::Greater => StepState::Pending,
            };
            Line::from(Span::styled(
                truncate_one_line(&format!("{} {label}", state.marker()), width),
                state.style(),
            ))
        })
        .collect()
}

#[cfg(test)]
#[path = "setup_screen_tests.rs"]
mod tests;
