use std::time::Instant;

use ratatui::{
    layout::{Position, Rect},
    style::Style,
    text::Line,
    widgets::{Clear, Paragraph},
    Frame,
};

use super::live_history::{LiveCard, LiveHistory};
use super::tool_card_hover::ToolCardTarget;
use super::tool_output_ui::{card_has_output, tool_output_toggleable};
use super::{
    composer_chrome::ComposerDividerSlot,
    composer_pointer::lift_hovered_hit,
    first_run::HeaderHints,
    highlight_selection,
    palette::PaletteFrame,
    picker::picker_overlay_frame,
    pointer_map::{Hits, PointerMap, SessionHits},
    render::{pad_display_line, padded_content_width, truncate_one_line},
    render_copy_notice,
    request_band::TextCaret,
    screen_layout::{terminal_meets_minimum, StackedBand, MIN_TERMINAL_HEIGHT, MIN_TERMINAL_WIDTH},
    session_header_lines, styled_line, tool_card_hover,
    view_composer::ComposerFrame,
};
use super::{
    history_cache::{HistoryLineSlice, HistoryRenderSettings},
    App, CodeBlockCopyTarget, ComposerMode, Entry, LineFill, ReasoningChrome, SessionHeaderCache,
    StreamKind, Theme,
};
#[cfg(test)]
use super::{ActiveFrame, DEFAULT_TUI_HEIGHT};

fn paint_rail_highlight(
    frame: &mut Frame<'_>,
    area: Rect,
    row: usize,
    state: super::activity::RailRowState,
) {
    let y = area.y.saturating_add(row as u16);
    if y < area.bottom() {
        for x in area.x..area.right() {
            frame.buffer_mut()[(x, y)].set_style(Theme::activity_rail_row(state));
        }
    }
}

#[derive(Clone, Copy)]
struct DrawSurface<'a> {
    area: Rect,
    width: usize,
    now: Instant,
    layout: &'a super::screen_layout::ScreenLayout,
    /// Computed once for this frame: layout and cursor paint must agree
    /// without re-wrapping the text.
    caret: TextCaret,
}

fn draw_terminal_too_small(frame: &mut Frame<'_>, area: Rect) {
    frame.render_widget(Clear, area);
    if area.width == 0 || area.height == 0 {
        return;
    }
    let width = area.width as usize;
    let message = format!("terminal too small (need {MIN_TERMINAL_WIDTH}x{MIN_TERMINAL_HEIGHT})");
    let line = styled_line(
        truncate_one_line(&message, width),
        width,
        Theme::warning(),
        LineFill::Natural,
    );
    let y = area.y.saturating_add(area.height.saturating_sub(1) / 2);
    frame.render_widget(
        Paragraph::new(line).style(Style::default()),
        Rect::new(area.x, y, area.width, 1),
    );
}

impl App {
    /// Draws one session frame. In minimal mode it first writes to
    /// scrollback any committed rows the frame would scroll off the top of
    /// the history pane. Every session frame goes through here, except the
    /// mouse selection's redraw, which minimal mode never reaches.
    ///
    /// A screen that replaces the session (setup, attach, peek) writes no
    /// rows; see [`FeedRows::Hold`].
    ///
    /// [`FeedRows::Hold`]: super::scrollback_feed::FeedRows::Hold
    pub(super) fn paint(&mut self, terminal: &mut super::DefaultTerminal) -> std::io::Result<()> {
        if self.terminal_owns_scrollback() {
            let feed_rows = if self.window.focused().shows_session() {
                super::scrollback_feed::FeedRows::Write
            } else {
                super::scrollback_feed::FeedRows::Hold
            };
            self.feed_scrollback(terminal, feed_rows)?;
        }
        self.sync_path_workspace();
        self.settle_draft();
        // Only a drawn transcript measures more of itself.
        self.history.set_older_rows_due(false);
        self.draw_frame(terminal)?;
        // Rendering queued the path mentions it met; check them off the UI thread.
        self.start_path_check();
        self.keep_draft();
        Ok(())
    }

    pub(super) fn draw(&mut self, frame: &mut Frame<'_>) {
        let now = Instant::now();
        self.input_ui.clear_pointer_map();
        let area = frame.area();
        frame.render_widget(
            ratatui::widgets::Block::default().style(Theme::surface()),
            area,
        );
        if !terminal_meets_minimum(area) {
            draw_terminal_too_small(frame, area);
            return;
        }
        // Setup and in-place attach replace session chrome. Setup still types
        // into its pickers; attach swallows input in the event loops.
        if self.draw_exclusive_screen(frame) {
            return;
        }
        self.draw_session(frame, area, now);
    }

    fn draw_session(&mut self, frame: &mut Frame<'_>, area: Rect, now: Instant) {
        let mut ctx = self.search_frame_context(area);
        if self.sync_card_selection(&ctx) {
            ctx = self.frame_context(area);
        }
        let was_bottom = self.history.scroll() == super::HistoryScroll::Bottom;
        self.history
            .scroll_chrome_mut()
            .clamp(ctx.history_len, ctx.layout.history_content.height as usize);
        // The jump chip and bottom activity inset depend on scroll mode, not position.
        if was_bottom != (self.history.scroll() == super::HistoryScroll::Bottom) {
            ctx = self.frame_context(area);
        }
        self.settle_turn_finished_attention();
        let (history_start, history_count) = self
            .visible_history_window(ctx.history_len, ctx.layout.history_content.height as usize);
        let surface = DrawSurface {
            area,
            width: ctx.width,
            now,
            layout: &ctx.layout,
            caret: self.text_caret(&ctx),
        };
        let history = self.history_hits(&ctx, history_start);
        self.draw_history(
            frame,
            ctx.settings,
            surface,
            HistoryLineSlice {
                start: history_start,
                count: history_count,
            },
            &ctx.live_history,
            &history,
        );
        let rails = self.draw_panels(frame, surface);
        if let Some((rect, hint)) = self.surface_hint(&ctx) {
            frame.render_widget(Paragraph::new(hint), rect);
        }
        if let Some(request) = &mut ctx.request {
            self.draw_request_band(frame, surface.layout, &ctx.palette, request);
        }
        self.draw_composer(frame, surface, &mut ctx.composer, &mut ctx.palette);
        let map = self.draw_cursor(frame, surface).unwrap_or_else(|| {
            self.history.record_hits(history);
            PointerMap::Session(
                SessionHits {
                    area,
                    layout: ctx.layout,
                    settings: ctx.settings,
                    history_start,
                    scrollbar_visible: self.should_render_history_scrollbar(now),
                    rails,
                    palette: ctx.palette.hits,
                    request_above: ctx.request.is_some(),
                    choices: ctx
                        .request
                        .map_or(ctx.composer.choice_hits, |request| request.choice_hits),
                    copy: ctx.composer.copy_hit,
                }
                .into(),
            )
        });
        self.input_ui.record_pointer_map(map);
        if self.window.panel().is_none() {
            self.input_ui.mark_request_drawn(now);
        }
        if let Some(selection) = self.screen_selection {
            highlight_selection(frame.buffer_mut(), area, 0, selection, &[]);
        }
    }

    fn draw_history(
        &mut self,
        frame: &mut Frame<'_>,
        settings: HistoryRenderSettings,
        surface: DrawSurface<'_>,
        slice: HistoryLineSlice,
        live_history: &LiveHistory,
        hits: &super::pointer_map::HistoryHits,
    ) {
        let DrawSurface {
            width, now, layout, ..
        } = surface;
        let HistoryLineSlice {
            start: history_start,
            count: history_count,
        } = slice;
        let history_visible = self.visible_history_lines_with_live(
            width,
            settings,
            history_start,
            history_count,
            &live_history.lines,
        );
        let mut visible_images =
            self.visible_history_image_placements(width, settings, history_start, history_count);
        let live_start = self.history_static_len(width, settings);
        let window = history_start..history_start + history_count;
        visible_images.extend(
            live_history
                .pictures
                .iter()
                .filter_map(|picture| picture.visible(live_start, &window)),
        );
        let selection = self.history.text_selection().map(|selection| {
            let gutters: Vec<_> = history_visible
                .iter()
                .map(|line| selection.row_gutter(line))
                .collect();
            (selection, gutters)
        });
        frame.render_widget(
            Paragraph::new(history_visible).style(Style::default()),
            layout.history_content,
        );
        self.record_history_links(frame.buffer_mut(), layout.history_content, settings, slice);
        // Hover lift derives from the remembered pointer cell against this
        // frame's layout, so scroll, streaming appends, and toggles re-anchor
        // it every draw instead of caching stale absolute lines.
        // Hover lift paints under text selection: an active drag keeps its
        // reverse-video highlight on overlapping rows.
        if let Some(lines) = self
            .last_mouse_position
            .filter(|position| {
                layout.history_content.contains((*position).into())
                    && !layout.history_scrollbar.is_some_and(|scrollbar| {
                        scrollbar.contains(position.0, position.1)
                            && self.should_render_history_scrollbar(now)
                    })
            })
            .and_then(|position| hits.cards.at(position.into()))
            .map(|hit| hit.lines.clone())
        {
            tool_card_hover::lift_lines(
                frame.buffer_mut(),
                layout.history_content,
                history_start,
                lines,
            );
        }
        if let Some((selection, gutters)) = selection {
            highlight_selection(
                frame.buffer_mut(),
                layout.history_content,
                history_start,
                selection,
                &gutters,
            );
        }
        self.paint_transcript_search_hits(
            frame.buffer_mut(),
            layout.history_content,
            history_start,
        );
        if let Some(hovered_line) = self
            .history
            .hovered_code_block_copy()
            .or(self.selected_code_block())
            .filter(|line| (history_start..history_start + history_count).contains(line))
        {
            if let Some(target) = self.code_block_copy_target_at_line(width, settings, hovered_line)
            {
                let row = layout
                    .history_content
                    .y
                    .saturating_add(target.line.saturating_sub(history_start) as u16);
                for column in target
                    .columns
                    .clone()
                    .take(layout.history_content.width as usize)
                {
                    frame.buffer_mut()
                        [(layout.history_content.x.saturating_add(column as u16), row)]
                        .set_style(Theme::markdown_code_copy_button(/*hovered*/ true));
                }
            }
        }
        self.render_feed_images(frame, layout.history_content, &visible_images);
        self.paint_selected_card(frame.buffer_mut(), layout.history_content, history_start);
    }

    /// Content for one stacked chrome band, or empty when the band has no rows.
    ///
    /// Single source of band content for both the real paint path
    /// ([`Self::draw_panels`]) and the test frame oracle
    /// ([`Self::active_frame_at_for_height`]), so the two cannot describe
    /// different screens. Order comes from [`StackedBand::ORDER`].
    fn stacked_band_lines(
        &mut self,
        band: StackedBand,
        layout: &super::screen_layout::ScreenLayout,
        hits: &mut Hits<super::mouse::SessionRailPointer>,
    ) -> Vec<Line<'static>> {
        let area = layout.band(band);
        let height = usize::from(area.height);
        if height == 0 {
            return Vec::new();
        }
        let continues = layout.rail_continues_below(band);
        match band {
            StackedBand::Agents => self.agent_rail.lines(area, continues, hits),
            StackedBand::Processes => self.process_panel.lines(area, continues, hits),
            StackedBand::Workflows => self.workflow_panel.lines(area, continues, hits),
            StackedBand::PendingInput => self
                .pending_input_lines(usize::from(area.width))
                .into_iter()
                .take(height)
                .collect(),
        }
    }

    /// Rail row highlight for a band, when the pointer is over one of its rows.
    fn stacked_band_highlight(
        &self,
        band: StackedBand,
        height: usize,
    ) -> Option<(usize, super::activity::RailRowState)> {
        match band {
            StackedBand::Agents => self.agent_rail.highlighted_row(height),
            StackedBand::Processes => self.process_panel.highlighted_row(height),
            StackedBand::Workflows => self.workflow_panel.highlighted_row(height),
            StackedBand::PendingInput => None,
        }
    }

    fn draw_panels(
        &mut self,
        frame: &mut Frame<'_>,
        surface: DrawSurface<'_>,
    ) -> Hits<super::mouse::SessionRailPointer> {
        let mut rails = Hits::default();
        let DrawSurface {
            width, now, layout, ..
        } = surface;
        if let Some(activity_gap) = layout.activity_gap {
            frame.render_widget(Clear, activity_gap);
            frame.render_widget(Paragraph::new("").style(Theme::surface()), activity_gap);
        }
        if let Some(activity_rail) = layout.activity_rail {
            frame.render_widget(Clear, activity_rail);
            frame.render_widget(
                Paragraph::new(
                    self.turn.loading_spinner().line(
                        now,
                        layout
                            .activity_label_width()
                            .expect("activity rail implies leftover spinner width"),
                        self.activity_status()
                            .expect("activity layout requires active status"),
                        self.background_hint().as_deref(),
                    ),
                )
                .style(Theme::activity_rail()),
                activity_rail,
            );
        }
        if let Some(scrollbar) = layout
            .history_scrollbar
            .filter(|_| self.should_render_history_scrollbar(now))
        {
            scrollbar.render(frame, self.history.scrollbar_drag().is_some());
        }
        if let Some(button) = layout.jump_to_bottom {
            frame.render_widget(
                Paragraph::new(self.jump_to_bottom_line(width)).style(Style::default()),
                button,
            );
        }
        for band in StackedBand::ORDER {
            let rect = layout.band(band);
            if rect.height == 0 {
                continue;
            }
            let lines = self.stacked_band_lines(band, layout, &mut rails);
            frame.render_widget(Paragraph::new(lines).style(band.style()), rect);
            if let Some((row, state)) = self.stacked_band_highlight(band, rect.height as usize) {
                paint_rail_highlight(frame, rect, row, state);
            }
        }
        if layout.top_divider.height > 0 {
            frame.render_widget(
                Paragraph::new(vec![self.divider_line(width, ComposerDividerSlot::Top)])
                    .style(Style::default()),
                layout.top_divider,
            );
        }
        rails
    }

    fn draw_composer(
        &mut self,
        frame: &mut Frame<'_>,
        surface: DrawSurface<'_>,
        composer: &mut ComposerFrame,
        palette: &mut PaletteFrame,
    ) {
        let DrawSurface {
            area,
            width,
            now,
            layout,
            ..
        } = surface;
        let start = layout.composer_start;
        self.retain_composer_window(composer, start..start + usize::from(layout.composer.height));
        let composer_visible = std::mem::take(&mut composer.lines)
            .into_iter()
            .skip(layout.composer_start)
            .take(layout.composer.height as usize)
            .collect::<Vec<_>>();
        frame.render_widget(
            Paragraph::new(
                std::mem::take(&mut palette.lines)
                    .into_iter()
                    .take(layout.commands.height as usize)
                    .collect::<Vec<_>>(),
            )
            .style(Style::default()),
            layout.commands,
        );
        frame.render_widget(
            Paragraph::new(composer_visible).style(Style::default()),
            layout.composer,
        );
        // Hover is one pass over the painted rows, from the same hits clicks
        // resolve against, so renderers never know where the pointer is.
        lift_hovered_hit(
            frame.buffer_mut(),
            &palette.hits,
            layout.commands,
            /*start*/ 0,
            self.last_mouse_position,
        );
        lift_hovered_hit(
            frame.buffer_mut(),
            &composer.choice_hits,
            layout.composer,
            layout.composer_start,
            self.last_mouse_position,
        );
        self.render_composer_images(frame, layout.composer, width, layout.composer_start);
        if layout.bottom_divider.height > 0 {
            frame.render_widget(
                Paragraph::new(vec![self.divider_line(width, ComposerDividerSlot::Bottom)])
                    .style(Style::default()),
                layout.bottom_divider,
            );
        }
        let statusline_height = layout.statusline.height as usize;
        self.sync_statusline_hover(area, layout.statusline, width);
        for (index, line) in self
            .statusline_lines(width)
            .iter()
            .take(statusline_height)
            .enumerate()
        {
            let row = Rect::new(
                layout.statusline.x,
                layout.statusline.y.saturating_add(index as u16),
                layout.statusline.width,
                1,
            );
            frame.render_widget(line, row);
        }
        if let Some(notice) = &self.history.copy_notice() {
            render_copy_notice(frame, area, notice, now);
        }
        self.render_status_overlay(frame, area, now);
    }

    fn draw_cursor(
        &mut self,
        frame: &mut Frame<'_>,
        surface: DrawSurface<'_>,
    ) -> Option<PointerMap> {
        let mut map = None;
        let DrawSurface {
            area, now, caret, ..
        } = surface;
        // Outer None: no overlay, fall through to the composer caret.
        // Inner None: the active surface has no text field; hide the caret.
        let popup_cursor = if let Some(panel) = self.window.panel() {
            // Single-pane overlays share pointer feedback. The copy notice is
            // painted with the composer, under the overlay, so repaint it on top.
            self.panel_overlay_frame(area, now).map(|mut overlay| {
                let at = self.last_mouse_position.map(Position::from);
                let cursor = panel.pointer().paint_overlay(frame, &mut overlay, at);
                map = Some(PointerMap::Panel(overlay.into()));
                if let Some(notice) = self.history.copy_notice() {
                    render_copy_notice(frame, area, notice, now);
                }
                cursor
            })
        } else {
            match self.input_ui.composer() {
                // The choice cursor tracks scrolling focus, not a text insertion point.
                ComposerMode::InlineChoice(_) | ComposerMode::Cards(_) => Some(None),
                ComposerMode::Picker(picker) => picker_overlay_frame(picker, area).map(|overlay| {
                    // Clear punches host defaults; fixed themes must repaint their surface
                    // or light schemes leave dark holes under dark body ink.
                    frame.render_widget(Clear, overlay.outer);
                    frame.render_widget(
                        Paragraph::new(overlay.lines).style(Theme::surface()),
                        overlay.outer,
                    );
                    map = Some(PointerMap::Picker(overlay.hits.into()));
                    overlay.cursor
                }),
                ComposerMode::Side => {
                    self.prepare_side_overlay_for_paint(area)
                        .map(|mut overlay| {
                            let pointer = self.side_overlay_pointer().unwrap_or_default();
                            let at = self.last_mouse_position.map(Position::from);
                            let cursor = pointer.paint_overlay(frame, &mut overlay.frame, at);
                            map = Some(PointerMap::Side(overlay.into()));
                            if let Some(notice) = self.history.copy_notice() {
                                render_copy_notice(frame, area, notice, now);
                            }
                            cursor
                        })
                }
                _ => None,
            }
        };

        match popup_cursor {
            Some(Some(position)) => frame.set_cursor_position(position),
            Some(None) => {}
            None => caret.place(frame),
        }
        map
    }

    #[cfg(test)]
    pub(super) fn active_lines(&mut self, width: usize) -> Vec<Line<'static>> {
        self.active_lines_at_for_height(width, DEFAULT_TUI_HEIGHT as usize, Instant::now())
    }

    #[cfg(test)]
    pub(super) fn active_lines_at_for_height(
        &mut self,
        width: usize,
        viewport_height: usize,
        now: Instant,
    ) -> Vec<Line<'static>> {
        self.active_frame_at_for_height(width, viewport_height, now)
            .lines
    }

    #[cfg(test)]
    fn active_frame_at_for_height(
        &mut self,
        width: usize,
        viewport_height: usize,
        now: Instant,
    ) -> ActiveFrame {
        let area = Rect::new(0, 0, width as u16, viewport_height as u16);
        let ctx = self.frame_context(area);
        let layout = ctx.layout;
        let (history_start, history_count) =
            self.visible_history_window(ctx.history_len, layout.history_content.height as usize);
        let mut lines = self.visible_history_lines_with_live(
            width,
            ctx.settings,
            history_start,
            history_count,
            &ctx.live_history.lines,
        );
        let palette = ctx.palette;
        let composer = ctx.composer;
        lines.resize(layout.history.height as usize, Line::default());
        if let Some(activity_rail) = layout.activity_rail {
            lines[activity_rail.y.saturating_sub(layout.history.y) as usize] =
                self.turn.loading_spinner().line(
                    now,
                    layout
                        .activity_label_width()
                        .expect("activity rail implies leftover spinner width"),
                    self.activity_status()
                        .expect("activity layout requires active status"),
                    self.background_hint().as_deref(),
                );
        }
        if let Some(button) = layout.jump_to_bottom {
            lines[button.y.saturating_sub(layout.history.y) as usize] =
                self.jump_to_bottom_line(width);
        }
        for band in StackedBand::ORDER {
            lines.extend(self.stacked_band_lines(band, &layout, &mut Hits::default()));
        }
        if let Some(request) = ctx.request.filter(|_| layout.request.height > 0) {
            if layout.request_divider.height > 0 {
                lines.push(self.request_divider_line(width, &palette));
            }
            let height = layout.request.height as usize;
            lines.extend(
                request
                    .lines
                    .into_iter()
                    .skip(layout.request_start)
                    .take(height),
            );
        }
        if layout.top_divider.height > 0 {
            lines.push(self.divider_line(width, ComposerDividerSlot::Top));
        }
        lines.extend(
            palette
                .lines
                .into_iter()
                .take(layout.commands.height as usize),
        );
        lines.extend(
            composer
                .lines
                .into_iter()
                .skip(layout.composer_start)
                .take(layout.composer.height as usize),
        );
        if layout.bottom_divider.height > 0 {
            lines.push(self.divider_line(width, ComposerDividerSlot::Bottom));
        }
        lines.extend(
            self.statusline_lines(width)
                .iter()
                .take(layout.statusline.height as usize)
                .cloned(),
        );

        ActiveFrame { lines }
    }

    pub(super) fn session_header_lines(&mut self, width: usize) -> &[Line<'static>] {
        let update_notice = self.info.services.update_notice.as_deref();
        let setup = self.setup_state();
        let header_hints = HeaderHints::from_enabled(
            self.info.runtime.show_header_hints && self.info.runtime.bot.is_none(),
        );
        let theme_generation = Theme::generation();
        let stale = self.history.session_header_cache().is_none_or(|cache| {
            cache.width != width
                || cache.update_notice.as_deref() != update_notice
                || cache.setup != setup
                || cache.header_hints != header_hints
                || cache.theme_generation != theme_generation
        });
        if stale {
            self.history
                .set_session_header_cache(Some(SessionHeaderCache {
                    width,
                    update_notice: self.info.services.update_notice.clone(),
                    setup,
                    header_hints,
                    theme_generation,
                    lines: session_header_lines(
                        self.info.runtime.bot.as_ref().map(super::bot_talk::title),
                        self.info.services.update_notice.as_deref(),
                        setup,
                        header_hints,
                        width,
                    ),
                }));
        }
        &self.history.session_header_cache().unwrap().lines
    }

    /// Session intro rows in the scroll document. Hidden until the unmeasured
    /// prefix is gone so resume does not glue tips to the measured tail.
    pub(super) fn visible_session_header_len(&mut self, width: usize) -> usize {
        if self.history.has_unmeasured_prefix() {
            0
        } else {
            self.session_header_lines(width).len()
        }
    }

    pub(super) fn visible_history_lines_with_live(
        &mut self,
        width: usize,
        settings: HistoryRenderSettings,
        start: usize,
        count: usize,
        live: &[Line<'static>],
    ) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        if count == 0 {
            return lines;
        }

        let header_len = self.visible_session_header_len(width);
        if start < header_len {
            let header_count = count.min(header_len - start);
            lines.extend(
                self.session_header_lines(width)[start..start + header_count]
                    .iter()
                    .cloned(),
            );
        }

        if lines.len() < count {
            let transcript_start = start.saturating_sub(header_len);
            let transcript_count = count - lines.len();
            self.sync_open_stream_tail();
            let cwd = &self.info.runtime.cwd;
            self.history
                .with_lines_and_images_mut(|history_lines, entries, markdown_images| {
                    history_lines.extend_visible_lines(
                        entries,
                        settings,
                        HistoryLineSlice {
                            start: transcript_start,
                            count: transcript_count,
                        },
                        &mut lines,
                        &|entry_index, sources| {
                            markdown_images.ready_images(entry_index, sources, cwd)
                        },
                    );
                });
        }

        let static_len = header_len.saturating_add(self.cached_transcript_line_count(settings));
        if lines.len() < count {
            let live_start = start.saturating_sub(static_len);
            lines.extend(
                live.iter()
                    .skip(live_start)
                    .take(count - lines.len())
                    .cloned(),
            );
        }
        lines
    }

    /// Open assistant/reasoning entries omit their trailing separator while the stream is live.
    pub(super) fn sync_open_stream_tail(&mut self) {
        let open = self.open_stream_tail_active(/*require_work_chrome*/ true);
        self.history.lines_mut().set_open_stream_tail(open);
    }

    pub(super) fn cached_transcript_line_count(
        &mut self,
        settings: HistoryRenderSettings,
    ) -> usize {
        self.sync_open_stream_tail();
        let cwd = &self.info.runtime.cwd;
        self.history
            .with_lines_and_images_mut(|history_lines, entries, markdown_images| {
                history_lines.line_count(entries, settings, &|entry_index, sources| {
                    markdown_images.ready_images(entry_index, sources, cwd)
                })
            })
    }

    /// Code-block copy button whose header row sits at absolute history `line`.
    ///
    /// Hits the history-cache projection, so pointer events on long transcripts
    /// do not rebuild a target list per event.
    pub(super) fn code_block_copy_target_at_line(
        &mut self,
        width: usize,
        settings: HistoryRenderSettings,
        line: usize,
    ) -> Option<CodeBlockCopyTarget> {
        self.sync_open_stream_tail();
        let header_len = self.visible_session_header_len(width);
        let transcript_line = line.checked_sub(header_len)?;
        let cwd = &self.info.runtime.cwd;
        self.history
            .with_lines_and_images_mut(|history_lines, entries, markdown_images| {
                let block = history_lines.code_block_at_line(
                    entries,
                    settings,
                    transcript_line,
                    &|entry_index, sources| markdown_images.ready_images(entry_index, sources, cwd),
                )?;
                Some(CodeBlockCopyTarget {
                    line,
                    columns: block.copy_columns,
                    text: block.text,
                })
            })
    }

    /// Live feed lines plus the clickable card spans in the same walk that paints them.
    #[cfg(test)]
    pub(super) fn history_live_lines(&mut self, width: usize, height: usize) -> Vec<Line<'static>> {
        let area = Rect::new(0, 0, width as u16, height as u16);
        self.frame_context(area).live_history.lines
    }

    pub(super) fn live_history_layout(
        &mut self,
        width: usize,
        max_image_height: u16,
    ) -> LiveHistory {
        let mut live = LiveHistory::default();
        let show_tools = self.info.runtime.shows_work_chrome();
        let max_tool_output_lines = self.info.runtime.max_tool_output_lines;
        let show_shells = show_tools || self.info.runtime.shows_only_messages();
        let shell_count = if show_shells {
            self.pending_inline_shells.len()
        } else {
            0
        };
        let has_pending_tools = shell_count > 0
            || (show_tools && self.turn.tool_calls().live_entries().next().is_some());
        // Open stream tails omit the history trailing blank so previews can abut
        // committed text. Live tools still need one row of separation above them.
        if has_pending_tools && self.open_stream_tail_active(/*require_work_chrome*/ false) {
            live.lines.push(Line::raw(""));
        }
        if show_shells {
            // Each cached render owns the trailing spacer under its card.
            for task in &mut self.pending_inline_shells {
                let rendered = task.rendered_lines(width, max_tool_output_lines, max_image_height);
                live.lines.extend(rendered.iter().cloned());
            }
        }
        if show_tools {
            self.turn
                .tool_calls_mut()
                .for_each_live_mut(|key, pending| {
                    let start = live.lines.len();
                    live.lines.extend(
                        pending
                            .rendered_lines(width, max_tool_output_lines, max_image_height)
                            .iter()
                            .cloned(),
                    );
                    let end = live.lines.len();
                    live.cards.push(LiveCard {
                        target: ToolCardTarget::from(key),
                        lines: start..end,
                        openable: tool_output_toggleable(pending, max_tool_output_lines, width),
                        has_output: card_has_output(pending),
                        expanded: pending.expanded,
                    });
                });
        }
        let transcript = self.info.runtime.transcript();
        self.surfaces.append_live(
            &mut live,
            width,
            max_image_height,
            transcript.surface_renderer(),
        );
        if self.bot_typing() {
            live.lines.push(super::bot_talk::render::typing(
                self.turn.elapsed_at(Instant::now()).unwrap_or_default(),
            ));
        }
        if let Some(kind) = self
            .streams
            .live_stream_preview
            .as_ref()
            .map(|preview| preview.kind)
        {
            let show_preview = match kind {
                StreamKind::Assistant => !self.info.runtime.shows_only_messages(),
                StreamKind::Reasoning => self.info.runtime.displays_reasoning_output(),
            };
            if show_preview {
                live.lines
                    .extend(self.streams.cached_preview_lines(width).iter().cloned());
            }
        }
        if self.turn.reasoning_phase().is_open()
            && matches!(
                self.info.runtime.reasoning_chrome(),
                ReasoningChrome::ThinkingPlaceholder
            )
        {
            // Prior entries already own the separator blank. A live leading
            // blank here sits Thinking... one row below where Thought for lands.
            live.lines.push(pad_display_line(styled_line(
                "Thinking...".into(),
                padded_content_width(width),
                StreamKind::Reasoning.style(),
                LineFill::Natural,
            )));
        }
        live
    }

    fn open_stream_tail_active(&self, require_work_chrome: bool) -> bool {
        match self.streams.current_stream_kind {
            None => false,
            Some(StreamKind::Assistant) => {
                matches!(self.history.last(), Some(Entry::Assistant(_)))
                    && !self.turn.last_row_closed(self.history.len())
            }
            Some(StreamKind::Reasoning) => {
                (!require_work_chrome || self.info.runtime.shows_work_chrome())
                    && matches!(
                        self.history.last(),
                        Some(Entry::Reasoning(reasoning)) if !reasoning.text.is_empty()
                    )
            }
        }
    }

    pub(super) fn visible_history_window(
        &self,
        history_len: usize,
        content_height: usize,
    ) -> (usize, usize) {
        (
            self.visible_history_start(history_len, content_height),
            content_height,
        )
    }

    pub(super) fn visible_history_start(&self, history_len: usize, height: usize) -> usize {
        let start = self
            .history
            .scroll_chrome()
            .visible_start(history_len, height);
        self.scrollback
            .as_ref()
            .map_or(start, |feed| feed.clamp_start(start, history_len))
    }

    fn refresh_statusline_state(&mut self) {
        self.statusline
            .update_talk_hint(self.info.runtime.bot_talk_hint());
        self.statusline
            .update_signed_in(self.setup_state().signed_in);
        if let Some(options) = &self.daemon_options {
            self.statusline.update_model_controls(
                &self.info.runtime,
                super::statusline::ModelControls {
                    persistent_reasoning: self.persistent_reasoning == Some(true),
                    fast_mode_active: options.fast_mode.as_ref().is_some_and(|fast| fast.enabled),
                    reasoning_configurable: options
                        .reasoning
                        .as_ref()
                        .is_some_and(|reasoning| reasoning.available.len() > 1),
                },
            );
        } else {
            self.statusline.update_model(&self.info.runtime);
        }
        self.statusline.update_model_name(
            self.model_names()
                .name(&self.info.runtime.provider, &self.info.runtime.model),
        );
        let main_cost = super::usage_cost::main_cost_with_live(
            self.usage.main_cost_usd_micros,
            &self.usage.live_stream,
            self.model_metadata.as_ref(),
        );
        self.statusline.update_usage(
            main_cost,
            self.usage.current_context.as_ref(),
            self.usage.extra_cost_usd_micros(),
        );
        self.statusline
            .update_cache_warm(self.usage.daemon_cache_warm);
        self.statusline
            .update_model_metadata(self.model_metadata.as_ref());
    }

    pub(super) fn statusline_lines(&mut self, width: usize) -> &[Line<'static>] {
        self.refresh_statusline_state();
        self.statusline.lines(width)
    }
}
