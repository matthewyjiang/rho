//! A `/config` page with nothing selected, as after a change from elsewhere
//! made its row do something the person wasn't shown.

use super::{PickerItem, UiPicker};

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
}
