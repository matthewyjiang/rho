//! A picker in a box of its own: what the view shows of it, and what the
//! pointer does there. The chat and the pickers outside one share this.

use crossterm::event::{MouseButton, MouseEventKind};
use ratatui::{
    layout::{Position, Rect},
    Frame,
};

use super::{
    view::{self, Click, OverlayFocus, Shown},
    UiPicker,
};
use crate::tui::HISTORY_MOUSE_SCROLL_LINES;

impl UiPicker {
    pub(in crate::tui) fn has_scrollable_detail(&self) -> bool {
        self.is_overlay() && self.has_item_details()
    }

    /// Whether the keys scroll the detail rather than move the selection.
    pub(super) fn detail_pane_focused(&self) -> bool {
        self.has_scrollable_detail() && self.view.focus == OverlayFocus::Detail
    }

    /// Draws the box over `area`, and says where its rows are for
    /// [`Self::point`].
    pub(in crate::tui) fn draw_box(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pointer: Option<Position>,
    ) {
        let mut view = std::mem::take(&mut self.view);
        {
            let matching = self.matching_indices();
            let hints = self.action_footer();
            let options = self.overlay_options.as_deref();
            let note = options.and_then(|options| options.subtitle.as_deref());
            let shown = Shown {
                title: &self.title,
                note: note.filter(|_| self.filter.is_empty()),
                footnote: options.and_then(|options| options.footnote.as_deref()),
                filter: &self.filter,
                items: &self.items,
                matching: &matching,
                selected: self.selected,
                position: format!("{}/{}", self.selected_place(), matching.len()),
                empty: self.empty_match_message(),
                has_detail: self.has_item_details(),
                detail: self.selected_detail(),
                badges: self.badge_placement,
                labels: options.and_then(|options| options.chrome.as_ref()),
                shape: self.overlay_shape,
                hints: &hints,
            };
            let area = view::box_area(area, &shown);
            view::draw(frame, area, &shown, &mut view, pointer);
        }
        self.view = view;
    }

    /// Applies a pointer event to the box as last drawn. Returns the item a
    /// press selected, for the caller to pair two into a double click.
    ///
    /// The wheel scrolls the pane under the pointer, or the focused one beside
    /// the box, and never moves the selection.
    pub(in crate::tui) fn point(&mut self, kind: MouseEventKind, at: Position) -> Option<usize> {
        let view = &mut self.view;
        let lines = HISTORY_MOUSE_SCROLL_LINES as isize;
        match kind {
            MouseEventKind::ScrollUp => view.scroll_at(at).by(-lines),
            MouseEventKind::ScrollDown => view.scroll_at(at).by(lines),
            MouseEventKind::Down(MouseButton::Left) => {
                if view.list.press(at) {
                    view.focus = OverlayFocus::Nav;
                    return None;
                }
                if view.detail.scroll.press(at) {
                    view.focus = OverlayFocus::Detail;
                    return None;
                }
                match *view.clicks.at(at)? {
                    Click::Pane(pane) => view.focus = pane,
                    Click::Row(item) => return self.select_item(item).then_some(item),
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                let _ = view.list.drag(at) || view.detail.scroll.drag(at);
            }
            MouseEventKind::Up(MouseButton::Left) => {
                view.list.release();
                view.detail.scroll.release();
            }
            _ => {}
        }
        None
    }

    /// `false` when `item` no longer matches the filter.
    fn select_item(&mut self, item: usize) -> bool {
        if !self.matching_indices().contains(&item) {
            return false;
        }
        self.view.focus = OverlayFocus::Nav;
        if item != self.selected {
            self.selected = item;
            self.on_selection_changed();
        }
        true
    }

    /// Keeps the place the reader had in `before`, this picker with older
    /// rows. Its detail's only while the same row is selected.
    pub(in crate::tui) fn keep_place_of(&mut self, before: &mut UiPicker) {
        let value = |picker: &UiPicker| picker.selected_item().map(|item| item.value.clone());
        let same = value(self) == value(before);
        self.view = std::mem::take(&mut before.view);
        // They name rows by their old place.
        self.view.clicks = rho_tui_parts::Hits::default();
        if !same {
            self.view.follow();
        }
    }
}

#[cfg(test)]
#[path = "boxed_tests.rs"]
pub(in crate::tui) mod tests;
