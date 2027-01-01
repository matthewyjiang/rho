//! A page adds unmeasured entries before the current transcript. Entry
//! indices move now; row positions move as `grow_prefix` wraps the page.

use super::{Conversation, Focus};
use crate::tui::HistoryScroll;
use crate::tui::{older_rows::Anchor, Entry};

impl Conversation {
    /// Remove the standalone rows from bottom to top so the old cache's
    /// ranges still describe each removal. The header is not loaded yet.
    pub(in crate::tui) fn collapse_reactions(&mut self, placed: Vec<usize>) {
        for &at in placed.iter().rev() {
            let Some(rows) = self.lines.entry_line_range(at) else {
                continue;
            };
            let shift = -(rows.len() as isize);
            let view = match self.viewport.scroll() {
                HistoryScroll::Manual { top_line } => {
                    -(top_line.saturating_sub(rows.start).min(rows.len()) as isize)
                }
                HistoryScroll::Bottom | HistoryScroll::Top => 0,
            };
            self.viewport.move_rows(shift, view);
            if let Some(selection) = &mut self.text_selection {
                selection.remove_rows(&rows);
            }
            let card = if self.selected_entry().is_some_and(|index| index < at) {
                0
            } else {
                shift
            };
            self.move_selected_card(card, view);
            if let Focus::Search(search) = &mut self.focus {
                search.remove_rows(&rows);
            }
        }
        if !placed.is_empty() {
            self.lines.resplice_entries(placed);
        }
    }

    pub(in crate::tui) fn prepend_history_entries(&mut self, entries: Vec<Entry>) {
        let count = entries.len();
        if count == 0 {
            return;
        }
        self.transcript.splice(..0, entries);
        self.older_rows_due = true;
        self.turn_start = self.turn_start.map(|index| index + count);
        self.closed_rows = self.closed_rows.map(|index| index + count);
        self.removed_from = self.removed_from.map(|index| index + count);
        self.images_dirty_from = self.images_dirty_from.map(|index| index + count);
        self.images_dirty_prefix += count;
        self.images.entries_prepended(count);
        if let Some(Anchor::Entry { index, .. }) = &mut self.held_anchor {
            *index += count;
        }
        self.rows_inserted(/*at*/ 0, count);
        self.pressed_card = None;
        self.painted = None;
        self.hovered_code_block_copy = None;

        let removed = self.lines.prepend_unmeasured(&self.transcript, count);
        if removed > 0 {
            let shift = -(removed as isize);
            self.move_rows(shift, shift);
            self.move_selected_card(shift, shift);
        }
        if let Focus::Search(search) = &mut self.focus {
            search.entries_prepended(count, removed);
        }
    }
}
