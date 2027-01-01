//! One active view. Switching tabs drops its local controls, never the
//! session's checklist, background work, or message draft.
use super::{
    background_view::BackgroundView,
    daemon_background::WorkId,
    host_view::View,
    overlay_panel::{classify_panel_key, PanelKey, PanelScrollTarget},
    pointer_map::PointerMap,
    todo_view::TodoView,
    window::{Focus, Window},
    App, Theme,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::{
    layout::{Position, Rect},
    style::Modifier,
    text::{Line, Span},
    Frame,
};
use rho_tui_parts::{Hits, Pane, Scroll};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tab {
    Background,
    Todo,
}

pub(super) enum Dock {
    Background(Box<BackgroundView>),
    Todo(TodoView),
}

pub(super) enum Target {
    Close,
    Work(WorkId),
}

pub(super) struct DockHits {
    pub(super) area: Rect,
    body: Rect,
    active: Tab,
    tabs: Hits<Tab>,
    targets: Hits<Target>,
}

impl Window<View> {
    pub(super) fn right(&self) -> Option<&Dock> {
        let View::Right(dock) = self.right.as_ref()? else {
            return None;
        };
        Some(dock)
    }
    pub(super) fn right_mut(&mut self) -> Option<&mut Dock> {
        let View::Right(dock) = self.right.as_mut()? else {
            return None;
        };
        Some(dock)
    }
}

pub(super) const TAB_HINTS: &str = "←→ tab  q close  Esc chat";

impl Dock {
    fn tab(&self) -> Tab {
        match self {
            Self::Background(_) => Tab::Background,
            Self::Todo(_) => Tab::Todo,
        }
    }
    fn scroll(&mut self) -> &mut Scroll {
        match self {
            Self::Background(view) => &mut view.scroll,
            Self::Todo(view) => &mut view.scroll,
        }
    }
}

impl App {
    pub(super) fn toggle_right(&mut self, tab: Tab) {
        if self.window.right().is_some_and(|view| view.tab() == tab) {
            self.close_right();
        } else {
            self.open_right(tab);
        }
    }

    pub(super) fn toggle_right_shortcut(&mut self) {
        if self.window.right().is_some() {
            self.close_right();
        } else {
            self.open_right(Tab::Background);
        }
    }

    fn open_right(&mut self, tab: Tab) {
        self.flush_pending_paste_burst();
        self.leave_cards();
        self.input_ui.clear_pointer_map();
        let dock = match tab {
            Tab::Background => Dock::Background(Box::default()),
            Tab::Todo => Dock::Todo(TodoView::default()),
        };
        self.window.show(View::Right(dock));
        if tab == Tab::Background {
            self.read_ended_background();
            self.refresh_background_view();
        }
    }

    pub(super) fn close_right(&mut self) {
        self.window.right = None;
        if self.window.focus == Focus::Right {
            self.return_to_chat();
        }
        self.input_ui.clear_pointer_map();
    }

    pub(super) fn draw_right(&mut self, frame: &mut Frame<'_>, area: Rect) -> Option<DockHits> {
        if area.is_empty() {
            return None;
        }
        let focused = self.window.focus == Focus::Right;
        let view = self.window.right_mut()?;
        let pointer = self.last_mouse_position.map(Position::from);
        let mut pane = Pane::draw(
            frame,
            area,
            Theme::surface(),
            Theme::dim().add_modifier(Modifier::DIM),
            pointer,
        );
        let mut targets = Hits::default();
        let mut tabs = Hits::default();
        let active = view.tab();
        if let Some(header) = pane.action(
            frame,
            Span::styled("×", Theme::dim()),
            Some((&mut targets, Target::Close)),
        ) {
            let titles =
                [(Tab::Background, "Background"), (Tab::Todo, "Todo")].map(|(tab, name)| {
                    let style = if active == tab {
                        Theme::list_selection().patch(Theme::text_strong())
                    } else {
                        Theme::dim()
                    };
                    (tab, Span::styled(name, style))
                });
            pane.tabs(frame, header, &titles, active, &mut tabs);
        }
        let mut footer = match view {
            Dock::Background(background) => background.pinned_lines(usize::from(pane.body.width)),
            Dock::Todo(_) => Vec::new(),
        };
        if focused {
            let hints = match view {
                Dock::Background(background) => background.footer(),
                Dock::Todo(_) => TAB_HINTS.to_owned(),
            };

            footer.push(Line::styled(format!(" {hints}"), Theme::dim()));
        }
        pane.footer(frame, footer);
        match view {
            Dock::Background(view) => view.draw(frame, &pane, &mut targets),
            Dock::Todo(view) => view.draw(frame, &pane, self.todo_list.as_ref()),
        }
        Some(DockHits {
            area,
            body: pane.body,
            active,
            tabs,
            targets,
        })
    }

    pub(super) fn handle_right_key(&mut self, key: KeyEvent) -> bool {
        let View::Right(view) = self.window.focused() else {
            return false;
        };
        let active = view.tab();
        if self.info.runtime.keybindings.open_background_matches(key)
            || (key.modifiers.is_empty() && key.code == KeyCode::Char('q'))
        {
            self.close_right();
            return true;
        }
        if key.modifiers == KeyModifiers::NONE && matches!(key.code, KeyCode::Left | KeyCode::Right)
        {
            self.open_right(match active {
                Tab::Background => Tab::Todo,
                Tab::Todo => Tab::Background,
            });
            return true;
        }
        if self.background_view_mut().is_some_and(|view| view.key(key)) {
            self.act_on_background_view();
            return true;
        }
        let map = self.input_ui.pointer_map();
        match classify_panel_key(key) {
            PanelKey::Close
                if key.code != KeyCode::Esc || matches!(map, Some(PointerMap::Right(_))) =>
            {
                self.close_right()
            }
            PanelKey::Close => self.return_to_chat(),
            PanelKey::Passthrough => return false,
            PanelKey::Scroll(target) => {
                let delta = match target {
                    PanelScrollTarget::Delta(by) => by,
                    PanelScrollTarget::Page(by) => {
                        by * map
                            .as_ref()
                            .and_then(PointerMap::right)
                            .map_or(1, |hits| hits.body.height as isize)
                    }
                    PanelScrollTarget::Absolute(_) => isize::MIN,
                    PanelScrollTarget::End => isize::MAX,
                };
                if let Some(view) = self.window.right_mut() {
                    view.scroll().by(delta);
                }
            }
            PanelKey::Swallow => {}
        }
        true
    }

    pub(super) fn right_pointer(&mut self, hits: &DockHits, at: Position, kind: MouseEventKind) {
        if self.window.right().map(Dock::tab) != Some(hits.active) {
            return;
        }
        match kind {
            MouseEventKind::Down(MouseButton::Left) => {
                self.flush_pending_paste_burst();
                if self.input_ui.composer().is_request() {
                    self.put_request_aside();
                }
                self.window.focus = Focus::Right;
                if let Some(tab) = hits.tabs.at(at) {
                    if *tab != hits.active {
                        self.open_right(*tab);
                    }
                } else if let Some(target) = hits.targets.at(at) {
                    match target {
                        Target::Close => self.close_right(),
                        Target::Work(id) => self.click_work(id),
                    }
                }
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let step = super::HISTORY_MOUSE_SCROLL_LINES as isize;
                if let Some(view) = self.window.right_mut() {
                    view.scroll().by(if kind == MouseEventKind::ScrollUp {
                        -step
                    } else {
                        step
                    });
                }
            }
            _ => {}
        }
    }
}

impl PointerMap {
    pub(super) fn right(&self) -> Option<&DockHits> {
        match self {
            Self::Session(ctx) => ctx.right.as_ref(),
            Self::Right(hits) => Some(hits),
            Self::Sessions(_)
            | Self::Panel(_)
            | Self::Picker(_)
            | Self::Side(_)
            | Self::Setup { .. } => None,
        }
    }
}
