//! The history cache's side of measuring a long transcript from its end: which
//! entries have no rows yet, and rendering them, latest first.

use super::{render_cache_entry, EntryImageResolver, HistoryLineCache, HistoryRenderSettings};
use crate::tui::Entry;

impl HistoryLineCache {
    /// Drop measured rows and treat `len` as the next unmeasured transcript
    /// length. The next paint measures a suffix instead of wrapping 0..len.
    pub(in crate::tui) fn mark_unmeasured(&mut self, len: usize) {
        self.measured_from = len;
        self.clear_rendered();
        self.dirty_from = None;
    }

    /// Rebase the measured suffix without touching its rendered rows. The only
    /// exception is a zen summary that now belongs to a run starting in the
    /// new page. Return the height of that obsolete summary, if any.
    pub(in crate::tui) fn prepend_unmeasured(&mut self, entries: &[Entry], count: usize) -> usize {
        self.measured_from += count;
        self.dirty_from = self.dirty_from.map(|index| index + count);
        self.appended_entry = self.appended_entry.map(|index| index + count);
        for index in &mut self.resplice {
            *index += count;
        }
        let (Some(settings), Some(first), Some(cached)) =
            (self.settings, entries.get(count), self.entries.first_mut())
        else {
            return 0;
        };
        if self.measured_from != count
            || cached.lines.is_empty()
            || !settings.zen_mode
            || !settings.hides_entry(first)
            || !settings.hides_entry(&entries[count - 1])
        {
            return 0;
        }
        let removed = std::mem::take(cached).lines.len();
        self.recompute_ranges();
        self.revision = self.revision.wrapping_add(1);
        removed
    }

    /// Earlier transcript entries exist but have no wrapped rows yet.
    pub(in crate::tui) fn has_unmeasured_prefix(&self) -> bool {
        self.measured_from > 0
    }

    /// First transcript entry with wrapped rows; entries before it are unmeasured.
    pub(in crate::tui) fn measured_from(&self) -> usize {
        self.measured_from
    }

    /// The width rows are wrapped at.
    pub(in crate::tui) fn width(&self) -> Option<usize> {
        self.settings.map(|settings| settings.width)
    }

    /// Whether no measured row can stay, for `settings` or an invalidation,
    /// or there is none.
    pub(in crate::tui) fn starts_over(&self, settings: HistoryRenderSettings) -> bool {
        let restyled = self
            .settings
            .is_some_and(|previous| settings.requires_full_rebuild(previous));
        let all_dirty = self.appended_entry.is_none()
            && (self.dirty_from).is_some_and(|dirty| dirty <= self.measured_from);
        restyled || all_dirty || self.entries.is_empty()
    }

    /// Render earlier entries, latest first, until `enough` of the cache and
    /// the rows added so far, or the transcript starts. Returns how many rows
    /// were prepended.
    pub(in crate::tui) fn grow_prefix(
        &mut self,
        entries: &[Entry],
        settings: HistoryRenderSettings,
        image_resolver: EntryImageResolver<'_>,
        enough: impl Fn(&Self, usize) -> bool,
    ) -> usize {
        self.ensure_current(entries, settings, image_resolver);
        let mut added = 0;
        let mut prepended = Vec::new();
        while self.measured_from > 0 && !enough(self, added) {
            let index = self.measured_from - 1;
            #[cfg(test)]
            {
                self.entry_renders = self.entry_renders.saturating_add(1);
            }
            let cached = render_cache_entry(
                entries,
                index,
                settings,
                self.open_stream_tail,
                self.paths.as_mut(),
                image_resolver,
            );
            self.measured_from = index;
            added += cached.lines.len();
            prepended.push(cached);
        }
        if !prepended.is_empty() {
            prepended.reverse();
            prepended.append(&mut self.entries);
            self.entries = prepended;
            self.recompute_ranges();
        }
        added
    }
}
