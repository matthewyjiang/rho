//! An open request drawn above the message box, so a draft and what is
//! asked are on screen together. Without a draft the request takes the
//! message box's rows instead ([`super::view_composer`]).

use std::time::Instant;

use crossterm::event::MouseEventKind;
use ratatui::{
    layout::{Position, Rect},
    text::Line,
    widgets::Paragraph,
    Frame,
};

use super::{
    composer_pointer::lift_hovered_hit,
    divider::{labeled_divider_line, DividerCaption},
    frame_context::FrameContext,
    palette::PaletteFrame,
    questionnaire::QuestionScroll,
    request_focus::RequestKeys,
    screen_layout::{visible_composer_start, ScreenLayout},
    view_composer::ComposerFrame,
    App, ComposerMode, Theme, HISTORY_MOUSE_SCROLL_LINES,
};

/// Rows of a screen a request leaves to what is around it: history, the
/// dividers and the statusline.
pub(super) const REQUEST_FRAME_ROWS: usize = 6;

/// Rows of a long draft that stay on screen under a request: enough to
/// recognize it by, and the rest scrolls with its cursor.
pub(super) const MESSAGE_FLOOR_ROWS: usize = 3;

/// The caption that says how to give the request the keyboard.
const TO_REQUEST: &str = "Tab answer";
/// The caption that says how to give the message box the keyboard back.
pub(super) const TO_MESSAGE: &str = "Tab message";

/// Rows the band wants for `request`: its divider, then its lines.
pub(super) fn desired_rows(request: Option<&ComposerFrame>) -> usize {
    request.map_or(0, |request| request.lines.len() + 1)
}

/// The request's first line painted into `height` rows: its cursor stays
/// in view, and otherwise it shows from the top.
pub(super) fn first_visible_line(request: &ComposerFrame, height: usize) -> usize {
    visible_composer_start(
        usize::from(request.cursor.y),
        request.lines.len(),
        height,
        /*current_start*/ 0,
    )
}

/// A screen `height` rows high without those a request has only beside a
/// message of `message_rows`: the message's, and the divider between them.
fn viewport_beside(message_rows: usize, height: usize) -> usize {
    height.saturating_sub(message_rows.min(MESSAGE_FLOOR_ROWS) + 1)
}

impl App {
    /// The request to draw above the message box, for a screen `height`
    /// rows high where the message has `message_rows`.
    pub(super) fn request_band_frame(
        &self,
        width: usize,
        height: usize,
        message_rows: usize,
    ) -> Option<ComposerFrame> {
        if !self.request_band_visible() {
            return None;
        }
        let request = self.input_ui.request_above_message()?;
        self.request_frame(request, width, viewport_beside(message_rows, height))
    }

    /// The viewport height the open request sizes its rows by, on a screen
    /// of `width` and `height`.
    pub(super) fn request_viewport_height(&mut self, width: usize, height: usize) -> usize {
        if !self.input_ui.message_below_request() {
            return self.viewport_under_rails(height);
        }
        let text_rows = self.composer_frame(width, height).lines.len();
        viewport_beside(text_rows + self.attachment_rows(width), height)
    }

    /// A screen `height` rows high without those of the rails, which come
    /// before a request in the message box's place.
    pub(super) fn viewport_under_rails(&self, height: usize) -> usize {
        height
            .saturating_sub(self.pending_input_height())
            .saturating_sub(self.agent_rail.desired_height())
            .saturating_sub(self.process_panel.desired_height())
            .saturating_sub(self.workflow_panel.desired_height())
    }

    /// Scroll a long prompt or plan only when the pointer is over the request.
    pub(super) fn scroll_request_preview(
        &mut self,
        kind: MouseEventKind,
        ctx: &super::pointer_map::SessionHits,
        pointer: Position,
    ) -> bool {
        let rows = HISTORY_MOUSE_SCROLL_LINES as isize;
        let rows = match kind {
            MouseEventKind::ScrollUp => -rows,
            MouseEventKind::ScrollDown => rows,
            _ => return false,
        };
        let area = match ctx.request_above {
            true => ctx.layout.request,
            false if self.input_ui.composer().is_request() => ctx.layout.composer,
            false => return false,
        };
        if !area.contains(pointer) {
            return false;
        }
        match self.input_ui.request_or_composer_mut() {
            ComposerMode::Questionnaire(form) => form.scroll_preview(QuestionScroll::Rows(rows)),
            _ => false,
        }
    }

    pub(super) fn request_divider_line(
        &self,
        width: usize,
        palette: &PaletteFrame,
    ) -> Line<'static> {
        let (caption, style) = match self.input_ui.request_keys(Instant::now()) {
            // `Tab` completes paths in shell mode, and the row of a palette.
            RequestKeys::InMessage
                if self.message_focused()
                    && (self.input_ui.shell_mode().is_some() || !palette.lines.is_empty()) =>
            {
                (Vec::new(), Theme::dim())
            }
            RequestKeys::InMessage => (vec![TO_REQUEST.to_owned()], Theme::dim()),
            RequestKeys::Held { .. } => (Vec::new(), Theme::dim()),
            RequestKeys::Active | RequestKeys::AboveMessage => (Vec::new(), Theme::input_prompt()),
        };
        labeled_divider_line(
            DividerCaption::new(caption, Theme::input_prompt()),
            /*right*/ None,
            style,
            width,
        )
    }

    pub(super) fn draw_request_band(
        &mut self,
        frame: &mut Frame<'_>,
        layout: &ScreenLayout,
        palette: &PaletteFrame,
        request: &mut ComposerFrame,
    ) {
        if layout.request.height == 0 {
            return;
        }
        let width = usize::from(layout.request.width);
        let height = usize::from(layout.request.height);
        let start = layout.request_start;
        self.retain_composer_window(request, start..start + height);
        frame.render_widget(
            Paragraph::new(self.request_divider_line(width, palette)),
            layout.request_divider,
        );
        let lines: Vec<_> = std::mem::take(&mut request.lines)
            .into_iter()
            .skip(start)
            .take(height)
            .collect();
        frame.render_widget(Paragraph::new(lines), layout.request);
        lift_hovered_hit(
            frame.buffer_mut(),
            &request.choice_hits,
            layout.request,
            start,
            self.last_mouse_position,
        );
    }

    /// Where the text cursor goes: in the request above a message while that
    /// has the keyboard, else in the composer.
    pub(super) fn text_caret(&self, ctx: &FrameContext) -> TextCaret {
        match &ctx.request {
            Some(request) if self.input_ui.composer().is_request() => TextCaret {
                area: ctx.layout.request,
                start: ctx.layout.request_start,
                position: request.cursor,
            },
            Some(_) | None => TextCaret {
                area: ctx.layout.composer,
                start: ctx.layout.composer_start,
                position: ctx.composer.cursor,
            },
        }
    }
}

/// The text cursor of the field that has the keyboard.
#[derive(Clone, Copy)]
pub(super) struct TextCaret {
    /// Where the field's lines are painted, from line `start`.
    area: Rect,
    start: usize,
    /// Among all of the field's lines.
    position: Position,
}

impl TextCaret {
    /// Puts the terminal's cursor there; nowhere when the field has no rows,
    /// so it never parks on foreign chrome.
    pub(super) fn place(self, frame: &mut Frame<'_>) {
        let Self {
            area,
            start,
            position,
        } = self;
        if area.height == 0 {
            return;
        }
        let column = position.x.min(area.width.max(1).saturating_sub(1));
        let row = position
            .y
            .saturating_sub(start as u16)
            .min(area.height.saturating_sub(1));
        frame.set_cursor_position(Position {
            x: area.x.saturating_add(column),
            y: area.y.saturating_add(row),
        });
    }
}
