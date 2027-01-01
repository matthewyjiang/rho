//! Rho's views and their default placement. The window itself knows none of them.

use std::time::Instant;

use crossterm::event::Event;
use ratatui::{layout::Rect, Frame};

use super::{
    attachment::AttachmentApp,
    conversation::Focus,
    process_peek::ProcessPeekView,
    setup_screen::{SetupScreen, SetupStep},
    window::{Area, Window},
    App, ComposerMode, PanelOverlay,
};

/// The session still keeps its transcript in `App` until it becomes a conversation view.
pub(super) enum View {
    Session,
    Right(super::right_dock::Dock),
    Sessions(Box<super::sessions_view::SessionsView>),
    Panel(Box<PanelOverlay>),
    Setup(SetupScreen),
    Attach {
        view: Box<AttachmentApp>,
        parent_turn_armed: bool,
    },
    Peek {
        view: Box<ProcessPeekView>,
    },
}

impl Window<View> {
    pub(super) fn show(&mut self, view: View) {
        let area = match view {
            View::Session => Area::Main,
            View::Right(_) => Area::Right,
            View::Sessions(_) => Area::Left,
            View::Panel(_) => Area::Popup,
            View::Setup(_) | View::Attach { .. } | View::Peek { .. } => Area::Whole,
        };
        self.open(area, view);
    }

    pub(super) fn sessions_mut(&mut self) -> Option<&mut super::sessions_view::SessionsView> {
        let View::Sessions(view) = self.left.as_mut()? else {
            return None;
        };
        Some(view)
    }

    pub(super) fn panel(&self) -> Option<&PanelOverlay> {
        match self.popup()? {
            View::Panel(panel) => Some(panel),
            View::Right(_)
            | View::Sessions(_)
            | View::Session
            | View::Setup(_)
            | View::Attach { .. }
            | View::Peek { .. } => None,
        }
    }

    pub(super) fn panel_mut(&mut self) -> Option<&mut PanelOverlay> {
        match self.popup_mut()? {
            View::Panel(panel) => Some(panel),
            View::Right(_)
            | View::Sessions(_)
            | View::Session
            | View::Setup(_)
            | View::Attach { .. }
            | View::Peek { .. } => None,
        }
    }

    /// A focused list replaces the chat only when the two cannot fit together.
    pub(super) fn shows_session(&self, area: Rect) -> bool {
        super::screen_layout::terminal_meets_minimum(area)
            && match self.focused() {
                View::Right(_) | View::Sessions(_) => !self.columns(area).covers_main(),
                View::Session | View::Panel(_) => true,
                View::Setup(_) | View::Attach { .. } | View::Peek { .. } => false,
            }
    }
}

impl View {
    pub(super) fn setup_step(&self) -> Option<SetupStep> {
        match self {
            Self::Setup(screen) => Some(screen.step()),
            Self::Right(_)
            | Self::Sessions(_)
            | Self::Session
            | Self::Panel(_)
            | Self::Attach { .. }
            | Self::Peek { .. } => None,
        }
    }

    /// Attach reads the journal; peek follows live process output. Both need
    /// the 100ms tick so the exclusive screen keeps moving.
    pub(super) fn wants_fast_ticks(&self) -> bool {
        matches!(self, Self::Attach { .. } | Self::Peek { .. })
    }

    pub(super) fn parent_turn_armed(&self) -> Option<bool> {
        match self {
            Self::Attach {
                parent_turn_armed, ..
            } => Some(*parent_turn_armed),
            Self::Right(_)
            | Self::Sessions(_)
            | Self::Session
            | Self::Panel(_)
            | Self::Setup(_)
            | Self::Peek { .. } => None,
        }
    }

    pub(super) fn attach_view(&self) -> Option<&AttachmentApp> {
        match self {
            Self::Attach { view, .. } => Some(view),
            Self::Right(_)
            | Self::Sessions(_)
            | Self::Session
            | Self::Panel(_)
            | Self::Setup(_)
            | Self::Peek { .. } => None,
        }
    }

    pub(super) fn attach_view_mut(&mut self) -> Option<&mut AttachmentApp> {
        match self {
            Self::Attach { view, .. } => Some(view),
            Self::Right(_)
            | Self::Sessions(_)
            | Self::Session
            | Self::Panel(_)
            | Self::Setup(_)
            | Self::Peek { .. } => None,
        }
    }

    pub(super) fn peek_view(&self) -> Option<&ProcessPeekView> {
        match self {
            Self::Peek { view } => Some(view),
            Self::Right(_)
            | Self::Sessions(_)
            | Self::Session
            | Self::Panel(_)
            | Self::Setup(_)
            | Self::Attach { .. } => None,
        }
    }

    pub(super) fn peek_view_mut(&mut self) -> Option<&mut ProcessPeekView> {
        match self {
            Self::Peek { view } => Some(view),
            Self::Right(_)
            | Self::Sessions(_)
            | Self::Session
            | Self::Panel(_)
            | Self::Setup(_)
            | Self::Attach { .. } => None,
        }
    }
}

impl App {
    pub(super) fn focus_conversation(&mut self, focus: Focus) {
        self.input_ui.reset_paint();
        self.chat.focus = focus;
    }

    pub(super) fn message_focused(&self) -> bool {
        self.chat.focus.on_composer()
            && matches!(self.window.focused(), View::Session)
            && matches!(self.input_ui.composer(), ComposerMode::Input)
    }

    pub(super) fn request_band_visible(&self) -> bool {
        self.window.panel().is_none() && !self.chat.focus.searching()
    }

    /// Only a message or a selected card can keep the keyboard while a
    /// turn starts or a request waits above it.
    pub(super) fn lets_request_wait(&self) -> bool {
        self.request_band_visible() && matches!(self.input_ui.composer(), ComposerMode::Input)
    }

    /// Shared by idle and running input. Full-window screens have already
    /// taken their events, and Ctrl+C may still pass through a popup.
    pub(super) async fn handle_window_key(
        &mut self,
        key: crossterm::event::KeyEvent,
        terminal: &mut super::DefaultTerminal,
    ) -> bool {
        if !self.handle_sessions_key(key)
            && !self.handle_right_key(key)
            && !self.handle_paste_burst_key(key)
            && !self.handle_panel_overlay_key(key, terminal)
        {
            return false;
        }
        if self.sessions_view_opens.is_some() {
            Box::pin(self.open_from_sessions_view(terminal)).await;
        }
        true
    }

    pub(super) fn open_panel(&mut self, panel: PanelOverlay) {
        self.input_ui.set_composer(ComposerMode::Input);
        self.window.show(View::Panel(Box::new(panel)));
    }

    pub(super) fn take_panel(&mut self) -> Option<PanelOverlay> {
        let panel = match self.window.take_popup()? {
            View::Panel(panel) => panel,
            View::Right(_)
            | View::Sessions(_)
            | View::Session
            | View::Setup(_)
            | View::Attach { .. }
            | View::Peek { .. } => {
                unreachable!("only panels open as popups")
            }
        };
        self.input_ui.clear_pointer_map();
        Some(*panel)
    }

    pub(super) fn draw_exclusive_screen(&mut self, frame: &mut Frame<'_>) -> bool {
        match self.window.focused() {
            View::Setup(_) => {
                let area = frame.area();
                self.draw_setup_screen(frame, area);
                true
            }
            View::Attach { .. } => self.draw_attach_screen(frame),
            View::Peek { .. } => self.draw_peek_screen(frame),
            View::Right(_) | View::Sessions(_) | View::Session | View::Panel(_) => false,
        }
    }

    /// Consume a terminal event when the occupant owns the keyboard.
    ///
    /// Setup is exclusive paint only, so its events are returned for the
    /// composer. Attach and peek consume every event and report whether it was
    /// a resize.
    pub(super) fn take_exclusive_event(&mut self, event: Event) -> Result<bool, Event> {
        if self.cancel_history_action(&event) {
            return Ok(false);
        }
        match self.window.focused_mut() {
            View::Attach { .. } => Ok(self.route_attach_event(event)),
            View::Peek { .. } => Ok(self.route_peek_event(event)),
            View::Setup(screen) => {
                screen.observe(&event);
                Err(event)
            }
            View::Right(_) | View::Sessions(_) | View::Session | View::Panel(_) => Err(event),
        }
    }

    /// Ctrl+C closed `view`. That is the first of the two presses that quit
    /// only when the message box has the keyboard now: an open prompt has
    /// its own use for Ctrl+C, as a form that the second one dismisses.
    pub(super) fn left_view_by_ctrl_c(&mut self, view: &str) {
        if self.message_focused() {
            self.notify_status(format!("left {view}; press Ctrl+C again to quit"));
            self.ctrl_c_streak = 1;
        } else {
            self.notify_status(format!("left {view}"));
            self.ctrl_c_streak = 0;
        }
    }

    pub(super) fn exclusive_should_redraw(&self, now: Instant) -> bool {
        match self.window.focused() {
            View::Attach { view, .. } => view.should_redraw(now),
            View::Peek { view } => view.should_redraw(now),
            View::Right(_)
            | View::Sessions(_)
            | View::Session
            | View::Panel(_)
            | View::Setup(_) => false,
        }
    }

    pub(super) fn refresh_exclusive_screen(&mut self) -> anyhow::Result<bool> {
        match self.window.focused_mut() {
            View::Attach { view, .. } => {
                let changed = view.refresh()?;
                Ok(changed || view.should_redraw(Instant::now()))
            }
            View::Peek { view } => Ok(view.refresh() || view.should_redraw(Instant::now())),
            View::Right(_)
            | View::Sessions(_)
            | View::Session
            | View::Panel(_)
            | View::Setup(_) => Ok(false),
        }
    }
}
