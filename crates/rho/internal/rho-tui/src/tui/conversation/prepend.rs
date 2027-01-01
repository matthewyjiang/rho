//! A page adds unmeasured entries before the current transcript. Entry
//! indices move now; row positions move as `grow_prefix` wraps the page.

use super::{Conversation, Focus};
use crate::tui::{older_rows::Anchor, Entry};

impl Conversation {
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
