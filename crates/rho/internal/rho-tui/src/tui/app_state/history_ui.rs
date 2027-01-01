//! Transcript history, scroll, selection, and related render caches.

use std::time::{Duration, Instant};

use crate::tui::{
    history_cache::HistoryLineCache,
    markdown_image,
    older_rows::{Anchor, Wanted},
    pointer_map::HistoryHits,
    scrollbar::{HistoryScrollChrome, HistoryScrollbarDrag},
    text_selection::{CopyNotice, TextSelection},
    tool_card_hover::ToolCardTarget,
    Entry, HistoryScroll, SessionHeaderCache,
};

/// Transcript history, scroll, selection, and related render caches.
///
/// Fields stay private so transcript and cache updates go through methods that
/// keep line/image invalidation consistent.
#[derive(Default)]
pub(in crate::tui) struct HistoryUi {
    transcript: Vec<Entry>,
    lines: HistoryLineCache,
    images: markdown_image::MarkdownImageCache,
    images_dirty_from: Option<usize>,
    /// Lowest index whose entry was removed or moved since it was last
    /// taken; see [`Self::change_entries`].
    removed_from: Option<usize>,
    scroll: HistoryScrollChrome,
    hovered_code_block_copy: Option<usize>,
    text_selection: Option<TextSelection>,
    pressed_card: Option<ToolCardTarget>,
    painted: Option<HistoryHits>,
    copy_notice: Option<CopyNotice>,
    session_header_cache: Option<SessionHeaderCache>,
    /// The last frame left older rows to measure.
    older_rows_due: bool,
    /// What a key asked for and the rows measured so far don't have.
    wanted: Option<Wanted>,
    /// The place of the view when its rows were dropped, for the next layout.
    held_anchor: Option<Anchor>,
}

impl HistoryUi {
    pub(in crate::tui) fn entries(&self) -> &[Entry] {
        &self.transcript
    }

    /// Entries to edit in place. Removing or inserting some goes through
    /// [`Self::change_entries`], which minimal mode's feed watches.
    pub(in crate::tui) fn entries_mut(&mut self) -> &mut [Entry] {
        &mut self.transcript
    }

    /// Removes or inserts entries with `change`, which returns the first index
    /// whose entry it removed or moved, or `None` when it changed nothing, and
    /// invalidates the caches from there. Returns whether anything changed.
    pub(in crate::tui) fn change_entries(
        &mut self,
        change: impl FnOnce(&mut Vec<Entry>) -> Option<usize>,
    ) -> bool {
        let Some(first) = change(&mut self.transcript) else {
            return false;
        };
        self.removed_from = Some(
            self.removed_from
                .map_or(first, |earlier| earlier.min(first)),
        );
        self.retire_targets();
        self.invalidate_from(first);
        true
    }

    /// The lowest index [`Self::change_entries`] reported since the last call.
    pub(in crate::tui) fn take_removed_from(&mut self) -> Option<usize> {
        self.removed_from.take()
    }

    pub(in crate::tui) fn len(&self) -> usize {
        self.transcript.len()
    }

    pub(in crate::tui) fn last(&self) -> Option<&Entry> {
        self.transcript.last()
    }

    pub(in crate::tui) fn last_mut(&mut self) -> Option<&mut Entry> {
        self.transcript.last_mut()
    }

    pub(in crate::tui) fn set_entries(&mut self, entries: Vec<Entry>) {
        self.retire_targets();
        self.transcript = entries;
        self.removed_from = None;
        self.lines.mark_unmeasured(self.transcript.len());
    }

    pub(in crate::tui) fn push(&mut self, entry: Entry) {
        self.transcript.push(entry);
    }

    pub(in crate::tui) fn get(&self, index: usize) -> Option<&Entry> {
        self.transcript.get(index)
    }

    pub(in crate::tui) fn lines(&self) -> &HistoryLineCache {
        &self.lines
    }

    pub(in crate::tui) fn lines_mut(&mut self) -> &mut HistoryLineCache {
        &mut self.lines
    }

    pub(in crate::tui) fn has_unmeasured_prefix(&self) -> bool {
        self.lines.has_unmeasured_prefix()
    }

    pub(in crate::tui) fn older_rows_due(&self) -> bool {
        self.older_rows_due
    }

    pub(in crate::tui) fn set_older_rows_due(&mut self, due: bool) {
        self.older_rows_due = due;
    }

    /// Keeps `anchor` for the next layout, over rows that are dropped.
    pub(in crate::tui) fn hold_anchor(&mut self, anchor: Anchor) {
        self.held_anchor = Some(anchor);
    }

    pub(in crate::tui) fn take_held_anchor(&mut self) -> Option<Anchor> {
        self.held_anchor.take()
    }

    pub(in crate::tui) fn wanted(&self) -> Option<Wanted> {
        self.wanted
    }

    pub(in crate::tui) fn set_wanted(&mut self, wanted: Option<Wanted>) {
        self.wanted = wanted;
    }

    /// Moves marks in the text by `rows` and the view by `view`.
    pub(in crate::tui) fn move_rows(&mut self, rows: isize, view: isize) {
        self.scroll.move_rows(rows, view);
        if let Some(selection) = &mut self.text_selection {
            selection.move_rows(rows);
        }
        if let Some(line) = &mut self.hovered_code_block_copy {
            *line = line.saturating_add_signed(rows);
        }
    }

    pub(in crate::tui) fn measured_from(&self) -> usize {
        self.lines.measured_from()
    }

    pub(in crate::tui) fn rows_revision(&self) -> u64 {
        self.lines.revision()
    }

    /// Borrow lines mutably with entries and images for cache updates.
    pub(in crate::tui) fn with_lines_and_images_mut<R>(
        &mut self,
        f: impl FnOnce(&mut HistoryLineCache, &[Entry], &markdown_image::MarkdownImageCache) -> R,
    ) -> R {
        f(&mut self.lines, &self.transcript, &self.images)
    }

    /// Drop cached history lines and mark markdown images dirty from `index`.
    pub(in crate::tui) fn invalidate_from(&mut self, index: usize) {
        self.lines.invalidate_from(index);
        self.images_dirty_from = Some(
            self.images_dirty_from
                .map_or(index, |dirty_from| dirty_from.min(index)),
        );
    }

    pub(in crate::tui) fn scroll_chrome(&self) -> &HistoryScrollChrome {
        &self.scroll
    }

    pub(in crate::tui) fn scroll_chrome_mut(&mut self) -> &mut HistoryScrollChrome {
        &mut self.scroll
    }

    pub(in crate::tui) fn scroll(&self) -> HistoryScroll {
        self.scroll.scroll()
    }

    pub(in crate::tui) fn scroll_to_bottom(&mut self) {
        self.wanted = None;
        self.scroll.scroll_to_bottom();
    }

    pub(in crate::tui) fn scrollbar_drag(&self) -> Option<HistoryScrollbarDrag> {
        self.scroll.drag()
    }

    pub(in crate::tui) fn set_scrollbar_drag(&mut self, drag: Option<HistoryScrollbarDrag>) {
        self.scroll.set_drag(drag);
    }

    pub(in crate::tui) fn scrollbar_visible_until(&self) -> Option<Instant> {
        self.scroll.visible_until()
    }

    pub(in crate::tui) fn reveal_scrollbar(&mut self, now: Instant, duration: Duration) {
        self.scroll.reveal(now, duration);
    }

    pub(in crate::tui) fn hide_scrollbar(&mut self) {
        self.scroll.hide();
    }

    pub(in crate::tui) fn scrollbar_hovered(&self) -> bool {
        self.scroll.hovered()
    }

    pub(in crate::tui) fn should_render_scrollbar(&self, now: Instant) -> bool {
        self.scroll.should_render(now)
    }

    pub(in crate::tui) fn text_selection(&self) -> Option<TextSelection> {
        self.text_selection
    }

    pub(in crate::tui) fn text_selection_mut(&mut self) -> &mut Option<TextSelection> {
        &mut self.text_selection
    }

    /// Rows and transcript indices can both name different content after a
    /// rewind. Retire even a press that hasn't reached the event loop yet.
    fn retire_targets(&mut self) {
        self.painted = None;
        self.hovered_code_block_copy = None;
        self.clear_text_selection();
    }

    pub(in crate::tui) fn record_hits(&mut self, hits: HistoryHits) {
        self.painted = Some(hits);
    }

    pub(in crate::tui) fn painted_hits(&self) -> Option<&HistoryHits> {
        self.painted.as_ref()
    }

    pub(in crate::tui) fn press(&mut self, selection: TextSelection, card: Option<ToolCardTarget>) {
        self.text_selection = Some(selection);
        self.pressed_card = card;
    }

    pub(in crate::tui) fn take_pressed_card(&mut self) -> Option<ToolCardTarget> {
        self.pressed_card.take()
    }

    pub(in crate::tui) fn clear_text_selection(&mut self) {
        self.text_selection = None;
        self.pressed_card = None;
    }

    pub(in crate::tui) fn copy_notice(&self) -> Option<&CopyNotice> {
        self.copy_notice.as_ref()
    }

    pub(in crate::tui) fn set_copy_notice(&mut self, notice: Option<CopyNotice>) {
        self.copy_notice = notice;
    }

    pub(in crate::tui) fn images(&self) -> &markdown_image::MarkdownImageCache {
        &self.images
    }

    pub(in crate::tui) fn images_mut(&mut self) -> &mut markdown_image::MarkdownImageCache {
        &mut self.images
    }

    pub(in crate::tui) fn images_dirty_from(&self) -> Option<usize> {
        self.images_dirty_from
    }

    pub(in crate::tui) fn take_images_dirty_from(&mut self) -> Option<usize> {
        self.images_dirty_from.take()
    }

    pub(in crate::tui) fn set_images_dirty_from(&mut self, index: Option<usize>) {
        self.images_dirty_from = index;
    }

    pub(in crate::tui) fn hovered_code_block_copy(&self) -> Option<usize> {
        self.hovered_code_block_copy
    }

    pub(in crate::tui) fn set_hovered_code_block_copy(&mut self, line: Option<usize>) {
        self.hovered_code_block_copy = line;
    }

    pub(in crate::tui) fn session_header_cache(&self) -> Option<&SessionHeaderCache> {
        self.session_header_cache.as_ref()
    }

    pub(in crate::tui) fn set_session_header_cache(&mut self, cache: Option<SessionHeaderCache>) {
        self.session_header_cache = cache;
    }
}
