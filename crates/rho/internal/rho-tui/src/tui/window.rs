//! The window owns placement and keyboard precedence. A popup can stay open
//! under a whole-window view: leaving a process peek returns to its list.

pub(super) struct Window<V> {
    main: V,
    width: u16,
    guide: Option<u16>,
    pub(super) left: Option<V>,
    pub(super) focus: Focus,
    popup: Option<V>,
    whole: Option<V>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Focus {
    Main,
    Left,
}

pub(super) enum Area {
    Left,
    Main,
    Popup,
    Whole,
}

impl<V> Window<V> {
    pub(super) fn new(main: V) -> Self {
        Self {
            main,
            width: DEFAULT_LEFT,
            guide: None,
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
            Area::Main => self.main = view,
            Area::Popup => {
                self.guide = None;
                self.popup = Some(view)
            }
            Area::Whole => {
                self.guide = None;
                self.whole = Some(view)
            }
        }
    }

    pub(super) fn focused(&self) -> &V {
        self.whole
            .as_ref()
            .or(self.popup.as_ref())
            .or(self.left.as_ref().filter(|_| self.focus == Focus::Left))
            .unwrap_or(&self.main)
    }

    pub(super) fn focused_mut(&mut self) -> &mut V {
        self.whole
            .as_mut()
            .or(self.popup.as_mut())
            .or(self.left.as_mut().filter(|_| self.focus == Focus::Left))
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
// Prompt label, cursor, worktree indicator and gap, two margins and a rule.
const MIN_LEFT: u16 = 11 + 1 + 12 + 2 + 3;
// Two status fields and a gutter at each edge.
const MIN_MAIN: u16 = 2 * 32 + 2;

pub(super) struct Columns {
    pub(super) main: Rect,
    pub(super) left: Rect,
}

impl<V> Window<V> {
    pub(super) fn columns(&self, area: Rect) -> Columns {
        if self.left.is_none()
            || (area.width < DEFAULT_LEFT + MIN_MAIN && self.focus == Focus::Main)
        {
            return Columns {
                main: area,
                left: Rect::default(),
            };
        }
        let (width, main) = if area.width < DEFAULT_LEFT + MIN_MAIN {
            (area.width, area)
        } else {
            let width = self.width.min(area.width - MIN_MAIN);
            (
                width,
                Rect::new(
                    area.x + width + 1,
                    area.y,
                    area.width - width - 2,
                    area.height,
                ),
            )
        };
        Columns {
            main,
            left: Rect::new(area.x, area.y, width, area.height),
        }
    }
}

impl Columns {
    pub(super) fn covers_main(&self) -> bool {
        self.left.width != 0 && self.left.x == self.main.x
    }
}

impl<V> Window<V> {
    pub(super) fn close_left(&mut self) -> Option<V> {
        self.focus = Focus::Main;
        self.guide = None;
        self.left.take()
    }

    // Keep the measured chat width stable until the drag ends.
    pub(super) fn divider(
        &mut self,
        left: Rect,
        screen: Rect,
        kind: MouseEventKind,
        column: u16,
    ) -> bool {
        let Some(max) = screen
            .width
            .checked_sub(MIN_MAIN)
            .filter(|max| *max >= MIN_LEFT)
        else {
            self.guide = None;
            return false;
        };
        let width = column
            .saturating_sub(left.x)
            .saturating_add(1)
            .clamp(MIN_LEFT, max);
        match kind {
            MouseEventKind::Down(MouseButton::Left) if column == left.right() - 1 => {
                self.guide = Some(left.width)
            }
            MouseEventKind::Drag(MouseButton::Left) if self.guide.is_some() => {
                self.guide = Some(width)
            }
            MouseEventKind::Up(MouseButton::Left) if self.guide.take().is_some() => {
                self.width = width
            }
            _ => return false,
        }
        true
    }

    pub(super) fn paint_guide(&self, frame: &mut Frame<'_>, style: Style) {
        if let Some(width) = self.guide {
            let area = frame.area();
            if width > area.width {
                return;
            }
            for y in area.top()..area.bottom() {
                frame.buffer_mut()[(area.x + width - 1, y)]
                    .set_symbol("│")
                    .set_style(style);
            }
        }
    }
}
