use std::time::{Duration, Instant};

use crossterm::event::{MouseButton, MouseEventKind};
use ratatui::style::{Modifier, Style};
use rho_tui_parts::{BarLook, Grab, Scrollbar};

use super::{HistoryScroll, Theme};

impl Theme {
    /// Complete styles: a bar is drawn over cells that have bold text, a
    /// diff's background or a selection, and none of it may show in the bar.
    pub(super) fn scrollbar() -> BarLook {
        let over = |style| Style::reset().patch(Self::surface()).patch(style);
        BarLook {
            thumb: over(Self::accent()),
            lit: over(Self::brand()),
            track: over(Self::dim().add_modifier(Modifier::DIM)),
        }
    }
}

/// Shared history scroll + auto-hide interaction state of its [`Scrollbar`].
///
/// Owned by the main transcript UI and the read-only attach view so both paths
/// share one reveal/drag/hover/clamp policy.
#[derive(Clone, Debug, Default)]
pub(super) struct HistoryScrollChrome {
    scroll: HistoryScroll,
    drag: Option<Grab>,
    visible_until: Option<Instant>,
    hovered: bool,
    /// Content length at the last [`Self::clamp`], so a manual position past
    /// the end can tell content that shrank from a viewport that grew.
    clamped_content_len: usize,
}

impl HistoryScrollChrome {
    pub(super) fn scroll(&self) -> HistoryScroll {
        self.scroll
    }

    pub(super) fn drag(&self) -> Option<Grab> {
        self.drag
    }

    pub(super) fn set_drag(&mut self, drag: Option<Grab>) {
        self.drag = drag;
    }

    pub(super) fn hovered(&self) -> bool {
        self.hovered
    }

    pub(super) fn visible_until(&self) -> Option<Instant> {
        self.visible_until
    }

    pub(super) fn reveal(&mut self, now: Instant, duration: Duration) {
        self.visible_until = Some(now + duration);
    }

    pub(super) fn hide(&mut self) {
        self.drag = None;
        self.visible_until = None;
        self.hovered = false;
    }

    pub(super) fn should_render(&self, now: Instant) -> bool {
        self.drag.is_some()
            || self.hovered
            || self
                .visible_until
                .is_some_and(|visible_until| now < visible_until)
    }

    pub(super) fn visible_start(&self, content_len: usize, viewport_len: usize) -> usize {
        let max_start = content_len.saturating_sub(viewport_len);
        match self.scroll {
            HistoryScroll::Bottom => max_start,
            HistoryScroll::Top => 0,
            HistoryScroll::Manual { top_line } => top_line.min(max_start),
        }
    }

    pub(super) fn scroll_to_bottom(&mut self) {
        self.scroll = HistoryScroll::Bottom;
        self.hide();
    }

    /// Return to a position saved earlier, such as when transcript search is
    /// cancelled. Rendering clamps a stale top line to the current content.
    pub(super) fn restore(&mut self, scroll: HistoryScroll) {
        match scroll {
            HistoryScroll::Bottom => self.scroll_to_bottom(),
            HistoryScroll::Top | HistoryScroll::Manual { .. } => {
                self.scroll = scroll;
                self.drag = None;
            }
        }
    }

    /// Moves the view by `view` after `rows` came in above, or went.
    pub(super) fn move_rows(&mut self, rows: isize, view: isize) {
        self.scroll = self.scroll.moved(view);
        // Not rows that shrank or grew, as `clamp` would take them for.
        self.clamped_content_len = self.clamped_content_len.saturating_add_signed(rows);
    }

    pub(super) fn scroll_by(&mut self, content_len: usize, viewport_len: usize, delta: isize) {
        let max_start = content_len.saturating_sub(viewport_len);
        let next = self
            .visible_start(content_len, viewport_len)
            .saturating_add_signed(delta)
            .min(max_start);
        self.set_top_line(content_len, viewport_len, next);
    }

    pub(super) fn set_top_line(
        &mut self,
        content_len: usize,
        viewport_len: usize,
        top_line: usize,
    ) {
        self.scroll = scroll_state_for_top_line(content_len, viewport_len, top_line);
        if matches!(self.scroll, HistoryScroll::Bottom) {
            self.hide();
        } else {
            self.drag = None;
        }
    }

    /// Pin a top line for document-style reading.
    ///
    /// Unlike [`Self::set_top_line`], a top-of-document position stays top-anchored
    /// even when the content currently fits in the viewport. That keeps resize from
    /// flipping a short finished answer to bottom-stickiness.
    ///
    /// Does not clear drag/hover chrome; callers that change position from the
    /// keyboard should clear drag themselves if needed.
    pub(super) fn pin_top_line(
        &mut self,
        content_len: usize,
        viewport_len: usize,
        top_line: usize,
    ) {
        let max_start = content_len.saturating_sub(viewport_len);
        let top_line = top_line.min(max_start);
        self.scroll = if top_line == 0 {
            HistoryScroll::Manual { top_line: 0 }
        } else if top_line >= max_start {
            HistoryScroll::Bottom
        } else {
            HistoryScroll::Manual { top_line }
        };
    }

    /// Hold `top_line` even when it is the last screenful: unlike
    /// [`Self::set_top_line`], appended rows do not scroll it away. Used to
    /// keep a focused search hit or a shifted reading position in place.
    pub(super) fn hold_top_line(
        &mut self,
        content_len: usize,
        viewport_len: usize,
        top_line: usize,
    ) {
        let max_start = content_len.saturating_sub(viewport_len);
        self.scroll = HistoryScroll::Manual {
            top_line: top_line.min(max_start),
        };
        self.drag = None;
    }

    /// Keep a manual position legal. When content shrank under the pinned top
    /// line, follow the bottom again. When only the viewport grew, such as the
    /// bottom-follow activity inset or a pending band going away, stay manual
    /// at the new last screenful so a held position (see
    /// [`Self::hold_top_line`]) does not resume following.
    pub(super) fn clamp(&mut self, content_len: usize, viewport_len: usize) {
        let shrank = content_len < self.clamped_content_len;
        self.clamped_content_len = content_len;
        let max_start = content_len.saturating_sub(viewport_len);
        match self.scroll {
            HistoryScroll::Bottom => self.drag = None,
            HistoryScroll::Top => {}
            HistoryScroll::Manual { top_line } if top_line > max_start && shrank => {
                self.scroll = HistoryScroll::Bottom;
                self.hide();
            }
            HistoryScroll::Manual { top_line } if top_line > max_start => {
                self.scroll = HistoryScroll::Manual {
                    top_line: max_start,
                };
            }
            HistoryScroll::Manual { .. } => {}
        }
    }

    pub(super) fn update_hover(&mut self, scrollbar: Option<Scrollbar>, column: u16, row: u16) {
        self.hovered = scrollbar.is_some_and(|scrollbar| scrollbar.contains((column, row).into()));
    }

    pub(super) fn begin_scrollbar_drag(
        &mut self,
        scrollbar: Scrollbar,
        row: u16,
        now: Instant,
        reveal_duration: Duration,
    ) {
        self.reveal(now, reveal_duration);
        self.drag = Some(scrollbar.grab(row));
        self.drag_to(scrollbar, row);
    }

    pub(super) fn drag_to(&mut self, scrollbar: Scrollbar, row: u16) {
        if let Some(drag) = self.drag {
            let top_line = scrollbar.top_at(row, drag);
            self.scroll = if top_line >= scrollbar.last_top() {
                HistoryScroll::Bottom
            } else {
                HistoryScroll::Manual { top_line }
            };
        }
    }
}

/// Inputs for scrollbar-only mouse handling (attach view).
pub(super) struct ScrollbarMouseInput {
    pub(super) now: Instant,
    pub(super) reveal_duration: Duration,
    pub(super) scrollbar: Option<Scrollbar>,
    pub(super) content_len: usize,
    pub(super) viewport_len: usize,
    pub(super) wheel_lines: usize,
}

impl HistoryScrollChrome {
    /// Scrollbar-only mouse handling used by the read-only attach view.
    pub(super) fn handle_scrollbar_mouse(
        &mut self,
        kind: MouseEventKind,
        column: u16,
        row: u16,
        input: ScrollbarMouseInput,
    ) {
        let ScrollbarMouseInput {
            now,
            reveal_duration,
            scrollbar,
            content_len,
            viewport_len,
            wheel_lines,
        } = input;
        match kind {
            MouseEventKind::ScrollUp => {
                self.scroll_by(content_len, viewport_len, -(wheel_lines as isize));
                if !matches!(self.scroll, HistoryScroll::Bottom) {
                    self.reveal(now, reveal_duration);
                }
            }
            MouseEventKind::ScrollDown => {
                self.scroll_by(content_len, viewport_len, wheel_lines as isize);
                if !matches!(self.scroll, HistoryScroll::Bottom) {
                    self.reveal(now, reveal_duration);
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let hit = scrollbar
                    .filter(|scrollbar| scrollbar.contains((column, row).into()))
                    .filter(|_| self.should_render(now));
                self.update_hover(scrollbar, column, row);
                if let Some(scrollbar) = hit {
                    self.begin_scrollbar_drag(scrollbar, row, now, reveal_duration);
                } else {
                    self.drag = None;
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                self.update_hover(scrollbar, column, row);
                if let Some(scrollbar) = scrollbar {
                    self.drag_to(scrollbar, row);
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                self.drag = None;
                self.update_hover(scrollbar, column, row);
            }
            MouseEventKind::Moved => {
                self.update_hover(scrollbar, column, row);
            }
            _ => {}
        }
    }
}

pub(super) fn scroll_state_for_top_line(
    content_len: usize,
    viewport_len: usize,
    top_line: usize,
) -> HistoryScroll {
    let max_top_line = content_len.saturating_sub(viewport_len);
    let top_line = top_line.min(max_top_line);
    if top_line >= max_top_line {
        HistoryScroll::Bottom
    } else {
        HistoryScroll::Manual { top_line }
    }
}

#[cfg(test)]
#[path = "scrollbar_tests.rs"]
mod tests;
