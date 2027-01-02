//! A `/config` page with nothing selected, as after a change from elsewhere
//! made its row do something the person wasn't shown, and which rows of a list
//! in the message box are in sight.

use super::{rows, PickerItem, UiPicker};

impl UiPicker {
    /// The selected row, whether or not the search shows it.
    pub(in crate::tui) fn selected_row(&self) -> Option<&PickerItem> {
        self.items.get(self.selected)
    }

    /// Selects nothing until the person moves: a search that finds the row
    /// again doesn't select it.
    pub(in crate::tui) fn withdraw_selection(&mut self) {
        let row = self.selected_row();
        self.withdrawn = row.map(|row| row.value.as_str().into());
        self.selected = self.items.len();
    }

    pub(super) fn forget_withdrawn_once_selected(&mut self) {
        let row = self.selected_row().map(|row| row.value.as_str());
        if row == self.withdrawn.as_deref() {
            self.withdrawn = None;
        }
    }

    /// Selects the first match of a search the person changed, unless the
    /// selection was withdrawn from it.
    pub(super) fn select_found(&mut self) {
        let first = self.matching_indices().first().copied();
        let withdrawn = self.withdrawn.as_deref();
        if withdrawn.is_some() && first.map(|index| self.items[index].value.as_str()) == withdrawn {
            self.selected = self.items.len();
            self.on_selection_changed();
        } else {
            self.select_first_match();
        }
    }

    /// Whether Enter does nothing until the person selects a row: on a
    /// `/config` page, where a change from elsewhere may have taken it, or the
    /// search matches nothing.
    pub(in crate::tui) fn waits_for_a_choice(&self) -> bool {
        self.config_page.is_some() && !self.items.is_empty() && self.selected_item().is_none()
    }

    /// The selected row's place among the matches, from 1; 0 for none.
    pub(in crate::tui) fn selected_place(&self) -> usize {
        let matches = self.matching_indices();
        let position = matches.iter().position(|index| *index == self.selected);
        position.map_or(0, |position| position + 1)
    }

    /// First visible row of a list in the message box that shows
    /// `viewport_rows`, with the selection among them.
    pub(in crate::tui) fn nav_window_start(&self, viewport_rows: usize) -> usize {
        let matching = self.matching_indices();
        let total = rows::picker_row_count(&self.items, &matching);
        let max_start = total.saturating_sub(viewport_rows.max(1));
        let selected_row = rows::selected_row_index(&self.items, &matching, self.selected);
        let lowest = rows::scroll_window_start(selected_row, viewport_rows);
        let highest = selected_row.min(max_start);
        self.list_start.clamp(lowest.min(highest), highest)
    }

    /// Selects `item` in the message box, where the first row in sight was
    /// `window_start`, so that the rows stay put under the pointer. `false`
    /// when `item` no longer matches the filter.
    pub(in crate::tui) fn select_item_in_window(
        &mut self,
        item: usize,
        window_start: usize,
    ) -> bool {
        if !self.matching_indices().contains(&item) {
            return false;
        }
        self.list_start = window_start;
        if item != self.selected {
            self.selected = item;
            self.on_selection_changed();
        }
        true
    }
}
