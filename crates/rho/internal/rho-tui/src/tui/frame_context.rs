//! One geometry path for draw and scroll.
//!
//! Composer wrap, suggestion lines, history settings, and the screen layout are
//! computed together so every consumer of a frame sees the same chrome.

use ratatui::layout::Rect;

use super::{
    conversation::LiveHistory,
    history_cache::HistoryRenderSettings,
    message_box::Pieces,
    palette::PaletteFrame,
    request_band::desired_rows,
    screen_layout::{interactive_chrome, ChromeRails, ScreenLayout},
    view_composer::ComposerFrame,
    App,
};

/// Chrome, history settings, and layout for one terminal size.
pub(super) struct FrameContext {
    pub(super) width: usize,
    pub(super) composer: ComposerFrame,
    /// What `layout.message_box` holds, from the top down.
    pub(super) message_box: Pieces,
    /// An open request drawn above the composer, into `layout.request`.
    pub(super) request: Option<ComposerFrame>,
    /// Palette rows painted into `layout.commands`, with their pointer hits.
    pub(super) palette: PaletteFrame,
    pub(super) settings: HistoryRenderSettings,
    pub(super) live_history: LiveHistory,
    /// Rows of the session header, which starts the scrolled document.
    pub(super) header_len: usize,
    pub(super) history_len: usize,
    pub(super) layout: ScreenLayout,
}

impl App {
    /// Measure the current state. Pointer events use the last paint’s targets,
    /// not a new measurement of text that could have changed since.
    pub(super) fn frame_context(&mut self, area: Rect) -> FrameContext {
        let area = self.window.columns(area).main;
        let width = area.width as usize;
        let height = area.height as usize;
        let composer = self.composer_frame(width, height);
        let palette = self.command_suggestion_lines(width);
        let message_box = self.measure_message_box(&composer, palette.lines.len(), width);
        let message_rows = message_box.flexible();
        let request = self.request_band_frame(width, height, message_rows);
        let chrome = interactive_chrome(ChromeRails {
            height,
            desired_statusline_height: self.statusline.height(),
            composer_line_count: message_rows,
            box_rows: message_box.rigid(),
            message_rows_kept: usize::from(self.lets_request_wait()),
            desired_request: desired_rows(request.as_ref()),
            desired_pending: self.pending_input_height(),
            desired_agents: self.agent_rail.desired_height(),
            desired_processes: self.process_panel.desired_height(),
            desired_workflows: self.workflow_panel.desired_height(),
            activity_floor: usize::from(
                self.agent_rail.is_active()
                    || self.process_panel.is_active()
                    || self.workflow_panel.is_active(),
            ),
        });
        let content_height = self.history_content_height(chrome.history_height());
        let budget = super::feed_image::ImageRowBudget::feed(height, content_height).get();
        let settings = self.info.runtime.history_render_settings(width, budget);
        let live_history = self.live_history_layout(settings);
        self.ensure_measured_history_suffix(settings, content_height);
        let mut rows = self.history_rows(settings);
        let header_len = rows.header.len();
        let history_len = rows
            .committed_len()
            .saturating_add(live_history.lines.len());
        self.reveal_surface_focus(&live_history, history_len, content_height, settings);
        let (layout, message_box) = self.build_screen_layout(
            area,
            history_len,
            &composer,
            request.as_ref(),
            message_box,
            chrome,
        );
        FrameContext {
            width,
            composer,
            message_box,
            request,
            palette,
            settings,
            live_history,
            header_len,
            history_len,
            layout,
        }
    }
}
