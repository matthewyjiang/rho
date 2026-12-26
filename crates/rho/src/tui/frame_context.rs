//! One geometry path for draw, mouse, and scroll.
//!
//! Composer wrap, suggestion lines, history settings, and the screen layout are
//! computed together so every consumer of a frame sees the same chrome.

use ratatui::layout::Rect;

use super::{
    history_cache::HistoryRenderSettings,
    live_history::LiveHistory,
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
    /// Compute the frame geometry used by draw, mouse, and scroll.
    ///
    /// Recomputed per event or frame. Do not cache across events: composer text,
    /// live history, and theme can all change between them. Pointer hover is
    /// not part of the snapshot; paint applies it on top.
    pub(super) fn frame_context(&mut self, area: Rect) -> FrameContext {
        let width = area.width as usize;
        let height = area.height as usize;
        let composer = self.composer_frame(width, height);
        let request = self.request_band_frame(width, height, composer.lines.len());
        let palette = self.command_suggestion_lines(width);
        let chrome = interactive_chrome(ChromeRails {
            height,
            desired_statusline_height: self.statusline.height(),
            composer_line_count: composer.lines.len(),
            command_line_count: palette.lines.len(),
            message_rows_kept: usize::from(self.input_ui.composer().lets_request_wait()),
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
        let live_history = self.live_history_layout(width, settings.max_image_height);
        self.ensure_measured_history_suffix(settings, content_height);
        let header_len = self.visible_session_header_len(width);
        let history_len = self
            .history_static_len(width, settings)
            .saturating_add(live_history.lines.len());
        self.reveal_surface_focus(&live_history, history_len, content_height, settings);
        let layout =
            self.build_screen_layout(area, history_len, &composer, request.as_ref(), chrome);
        FrameContext {
            width,
            composer,
            request,
            palette,
            settings,
            live_history,
            header_len,
            history_len,
            layout,
        }
    }

    pub(super) fn history_static_len(
        &mut self,
        width: usize,
        settings: HistoryRenderSettings,
    ) -> usize {
        self.visible_session_header_len(width)
            .saturating_add(self.cached_transcript_line_count(settings))
    }
}
