use std::time::Instant;

use crossterm::event::{MouseButton, MouseEventKind};
use ratatui::{backend::Backend, layout::Position, Terminal};

use super::{
    agent_rail::{AgentRailTarget, ChildTarget},
    copy_interaction::{selection_position, selection_position_clamped},
    history_cache::HistoryLineSlice,
    picker::PickerMouseEvent,
    pointer_map::PointerMap,
    render::TRANSCRIPT_LEADING_GUTTER,
    text_selection::{screen_lines, CopyNotice, TextSelection},
    window::Route,
    App, ComposerMode,
};

impl App {
    /// Drops both the history-anchored and screen-space text selections.
    pub(super) fn clear_selections(&mut self) {
        self.chat.clear_text_selection();
        self.screen_selection = None;
        self.input_ui.cancel_pointer_click_sequence();
    }

    pub(super) fn clear_hovered_copy_buttons(&mut self) {
        self.chat.set_hovered_code_block_copy(None);
        self.input_ui.set_hovered_composer_copy(false);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SessionRailPointer {
    Agent(AgentRailTarget),
    Process(super::process_panel::ProcessPeekTarget),
    Workflow(String),
}

impl SessionRailPointer {
    fn pointer_id(&self) -> &str {
        match self {
            Self::Agent(target) => target.pointer_id(),
            Self::Process(target) => target.process_id.as_str(),
            Self::Workflow(run_id) => run_id,
        }
    }
}

impl App {
    /// A modal owns the whole screen; never fall through to hidden controls.
    pub(super) fn handle_mouse_event<B: Backend>(
        &mut self,
        kind: MouseEventKind,
        column: u16,
        row: u16,
        terminal: &mut Terminal<B>,
    ) -> Result<(), B::Error> {
        let now = Instant::now();
        // Every surface resolves hover from this cell at paint time, so record
        // it for every event, including ones an overlay consumes; otherwise
        // hover behind a closed overlay stays pinned to a stale cell.
        let moved_cell = self.last_mouse_position != Some((column, row));
        self.last_mouse_position = Some((column, row));
        // A move within the same cell changes nothing any surface paints.
        if kind == MouseEventKind::Moved && !moved_cell {
            return Ok(());
        }
        let Some(map) = self.input_ui.pointer_map() else {
            return Ok(());
        };
        let at = Position::new(column, row);
        let left = match &map {
            PointerMap::Sessions(left) => Some(left.as_ref()),
            PointerMap::Session(ctx) => ctx.left.as_ref(),
            PointerMap::Right(_)
            | PointerMap::Setup { .. }
            | PointerMap::Picker(_)
            | PointerMap::Panel(_)
            | PointerMap::Side(_) => None,
        };
        let route = match &map {
            PointerMap::Session(ctx) => self.window.route(&ctx.columns, kind, column),
            _ => Route::HitTest,
        };
        if route == Route::Handled {
            return Ok(());
        }
        if let Some(hits) = map.right() {
            if route == Route::HitTest && hits.area.contains(at) {
                self.clear_hovered_copy_buttons();
                self.clear_rail_pointer_state();
                self.right_pointer(hits, at, kind);
                return Ok(());
            }
            if kind == MouseEventKind::Down(MouseButton::Left)
                && self.window.focus == super::window::Focus::Right
            {
                self.return_to_chat();
            }
        }
        if let Some(hits) = left {
            if route == Route::HitTest && hits.area.contains(at) {
                self.clear_hovered_copy_buttons();
                self.clear_rail_pointer_state();
                if kind == MouseEventKind::Down(MouseButton::Left) {
                    self.flush_pending_paste_burst();
                    if self.input_ui.composer().is_request() {
                        self.put_request_aside();
                    }
                    self.window.focus = super::window::Focus::Left;
                }
                if self
                    .window
                    .sessions_mut()
                    .is_some_and(|list| list.pointer(hits, at, kind))
                {
                    self.return_to_chat();
                    if let Some(child) = self.sessions_view_opens.take() {
                        self.input_ui.request_pointer_action(
                            super::app_state::PointerAction::AttachChild(child),
                        );
                    }
                }
                return Ok(());
            }
            if kind == MouseEventKind::Down(MouseButton::Left)
                && self.window.focus == super::window::Focus::Left
            {
                self.return_to_chat();
            }
        }
        let composer_copy = map.copy_at(column, row);
        let ctx = match &map {
            PointerMap::Panel(panel) => {
                self.handle_panel_overlay_mouse(kind, panel, column, row, now);
                return Ok(());
            }
            PointerMap::Side(side) => {
                self.handle_side_overlay_mouse(kind, side, column, row, now);
                return Ok(());
            }
            PointerMap::Picker(hits) => {
                if let Some(event) = PickerMouseEvent::from_kind(kind, now) {
                    self.route_picker_mouse(event, column, row, Some(hits));
                }
                return Ok(());
            }
            PointerMap::Setup { .. } => {
                self.input_ui
                    .set_hovered_composer_copy(composer_copy.is_some());
                match kind {
                    MouseEventKind::Down(MouseButton::Left) => {
                        if let Some(text) = composer_copy {
                            self.copy_text(text, now);
                        }
                    }
                    MouseEventKind::Down(MouseButton::Right) => self.paste_clipboard_text(),
                    MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                        if let Some(event) = PickerMouseEvent::from_kind(kind, now) {
                            self.route_picker_mouse(event, column, row, None);
                        }
                    }
                    _ => {}
                }
                return Ok(());
            }
            PointerMap::Right(_) | PointerMap::Sessions(_) => return Ok(()),
            PointerMap::Session(ctx) => ctx,
        };
        // A press on the message goes to it from the request above it.
        if kind == MouseEventKind::Down(MouseButton::Left)
            && self.input_ui.message_below_request()
            && ctx.layout.composer.contains(Position { x: column, y: row })
        {
            self.go_to_message();
        }
        if self.scroll_request_preview(kind, ctx, Position { x: column, y: row }) {
            return Ok(());
        }
        if self.handle_choice_composer_mouse(kind, ctx, column, row, now) {
            return Ok(());
        }
        let screen = ctx.columns.main;
        let layout = ctx.layout;
        let settings = ctx.settings;
        let width = settings.width;
        let history = layout.history_content;
        let history_start = ctx.history_start;
        let position = Position::new(column, row);
        let Some(hits) = self.chat.painted_hits() else {
            return Ok(());
        };
        let copy_line = hits.copies.at(position).copied();
        let card = hits.cards.at(position).map(|hit| hit.target.clone());
        let rail = ctx
            .rails
            .at(position)
            .filter(|target| self.rail_enabled(target));
        match kind {
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                self.input_ui.cancel_pointer_click_sequence();
                let delta = if kind == MouseEventKind::ScrollUp {
                    -1
                } else {
                    1
                };
                if self.route_picker_mouse(PickerMouseEvent::Wheel(delta), column, row, None)
                    || self.handle_palette_mouse(
                        kind,
                        &ctx.palette,
                        layout.commands,
                        column,
                        row,
                        now,
                    )
                {
                    return Ok(());
                }
                self.screen_selection = None;
                self.clear_hovered_copy_buttons();
                self.clear_rail_pointer_state();
                self.chat.reveal_scrollbar(now);
                self.chat.viewport.set_drag(None);
                self.scroll_history_lines(
                    &layout,
                    settings,
                    delta * super::HISTORY_MOUSE_SCROLL_LINES as isize,
                );
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if self.handle_palette_mouse(kind, &ctx.palette, layout.commands, column, row, now)
                {
                    return Ok(());
                }
                if self.handle_chrome_click(&layout, screen, column, row, now) {
                    return Ok(());
                }
                self.screen_selection = None;
                let code_target =
                    copy_line.and_then(|line| self.history_rows(settings).copy_target(line));
                let scrollbar = layout
                    .history_scrollbar
                    .filter(|scrollbar| scrollbar.contains(column, row))
                    .filter(|_| ctx.scrollbar_visible);
                self.chat
                    .viewport
                    .update_hover(layout.history_scrollbar, column, row);
                self.chat
                    .set_hovered_code_block_copy(code_target.as_ref().map(|target| target.line));
                self.input_ui
                    .set_hovered_composer_copy(composer_copy.is_some());
                if let Some(target) = rail {
                    self.input_ui.clear_selection();
                    self.input_ui.cancel_pointer_click_sequence();
                    self.chat.clear_text_selection();
                    self.chat.viewport.set_drag(None);
                    self.set_rail_pressed(Some(target));
                    self.set_rail_hover(Some(target));
                } else if let Some(scrollbar) = scrollbar {
                    self.input_ui.clear_selection();
                    self.input_ui.cancel_pointer_click_sequence();
                    self.clear_rail_pointer_state();
                    self.chat.clear_text_selection();
                    self.chat.viewport.begin_scrollbar_drag(
                        scrollbar,
                        row,
                        now,
                        super::HISTORY_SCROLLBAR_REVEAL_DURATION,
                    );
                } else if layout.jump_to_bottom.is_some_and(|rect| {
                    rect.contains(ratatui::layout::Position { x: column, y: row })
                }) {
                    self.input_ui.clear_selection();
                    self.input_ui.cancel_pointer_click_sequence();
                    self.clear_rail_pointer_state();
                    self.chat.clear_text_selection();
                    self.chat.viewport.set_drag(None);
                    self.chat.scroll_to_bottom();
                } else if let Some(target) = code_target {
                    self.input_ui.clear_selection();
                    self.input_ui.cancel_pointer_click_sequence();
                    self.clear_rail_pointer_state();
                    self.chat.clear_text_selection();
                    self.copy_text(&target.text, now);
                } else if let Some(text) = composer_copy {
                    self.input_ui.clear_selection();
                    self.input_ui.cancel_pointer_click_sequence();
                    self.clear_rail_pointer_state();
                    self.chat.clear_text_selection();
                    self.copy_text(text, now);
                } else if self.pointer_in_composer(&layout, column, row) {
                    // Composer owns the pointer: place the caret / start an
                    // editable selection instead of screen-copy drag.
                    self.clear_rail_pointer_state();
                    self.chat.clear_text_selection();
                    self.chat.viewport.set_drag(None);
                    // Placing the caret keeps a recalled prompt recalled, so
                    // Down still restores the stashed draft; edits exit.
                    self.input_ui.clear_transient_edit_state();
                    if let Some(index) =
                        self.composer_text_char_index_at(&layout, column, row, /*clamp*/ false)
                    {
                        let index = self.input_ui.buffer().caret_index(index);
                        let double_click = self
                            .input_ui
                            .register_pointer_click(now, column, row, index);
                        self.input_ui
                            .buffer_mut()
                            .pointer_press(index, double_click);
                    } else {
                        self.input_ui.clear_selection();
                        self.input_ui.cancel_pointer_click_sequence();
                    }
                } else if let Some(position) =
                    selection_position(history, history_start, column, row)
                {
                    self.input_ui.clear_selection();
                    self.input_ui.cancel_pointer_click_sequence();
                    self.clear_rail_pointer_state();
                    self.chat.viewport.set_drag(None);
                    // Keep the transcript gutter out of the highlight and the
                    // copied text; trailing gutter spaces are trimmed on copy.
                    self.chat.press(
                        TextSelection::with_leading_gutter(position, TRANSCRIPT_LEADING_GUTTER),
                        card,
                    );
                } else {
                    self.input_ui.clear_selection();
                    self.input_ui.cancel_pointer_click_sequence();
                    self.clear_rail_pointer_state();
                    self.chat.clear_text_selection();
                    self.screen_selection =
                        selection_position_clamped(screen, 0, column, row).map(TextSelection::new);
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                self.input_ui.cancel_pointer_click_sequence();
                self.chat
                    .viewport
                    .update_hover(layout.history_scrollbar, column, row);
                self.clear_rail_pressed();
                if self.chat.viewport.drag().is_some() {
                    self.chat.clear_text_selection();
                    self.clear_hovered_copy_buttons();
                    if let Some(scrollbar) = layout.history_scrollbar {
                        self.chat.viewport.drag_to(scrollbar, row);
                    }
                } else if self.input_ui.selection_dragging() {
                    if let Some(index) =
                        self.composer_text_char_index_at(&layout, column, row, /*clamp*/ true)
                    {
                        self.input_ui.buffer_mut().pointer_drag(index);
                    }
                } else if self.screen_selection.is_some() {
                    if let (Some(selection), Some(position)) = (
                        self.screen_selection.as_mut(),
                        selection_position_clamped(screen, 0, column, row),
                    ) {
                        selection.update(position);
                    }
                } else {
                    self.chat.set_hovered_code_block_copy(copy_line);
                    self.input_ui
                        .set_hovered_composer_copy(composer_copy.is_some());
                    if let (Some(selection), Some(position)) = (
                        self.chat.text_selection_mut().as_mut(),
                        selection_position_clamped(history, history_start, column, row),
                    ) {
                        selection.update(position);
                    }
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let pressed_rail_id = self
                    .agent_rail
                    .pressed_row_id()
                    .or_else(|| self.process_panel.pressed_process_id())
                    .or_else(|| self.workflow_panel.pressed_run_id())
                    .map(str::to_owned);
                let pressed_card = self.chat.take_pressed_card();
                let was_scrollbar_drag = self.chat.viewport.drag().is_some();
                let composer_selecting = self.input_ui.selection_dragging();
                self.chat.viewport.set_drag(None);
                self.chat
                    .viewport
                    .update_hover(layout.history_scrollbar, column, row);
                let released_rail = rail.cloned();
                self.agent_rail.set_pressed(None);
                self.process_panel.set_pressed(None);
                self.workflow_panel.set_pressed(None);
                self.set_rail_hover(released_rail.as_ref());
                let activate_rail = released_rail
                    .filter(|target| pressed_rail_id.as_deref() == Some(target.pointer_id()));
                self.chat.set_hovered_code_block_copy(copy_line);
                self.input_ui
                    .set_hovered_composer_copy(composer_copy.is_some());
                if let Some(target) = activate_rail {
                    self.input_ui.clear_selection();
                    self.chat.clear_text_selection();
                    match target {
                        SessionRailPointer::Agent(AgentRailTarget::Child(child)) => {
                            // Following a session switches sessions, which
                            // only the event loop can do.
                            self.input_ui.request_pointer_action(
                                super::app_state::PointerAction::AttachChild(child),
                            );
                        }
                        SessionRailPointer::Agent(AgentRailTarget::OpenAttachPicker(filter)) => {
                            self.open_attach_picker_on(filter)
                        }
                        SessionRailPointer::Process(target) => {
                            self.activate_process_row(&target);
                        }
                        SessionRailPointer::Workflow(run_id) => {
                            self.workflow_panel.request_watch(run_id);
                        }
                    }
                } else if was_scrollbar_drag {
                    self.fetch_near_top(layout.history_len, usize::from(history.height));
                    self.input_ui.clear_selection();
                    self.chat.clear_text_selection();
                } else if composer_selecting {
                    let index =
                        self.composer_text_char_index_at(&layout, column, row, /*clamp*/ true);
                    self.input_ui.buffer_mut().pointer_release(index);
                } else if let Some(mut selection) = self.chat.text_selection_mut().take() {
                    let release_position =
                        selection_position_clamped(history, history_start, column, row);
                    if let Some(position) = release_position {
                        selection.update(position);
                    }
                    if selection.has_moved() {
                        let selected_lines = selection.selected_line_range();
                        let live_history = self.live_history_layout(settings);
                        let lines = self.history_rows(settings).visible(
                            HistoryLineSlice {
                                start: selected_lines.start,
                                count: selected_lines.len(),
                            },
                            &live_history.lines,
                        );
                        if let Some(text) =
                            self.selected_history_text(selection, &lines, width, &live_history)
                        {
                            self.copy_text(&text, now);
                            *self.chat.text_selection_mut() = Some(selection);
                        }
                    } else if let Some(card) =
                        pressed_card.filter(|pressed| Some(pressed) == card.as_ref())
                    {
                        self.toggle_tool_card(card);
                        self.clamp_history_scroll_for_terminal(terminal)?;
                    }
                } else if let Some(mut selection) = self.screen_selection.take() {
                    if let Some(position) = selection_position_clamped(screen, 0, column, row) {
                        selection.update(position);
                    }
                    if selection.has_moved() {
                        // Bypasses `App::paint`: minimal mode never captures
                        // the mouse, so it has no selection to get here.
                        debug_assert!(!self.terminal_owns_scrollback());
                        // Redraw so the completed frame holds the text the
                        // selection was made over; the terminal's current
                        // buffer is the cleared back buffer after a draw.
                        // The selection is still taken here, so this frame
                        // renders without the REVERSED highlight; the put-back
                        // below restores the highlight for the next frame.
                        let completed = terminal.draw(|frame| self.draw(frame))?;
                        let lines = screen_lines(completed.buffer, screen);
                        if let Some(text) = selection.selected_text(&lines, 0) {
                            self.copy_text(&text, now);
                            self.screen_selection = Some(selection);
                        }
                    }
                }
            }
            MouseEventKind::Moved => {
                self.input_ui.cancel_pointer_click_sequence();
                self.chat
                    .viewport
                    .update_hover(layout.history_scrollbar, column, row);
                self.chat.set_hovered_code_block_copy(copy_line);
                self.input_ui
                    .set_hovered_composer_copy(composer_copy.is_some());
                self.set_rail_hover(rail);
            }
            MouseEventKind::Down(MouseButton::Right) => {
                self.input_ui.cancel_pointer_click_sequence();
                self.paste_clipboard_text();
            }
            MouseEventKind::Down(MouseButton::Middle)
            | MouseEventKind::Up(MouseButton::Right)
            | MouseEventKind::Up(MouseButton::Middle)
            | MouseEventKind::Drag(MouseButton::Right)
            | MouseEventKind::Drag(MouseButton::Middle)
            | MouseEventKind::ScrollLeft
            | MouseEventKind::ScrollRight => {
                self.input_ui.cancel_pointer_click_sequence();
            }
        }
        Ok(())
    }

    fn rail_enabled(&self, target: &SessionRailPointer) -> bool {
        match self.input_ui.composer() {
            ComposerMode::Input if self.message_focused() => {
                !matches!(target, SessionRailPointer::Workflow(_))
                    || self.can_open_workflow_watch_from_rail()
            }
            ComposerMode::Questionnaire(_) | ComposerMode::Approval(_) => matches!(
                target,
                SessionRailPointer::Agent(AgentRailTarget::Child(ChildTarget::Session(_)))
            ),
            _ => false,
        }
    }

    pub(super) fn clear_rail_pointer_state(&mut self) {
        self.agent_rail.clear_pointer_state();
        self.process_panel.clear_pointer_state();
        self.workflow_panel.clear_pointer_state();
    }

    fn clear_rail_pressed(&mut self) {
        self.agent_rail.clear_pressed();
        self.process_panel.clear_pressed();
        self.workflow_panel.clear_pressed();
    }

    fn set_rail_hover(&mut self, target: Option<&SessionRailPointer>) {
        self.workflow_panel.set_hovered(match target {
            Some(SessionRailPointer::Workflow(run_id)) => Some(run_id),
            Some(SessionRailPointer::Agent(_) | SessionRailPointer::Process(_)) | None => None,
        });
        match target {
            Some(SessionRailPointer::Agent(target)) => {
                self.agent_rail.set_hovered(Some(target.pointer_id()));
                self.process_panel.set_hovered(None);
            }
            Some(SessionRailPointer::Process(target)) => {
                self.process_panel
                    .set_hovered(Some(target.process_id.as_str()));
                self.agent_rail.set_hovered(None);
            }
            Some(SessionRailPointer::Workflow(_)) | None => {
                self.agent_rail.set_hovered(None);
                self.process_panel.set_hovered(None);
            }
        }
    }

    fn set_rail_pressed(&mut self, target: Option<&SessionRailPointer>) {
        self.workflow_panel.set_pressed(match target {
            Some(SessionRailPointer::Workflow(run_id)) => Some(run_id),
            Some(SessionRailPointer::Agent(_) | SessionRailPointer::Process(_)) | None => None,
        });
        match target {
            Some(SessionRailPointer::Agent(target)) => {
                self.agent_rail.set_pressed(Some(target.pointer_id()));
                self.process_panel.set_pressed(None);
            }
            Some(SessionRailPointer::Process(target)) => {
                self.process_panel
                    .set_pressed(Some(target.process_id.as_str()));
                self.agent_rail.set_pressed(None);
            }
            Some(SessionRailPointer::Workflow(_)) | None => {
                self.agent_rail.set_pressed(None);
                self.process_panel.set_pressed(None);
            }
        }
    }

    /// Hit-test the composer copy button using the same origin the current screen painted.
    #[cfg(test)]
    pub(super) fn composer_copy_text_at(
        &mut self,
        area: ratatui::layout::Rect,
        column: u16,
        row: u16,
    ) -> Option<String> {
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(area.width, area.height)).unwrap();
        terminal.draw(|frame| self.draw(frame)).unwrap();
        self.input_ui
            .pointer_map()?
            .copy_at(column, row)
            .map(str::to_string)
    }

    pub(super) fn copy_text(&mut self, text: &str, now: Instant) {
        let character_count = text.chars().count();
        self.chat.set_copy_notice(Some(CopyNotice::from_copy_result(
            self.clipboard.copy(text),
            character_count,
            now,
        )));
    }
}
