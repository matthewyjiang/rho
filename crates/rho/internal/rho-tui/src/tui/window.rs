//! The window owns placement and keyboard precedence. A popup can stay open
//! under a whole-window view: leaving a process peek returns to its list.

pub(super) struct Window<V> {
    main: V,
    left_width: u16,
    right_width: u16,
    capture: Option<Capture>,
    pub(super) right: Option<V>,
    pub(super) left: Option<V>,
    pub(super) focus: Focus,
    popup: Option<V>,
    whole: Option<V>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Focus {
    Main,
    Left,
    Right,
}

pub(super) enum Area {
    Left,
    Right,
    Main,
    Popup,
    Whole,
}

impl<V> Window<V> {
    pub(super) fn new(main: V) -> Self {
        Self {
            main,
            left_width: DEFAULT_LEFT,
            right_width: DEFAULT_RIGHT,
            right: None,
            capture: None,
            left: None,
            focus: Focus::Main,
            popup: None,
            whole: None,
        }
    }

    pub(super) fn open(&mut self, area: Area, view: V) {
        match area {
            Area::Left => {
                self.left = Some(view);
                self.focus = Focus::Left;
            }
            Area::Right => {
                self.right = Some(view);
                self.focus = Focus::Right;
            }
            Area::Main => self.main = view,
            Area::Popup => {
                self.capture = None;
                self.popup = Some(view)
            }
            Area::Whole => {
                self.capture = None;
                self.whole = Some(view)
            }
        }
    }

    pub(super) fn focused(&self) -> &V {
        self.whole
            .as_ref()
            .or(self.popup.as_ref())
            .or(self.left.as_ref().filter(|_| self.focus == Focus::Left))
            .or(self.right.as_ref().filter(|_| self.focus == Focus::Right))
            .unwrap_or(&self.main)
    }

    pub(super) fn focused_mut(&mut self) -> &mut V {
        self.whole
            .as_mut()
            .or(self.popup.as_mut())
            .or(self.left.as_mut().filter(|_| self.focus == Focus::Left))
            .or(self.right.as_mut().filter(|_| self.focus == Focus::Right))
            .unwrap_or(&mut self.main)
    }

    pub(super) fn popup(&self) -> Option<&V> {
        self.popup.as_ref()
    }
    pub(super) fn popup_mut(&mut self) -> Option<&mut V> {
        self.popup.as_mut()
    }
    pub(super) fn take_popup(&mut self) -> Option<V> {
        self.popup.take()
    }
    pub(super) fn close_whole(&mut self) {
        self.whole = None;
    }
}

use crossterm::event::{MouseButton, MouseEventKind};
use ratatui::{layout::Rect, style::Style, Frame};

// Margins, padding, marker and gap, a 20-cell title, gap, six-cell badge and rule.
const DEFAULT_LEFT: u16 = 34;
// The prompt and worktree hints take 29 cells; both must stay visible.
const MIN_LEFT: u16 = 29 + 2 + 1;
// The approved 148-column layout: 34 for Sessions, 64 for chat, 50 for a panel.
const DEFAULT_RIGHT: u16 = 50;
// At 100 columns the compact tab strip and the 38-cell PR footer fit in
// 44 columns including the divider and padding. The rest belongs to chat.
const MIN_RIGHT: u16 = 44;
const MIN_CHAT: u16 = 100 - MIN_RIGHT;
const MIN_MAIN: u16 = 2 * 32 + 2;

#[derive(Clone, Copy)]
enum Side {
    Left,
    Right,
}

#[derive(Clone, Copy)]
enum Capture {
    Main,
    Divider(Side, u16),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Route {
    HitTest,
    Main,
    Handled,
}

pub(super) struct Columns {
    pub(super) main: Rect,
    pub(super) left: Rect,
    pub(super) right: Rect,
}

impl Columns {
    pub(super) fn covers_main(&self) -> bool {
        self.left == self.main || self.right == self.main
    }
}

impl<V> Window<V> {
    pub(super) fn columns(&self, area: Rect) -> Columns {
        let mut cols = Columns {
            main: area,
            left: Rect::default(),
            right: Rect::default(),
        };
        if self.left.is_none() && self.right.is_none() {
            return cols;
        }
        if area.width < DEFAULT_LEFT + MIN_MAIN {
            match self.focus {
                Focus::Left => cols.left = area,
                Focus::Right => cols.right = area,
                Focus::Main => {}
            }
            return cols;
        }
        let both = area.width >= DEFAULT_LEFT + MIN_CHAT + MIN_RIGHT;
        let show_left =
            self.left.is_some() && (both || self.right.is_none() || self.focus == Focus::Left);
        let show_right = self.right.is_some() && (both || !show_left);
        let left = if show_left {
            let reserve = if show_right {
                MIN_CHAT + MIN_RIGHT
            } else {
                MIN_MAIN
            };
            self.left_width.min(area.width - reserve)
        } else {
            0
        };
        let right = if show_right {
            self.right_width.min(area.width - left - MIN_CHAT)
        } else {
            0
        };
        cols.left = Rect::new(area.x, area.y, left, area.height);
        cols.right = Rect::new(area.right() - right, area.y, right, area.height);
        if show_left || show_right {
            cols.main = Rect::new(
                area.x + left + 1,
                area.y,
                area.width - left - right - 2,
                area.height,
            );
        }
        cols
    }

    pub(super) fn close_left(&mut self) -> Option<V> {
        if self.focus == Focus::Left {
            self.focus = Focus::Main;
        }
        self.capture = None;
        self.left.take()
    }

    /// Docks act on press. Chat and divider drags own every event through release.
    pub(super) fn route(&mut self, cols: &Columns, kind: MouseEventKind, column: u16) -> Route {
        if cols.covers_main() {
            self.capture = None;
            return Route::HitTest;
        }
        let side = match kind {
            MouseEventKind::Down(MouseButton::Left)
                if !cols.left.is_empty() && column == cols.left.right() - 1 =>
            {
                Side::Left
            }
            MouseEventKind::Down(MouseButton::Left)
                if !cols.right.is_empty() && column == cols.right.x =>
            {
                Side::Right
            }
            MouseEventKind::Down(MouseButton::Left) => {
                self.capture = ((cols.left.is_empty() || column >= cols.left.right())
                    && (cols.right.is_empty() || column < cols.right.x))
                    .then_some(Capture::Main);
                return Route::HitTest;
            }
            MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left) => {
                let capture = if kind == MouseEventKind::Up(MouseButton::Left) {
                    self.capture.take()
                } else {
                    self.capture
                };
                match capture {
                    Some(Capture::Divider(side, _)) => side,
                    Some(Capture::Main) => return Route::Main,
                    None => return Route::Handled,
                }
            }
            _ => return Route::HitTest,
        };
        let (width, guide, saved) = match side {
            Side::Left if !cols.left.is_empty() => {
                let min = if cols.right.is_empty() {
                    MIN_MAIN
                } else {
                    MIN_CHAT
                };
                let max = cols.right.x - cols.left.x - min;
                let width = column
                    .saturating_sub(cols.left.x)
                    .saturating_add(1)
                    .clamp(MIN_LEFT, max);
                (width, cols.left.x + width - 1, &mut self.left_width)
            }
            Side::Right if !cols.right.is_empty() => {
                let max = cols.right.right() - cols.left.right() - MIN_CHAT;
                let width = cols
                    .right
                    .right()
                    .saturating_sub(column)
                    .clamp(MIN_RIGHT, max);
                (width, cols.right.right() - width, &mut self.right_width)
            }
            Side::Left | Side::Right => {
                self.capture = None;
                return Route::HitTest;
            }
        };
        if kind == MouseEventKind::Up(MouseButton::Left) {
            *saved = width;
            self.capture = None;
        } else {
            self.capture = Some(Capture::Divider(side, guide));
        }
        Route::Handled
    }

    pub(super) fn paint_guide(&self, frame: &mut Frame<'_>, style: Style) {
        if let Some(Capture::Divider(_, x)) = self.capture {
            let area = frame.area();
            if x < area.left() || x >= area.right() {
                return;
            }
            for y in area.top()..area.bottom() {
                frame.buffer_mut()[(x, y)].set_symbol("│").set_style(style);
            }
        }
    }
}

#[cfg(test)]
#[path = "window_tests.rs"]
mod tests;
