//! Dispatch for single-pane panel overlays ([`PanelOverlay`]).
//!
//! Each overlay implements [`PanelBody`]: it owns its content and feature
//! keys. This module owns everything shared, through one generic path: frame
//! building, scroll clamping, pointer input, the copy key, and the
//! close/scroll key table. Adding a panel means one [`PanelOverlay`] variant
//! and one arm in [`PanelOverlay::body`] / [`PanelOverlay::body_mut`] /
//! [`PanelOverlay::into_body`].

use std::time::Instant;

use crossterm::event::{KeyEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};

use crate::tui::DefaultTerminal;

use super::{
    app_state::PointerAction,
    overlay_panel::{
        classify_panel_key, is_copy_key, panel_frame, reveal_panel_cursor, scroll_panel,
        terminal_area, OverlayPanelFrame, PanelBody, PanelKey, PanelKeyOutcome, PanelMouseOutcome,
        PanelScrollTarget,
    },
    panel_pointer::{PanelPointer, PanelPointerEffect, PanelPointerEvent},
    sessions_view::Leftovers,
    App, ComposerMode, PanelOverlay,
};

impl PanelOverlay {
    fn body(&self) -> &dyn PanelBody {
        match self {
            Self::Limits(overlay) => overlay,
            Self::Doctor(overlay) => overlay,
            Self::Hooks(overlay) => overlay,
            Self::TextView(overlay) => overlay.as_ref(),
            Self::Info(overlay) => overlay.as_ref(),
            Self::Context(overlay) => overlay.as_ref(),
            Self::Spend(overlay) => overlay.as_ref(),
            Self::Todo(overlay) => overlay,
            Self::Background(overlay) => overlay.as_ref(),
            Self::Sessions(overlay) => overlay.as_ref(),
            Self::Triggers(overlay) => overlay.as_ref(),
            Self::PullRequest(overlay) => overlay.as_ref(),
        }
    }

    fn body_mut(&mut self) -> &mut dyn PanelBody {
        match self {
            Self::Limits(overlay) => overlay,
            Self::Doctor(overlay) => overlay,
            Self::Hooks(overlay) => overlay,
            Self::TextView(overlay) => overlay.as_mut(),
            Self::Info(overlay) => overlay.as_mut(),
            Self::Context(overlay) => overlay.as_mut(),
            Self::Spend(overlay) => overlay.as_mut(),
            Self::Todo(overlay) => overlay,
            Self::Background(overlay) => overlay.as_mut(),
            Self::Sessions(overlay) => overlay.as_mut(),
            Self::Triggers(overlay) => overlay.as_mut(),
            Self::PullRequest(overlay) => overlay.as_mut(),
        }
    }

    /// Owned body, so [`PanelBody::close`] can move state out of the panel.
    fn into_body(self) -> Box<dyn PanelBody> {
        match self {
            Self::Limits(overlay) => Box::new(overlay),
            Self::Doctor(overlay) => Box::new(overlay),
            Self::Hooks(overlay) => Box::new(overlay),
            Self::TextView(overlay) => overlay,
            Self::Info(overlay) => overlay,
            Self::Context(overlay) => overlay,
            Self::Spend(overlay) => overlay,
            Self::Todo(overlay) => Box::new(overlay),
            Self::Background(overlay) => overlay,
            Self::Sessions(overlay) => overlay,
            Self::Triggers(overlay) => overlay,
            Self::PullRequest(overlay) => overlay,
        }
    }

    /// Pointer state of the open panel, for painting hover and selection.
    pub(super) fn pointer(&self) -> PanelPointer {
        self.body().state().pointer
    }
}

/// Lets the open view take what its own background work has to say. Both
/// event loops wait on it beside the terminal, and closing the view drops
/// what it still waits for, but `leftovers`.
pub(super) async fn advance(composer: &mut ComposerMode, leftovers: &mut Leftovers) {
    let view = async {
        match composer {
            ComposerMode::Panel(PanelOverlay::Sessions(view)) => view.update().await,
            composer => super::proxy_monitor::advance(composer).await,
        }
    };
    tokio::select! {
        () = view => {}
        () = leftovers.arrive() => {}
    }
}

impl App {
    fn panel_overlay(&self) -> Option<&PanelOverlay> {
        match self.input_ui.composer() {
            ComposerMode::Panel(panel) => Some(panel),
            _ => None,
        }
    }

    fn panel_overlay_mut(&mut self) -> Option<&mut PanelOverlay> {
        match self.input_ui.composer_mut() {
            ComposerMode::Panel(panel) => Some(panel),
            _ => None,
        }
    }

    /// Routes a key to the open panel: its feature keys first, then copy,
    /// then the shared close/scroll table. `false` when no panel is open or
    /// the panel passes the key through (Ctrl+C).
    pub(super) fn handle_panel_overlay_key(
        &mut self,
        key: KeyEvent,
        terminal: &DefaultTerminal,
    ) -> bool {
        let Some(panel) = self.panel_overlay_mut() else {
            return false;
        };
        match panel.body_mut().handle_key(key) {
            PanelKeyOutcome::Handled => {
                if let Some(area) = terminal_area(terminal) {
                    reveal_panel_cursor(panel.body_mut(), area);
                }
                self.act_on_background_view(terminal);
                self.act_on_hooks_overlay();
                // Before anything may take the panel's place, with what the
                // key confirmed.
                self.refresh_pull_request_view();
                return true;
            }
            PanelKeyOutcome::Close => {
                self.close_panel_overlay();
                return true;
            }
            PanelKeyOutcome::Unhandled => {}
        }
        if is_copy_key(key) {
            self.copy_panel_overlay(Instant::now());
            return true;
        }
        match classify_panel_key(key) {
            PanelKey::Close => {
                self.close_panel_overlay();
                true
            }
            PanelKey::Scroll(target) => {
                if let Some(area) = terminal_area(terminal) {
                    self.scroll_panel_overlay(area, target);
                }
                true
            }
            PanelKey::Passthrough => false,
            PanelKey::Swallow => true,
        }
    }

    /// Copies the open panel's report, when it has one, as plain text.
    pub(super) fn copy_panel_overlay(&mut self, now: Instant) {
        if let Some(text) = self
            .panel_overlay()
            .and_then(|panel| panel.body().copy_text())
        {
            self.copy_text(&text, now);
        }
    }

    /// Closes the open panel and runs its close policy. No-op without one.
    pub(super) fn close_panel_overlay(&mut self) {
        match self.input_ui.take_composer() {
            ComposerMode::Panel(panel) => panel.into_body().close(self),
            other => self.input_ui.set_composer(other),
        }
    }

    /// Re-clamps the open panel's scroll after a resize.
    pub(super) fn clamp_panel_overlay_scroll(&mut self, terminal: &DefaultTerminal) {
        if let Some(area) = terminal_area(terminal) {
            self.scroll_panel_overlay(area, PanelScrollTarget::Delta(0));
        }
    }

    /// The open panel's frame at `area`, or `None` when no panel is open.
    pub(super) fn panel_overlay_frame(
        &self,
        area: Rect,
        now: Instant,
    ) -> Option<OverlayPanelFrame> {
        Some(panel_frame(self.panel_overlay()?.body(), area, now))
    }

    /// Pointer input while a panel is open: wheel and scrollbar drag scroll
    /// the body, a drag selects and copies text, and copy targets copy on
    /// press. The panel owns every event so controls hidden behind it stay
    /// inert. Motion needs no work here: paint resolves hover from the app's
    /// last pointer cell.
    pub(super) fn handle_panel_overlay_mouse(
        &mut self,
        kind: MouseEventKind,
        screen: Rect,
        column: u16,
        row: u16,
        now: Instant,
    ) {
        self.clear_selections();
        self.clear_hovered_copy_buttons();
        self.clear_rail_pointer_state();
        self.history.set_scrollbar_drag(None);
        let outcome = self.panel_overlay_mut().map(|panel| {
            panel
                .body_mut()
                .handle_mouse(kind, Position::new(column, row), screen, now)
        });
        match outcome {
            Some(PanelMouseOutcome::Handled) => return,
            Some(PanelMouseOutcome::Close) => {
                self.close_panel_overlay();
                // Opening a session switches sessions, which only the event
                // loop can do.
                if let Some(child) = self.sessions_view_opens.take() {
                    self.input_ui
                        .request_pointer_action(PointerAction::AttachChild(child));
                }
                return;
            }
            Some(PanelMouseOutcome::Unhandled) | None => {}
        }
        // Building the frame renders the whole body; skip it for motion.
        let Some(event) = PanelPointerEvent::from_kind(kind) else {
            return;
        };
        // Hit-test against the frame the user sees, then mutate the panel.
        let Some(frame) = self.panel_overlay_frame(screen, now) else {
            return;
        };
        let Some(panel) = self.panel_overlay_mut() else {
            return;
        };
        let effect = panel
            .body_mut()
            .state_mut()
            .pointer
            .handle(event, column, row, &frame);
        match effect {
            PanelPointerEffect::None => {}
            PanelPointerEffect::ScrollTo(line) => {
                self.scroll_panel_overlay(screen, PanelScrollTarget::Absolute(line));
            }
            PanelPointerEffect::ScrollBy(delta) => {
                self.scroll_panel_overlay(screen, PanelScrollTarget::Delta(delta));
            }
            PanelPointerEffect::Copy(text) => self.copy_text(&text, now),
        }
    }

    fn scroll_panel_overlay(&mut self, area: Rect, target: PanelScrollTarget) {
        if let Some(panel) = self.panel_overlay_mut() {
            scroll_panel(panel.body_mut(), area, target);
        }
    }
}
