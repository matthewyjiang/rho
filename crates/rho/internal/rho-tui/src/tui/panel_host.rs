//! Side panels in the window: opening, keys, drawing and the pointer, the
//! same for every panel in [`Panels`](super::panels::Panels).

use std::{any::Any, time::Instant};

use crossterm::event::{KeyEvent, MouseButton, MouseEventKind};
use ratatui::{
    layout::{Position, Rect},
    Frame,
};
use rho_sessions::keybindings::{KeyBinding, Keybindings};
use rho_tui_parts::Hits;

use super::{
    host_view::View,
    panels::{docked, AnyPanel, Dock, HostAction, HostClick, Panel, PanelId, Press},
    pointer_map::PointerMap,
    window::{Area, Focus, Side, Window},
    App,
};

/// An open panel.
pub(super) struct Docked {
    id: PanelId,
    side: Side,
    panel: Box<dyn AnyPanel>,
}

/// Where a panel was drawn. What is clicked in it, the panel keeps.
pub(super) struct DockHits {
    side: Side,
    area: Rect,
    clicks: Hits<HostClick>,
}

impl Side {
    pub(super) const BOTH: [Self; 2] = [Self::Left, Self::Right];

    pub(super) fn toggle(self, keys: &Keybindings) -> Option<&KeyBinding> {
        match self {
            Self::Left => keys.toggle_left_panel.as_ref(),
            Self::Right => keys.toggle_right_panel.as_ref(),
        }
    }

    pub(super) fn toggle_title(self) -> &'static str {
        match self {
            Self::Left => "Toggle left panel",
            Self::Right => "Toggle right panel",
        }
    }
}

impl Docked {
    pub(super) fn area(&self) -> Area {
        match self.side {
            Side::Left => Area::Left,
            Side::Right => Area::Right,
        }
    }

    pub(super) fn takes_lines(&self) -> bool {
        self.panel.view().takes_lines()
    }

    pub(super) fn paste(&mut self, text: &str) {
        self.panel.view_mut().paste(text);
    }
}

impl Window<View> {
    fn dock(&mut self, side: Side) -> Option<&mut Docked> {
        match self.side_mut(side).as_mut()? {
            View::Dock(dock) => Some(dock),
            _ => None,
        }
    }

    fn focused_dock(&mut self) -> Option<&mut Docked> {
        match self.focused_mut() {
            View::Dock(dock) => Some(dock),
            _ => None,
        }
    }

    /// The open panel that is a `P`.
    pub(super) fn docked<P: Panel>(&self) -> Option<&P> {
        [&self.left, &self.right]
            .into_iter()
            .find_map(|view| match view {
                Some(View::Dock(dock)) => (dock.panel.view() as &dyn Any).downcast_ref(),
                _ => None,
            })
    }

    pub(super) fn docked_mut<P: Panel>(&mut self) -> Option<&mut P> {
        [&mut self.left, &mut self.right]
            .into_iter()
            .find_map(|view| match view {
                Some(View::Dock(dock)) => (dock.panel.view_mut() as &mut dyn Any).downcast_mut(),
                _ => None,
            })
    }
}

impl App {
    /// `/background` and the like: opens the panel called `name`, or closes
    /// it.
    pub(super) fn toggle_panel(&mut self, name: &str) {
        let id = self.panels.named(name);
        let side = self.panels.kind(id).side;
        if self.window.dock(side).is_some_and(|dock| dock.id == id) {
            self.close_side(side);
        } else {
            self.open_dock(id);
        }
    }

    pub(super) fn open_panel_as<P: Panel>(&mut self, name: &str, panel: P) {
        self.show_dock(self.panels.named(name), docked(panel));
    }

    fn open_dock(&mut self, id: PanelId) {
        let panel = (self.panels.kind(id).open)(self);
        self.show_dock(id, panel);
    }

    fn show_dock(&mut self, id: PanelId, panel: Box<dyn AnyPanel>) {
        self.flush_pending_paste_burst();
        self.leave_cards();
        self.input_ui.clear_pointer_map();
        let side = self.panels.kind(id).side;
        self.focus_area(side.focus());
        self.window.show(View::Dock(Docked { id, side, panel }));
        self.panels.opened(id);
    }

    pub(super) fn close_side(&mut self, side: Side) {
        let focused = self.window.focus == side.focus();
        drop(self.window.close(side));
        self.input_ui.clear_pointer_map();
        if focused {
            self.resume_after_panel();
        }
        if self.sessions_view_opens.is_none() {
            self.gate_unstarted_session();
        }
    }

    /// Gives the keyboard to `focus`, and tells the panel that loses it.
    fn focus_area(&mut self, focus: Focus) {
        if self.window.focus != focus {
            if let Some(dock) = self.window.focused_dock() {
                dock.panel.view_mut().left();
            }
            self.window.focus = focus;
        }
    }

    /// The keyboard goes back to the chat. A panel with no room beside it
    /// closes.
    pub(super) fn return_to_chat(&mut self) {
        let covers = match self.input_ui.pointer_map() {
            Some(PointerMap::Dock(hits)) => Some(hits.side),
            _ => None,
        };
        if let Some(side) = covers {
            return self.close_side(side);
        }
        self.focus_area(Focus::Main);
        self.resume_after_panel();
    }

    /// The key that opens the panel called `name`, as long as its side shows
    /// it next.
    pub(super) fn panel_key(&self, name: &str) -> Option<String> {
        let id = self.panels.named(name);
        let side = self.panels.kind(id).side;
        let key = side.toggle(&self.info.runtime.keybindings)?;
        (self.panels.next(side) == Some(id)).then(|| key.hint())
    }

    /// Opens a side's last tab, goes to it, or from inside it closes it.
    fn toggle_side(&mut self, side: Side) -> bool {
        if self.window.focus == side.focus() {
            if let Some(dock) = self.window.focused_dock() {
                if !dock.panel.view_mut().holds_text() {
                    self.close_side(side);
                }
                return true;
            }
        }
        if self.input_ui.composer().is_request() {
            self.put_request_aside();
        }
        self.leave_cards();
        if !self.message_focused() && self.window.focused_dock().is_none() {
            return false;
        }
        self.flush_pending_paste_burst();
        self.ctrl_c_streak = 0;
        if self.window.dock(side).is_some() {
            self.focus_area(side.focus());
        } else if let Some(id) = self.panels.next(side) {
            self.open_dock(id);
        }
        true
    }

    /// The toggles, from anywhere in the chat, and every key of the panel
    /// that has the keyboard.
    pub(super) fn handle_dock_key(&mut self, key: KeyEvent) -> bool {
        if self.window.panel().is_some() {
            return false;
        }
        let keys = &self.info.runtime.keybindings;
        let toggles = |side: &Side| side.toggle(keys).is_some_and(|toggle| toggle.matches(key));
        if let Some(side) = Side::BOTH.into_iter().find(toggles) {
            return self.toggle_side(side);
        }
        let Some(dock) = self.window.focused_dock() else {
            return false;
        };
        let (id, side) = (dock.id, dock.side);
        let tabs = self.panels.on(side);
        match dock.panel.key(key, tabs.len()) {
            Press::Done(Some(step)) => step(self),
            Press::Done(None) | Press::Host(HostAction::Keys) => {}
            Press::Host(HostAction::Close) => self.close_side(side),
            Press::Host(HostAction::Chat) => self.return_to_chat(),
            Press::Host(HostAction::Tab(by)) => {
                let at = tabs.iter().position(|(tab, _)| *tab == id).unwrap_or(0);
                let next = (at as isize + by).rem_euclid(tabs.len() as isize);
                let (next, _) = tabs[next as usize];
                self.open_dock(next);
            }
        }
        true
    }

    pub(super) fn draw_dock(
        &mut self,
        frame: &mut Frame<'_>,
        side: Side,
        area: Rect,
        now: Instant,
    ) -> Option<DockHits> {
        if area.is_empty() {
            return None;
        }
        let focused = self.window.focus == side.focus();
        let dock = self.window.dock(side)?;
        let host = Dock {
            tabs: &self.panels.on(side),
            active: dock.id,
            focused,
            pointer: self.last_mouse_position.map(Position::from),
            now,
        };
        let clicks = dock.panel.draw(frame, area, host);
        Some(DockHits { side, area, clicks })
    }

    /// Whether the pointer was on the panel of `hits`, which then has it. A
    /// press elsewhere takes the keyboard from the panel.
    pub(super) fn dock_pointer(
        &mut self,
        hits: &DockHits,
        at: Position,
        kind: MouseEventKind,
    ) -> bool {
        let pressed = kind == MouseEventKind::Down(MouseButton::Left);
        if !hits.area.contains(at) {
            if pressed && self.window.focus == hits.side.focus() {
                self.return_to_chat();
            }
            return false;
        }
        self.clear_hovered_copy_buttons();
        self.clear_rail_pointer_state();
        if pressed {
            self.flush_pending_paste_burst();
            if self.input_ui.composer().is_request() {
                self.put_request_aside();
            }
            self.focus_area(hits.side.focus());
        }
        let Some(dock) = self.window.dock(hits.side) else {
            return true;
        };
        let step = super::HISTORY_MOUSE_SCROLL_LINES as isize;
        match kind {
            MouseEventKind::ScrollUp => dock.panel.scroll(at).by(-step),
            MouseEventKind::ScrollDown => dock.panel.scroll(at).by(step),
            MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left) => {
                self.drag_in_dock(hits.side, at, kind);
            }
            _ if !pressed => {}
            _ => match hits.clicks.at(at) {
                Some(HostClick::Close) => self.close_side(hits.side),
                Some(HostClick::Open(id)) if *id != dock.id => self.open_dock(*id),
                Some(HostClick::Open(_)) => {}
                None => {
                    if let Some(step) = dock.panel.press(at) {
                        step(self);
                    }
                }
            },
        }
        true
    }

    /// A drag or a release after a press on `side`, which has it wherever the
    /// pointer went since.
    pub(super) fn drag_in_dock(&mut self, side: Side, at: Position, kind: MouseEventKind) {
        let Some(dock) = self.window.dock(side) else {
            return;
        };
        if kind == MouseEventKind::Drag(MouseButton::Left) {
            dock.panel.drag(at);
        } else if let Some(text) = dock.panel.release(at) {
            self.copy_text(&text, Instant::now());
        }
    }
}
