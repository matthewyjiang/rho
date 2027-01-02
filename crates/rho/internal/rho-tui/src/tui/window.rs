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
use rho_sessions::keybindings::{KeyBinding, Keybindings};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Side {
    Left,
    Right,
}

impl Side {
    pub(super) fn focus(self) -> Focus {
        match self {
            Self::Left => Focus::Left,
            Self::Right => Focus::Right,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Resize {
    Narrow,
    Widen,
}

impl Resize {
    pub(super) fn bindings(keys: &Keybindings) -> impl Iterator<Item = (&KeyBinding, Self)> {
        [
            (&keys.narrow_panel, Self::Narrow),
            (&keys.widen_panel, Self::Widen),
        ]
        .into_iter()
        .filter_map(|(binding, change)| Some((binding.as_ref()?, change)))
    }
}

#[derive(Clone, Copy)]
enum Capture {
    Main,
    Side(Side),
    Divider(Side, u16),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Route {
    HitTest,
    Main,
    /// The panel on this side, wherever the pointer is.
    Side(Side),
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

    pub(super) fn side_mut(&mut self, side: Side) -> &mut Option<V> {
        match side {
            Side::Left => &mut self.left,
            Side::Right => &mut self.right,
        }
    }

    pub(super) fn close(&mut self, side: Side) -> Option<V> {
        if self.focus == side.focus() {
            self.focus = Focus::Main;
        }
        self.capture = None;
        self.side_mut(side).take()
    }

    pub(super) fn resize_focused(&mut self, area: Rect, change: Resize) {
        let cols = self.columns(area);
        if cols.covers_main() || self.capture.is_some() {
            return;
        }
        let side = match self.focus {
            Focus::Left => Side::Left,
            Focus::Right => Side::Right,
            Focus::Main => return,
        };
        let Some((pane, limits, saved)) = self.width_limits(&cols, side) else {
            return;
        };
        let step = match change {
            Resize::Narrow => -4,
            Resize::Widen => 4,
        };
        let width = pane
            .width
            .saturating_add_signed(step)
            .clamp(*limits.start(), *limits.end());
        if width != pane.width {
            *saved = width;
        }
    }

    fn width_limits(
        &mut self,
        cols: &Columns,
        side: Side,
    ) -> Option<(Rect, std::ops::RangeInclusive<u16>, &mut u16)> {
        match side {
            Side::Left if !cols.left.is_empty() => {
                let min = if cols.right.is_empty() {
                    MIN_MAIN
                } else {
                    MIN_CHAT
                };
                let max = cols.right.x - cols.left.x - min;
                Some((cols.left, MIN_LEFT..=max, &mut self.left_width))
            }
            Side::Right if !cols.right.is_empty() => {
                let max = cols.right.right() - cols.left.right() - MIN_CHAT;
                Some((cols.right, MIN_RIGHT..=max, &mut self.right_width))
            }
            Side::Left | Side::Right => None,
        }
    }

    /// What a press was on owns every event through the release.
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
                self.capture = Some(if column < cols.left.right() {
                    Capture::Side(Side::Left)
                } else if !cols.right.is_empty() && column >= cols.right.x {
                    Capture::Side(Side::Right)
                } else {
                    Capture::Main
                });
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
                    Some(Capture::Side(side)) => return Route::Side(side),
                    None => return Route::Handled,
                }
            }
            _ => return Route::HitTest,
        };
        let Some((pane, limits, saved)) = self.width_limits(cols, side) else {
            self.capture = None;
            return Route::HitTest;
        };
        let width = match side {
            Side::Left => column.saturating_sub(pane.x).saturating_add(1),
            Side::Right => pane.right().saturating_sub(column),
        }
        .clamp(*limits.start(), *limits.end());
        let guide = match side {
            Side::Left => pane.x + width - 1,
            Side::Right => pane.right() - width,
        };
        if kind == MouseEventKind::Up(MouseButton::Left) {
            if width != pane.width {
                *saved = width;
            }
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
