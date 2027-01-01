//! A conversation’s transcript, live output, scroll and selection.

mod folded;
mod live;
mod prepend;
mod rows;
mod stream;

pub(super) use folded::FoldedRows;
pub(super) use live::LiveHistory;
pub(super) use rows::{Header, Rows};

use std::time::Instant;

use crate::tui::{
    history_cache::HistoryLineCache,
    markdown_image,
    older_rows::{Anchor, Wanted},
    pointer_map::HistoryHits,
    scrollbar::HistoryScrollChrome,
    text_selection::{CopyNotice, TextSelection},
    tool_card_hover::ToolCardTarget,
    Entry,
};

/// Which part of a conversation takes keys when the window gives it focus.
#[derive(Default)]
pub(super) enum Focus {
    #[default]
    Composer,
    Cards(crate::tui::card_selection::CardSelection),
    Search(crate::tui::transcript_search::TranscriptSearch),
}

impl Focus {
    pub(super) fn on_composer(&self) -> bool {
        matches!(self, Self::Composer)
    }

    pub(super) fn searching(&self) -> bool {
        matches!(self, Self::Search(_))
    }

    pub(super) fn on_cards(&self) -> bool {
        matches!(self, Self::Cards(_))
    }
}

/// A conversation’s transcript, live output, scroll and selection.
///
/// Fields stay private so transcript and cache updates go through methods that
/// keep line/image invalidation consistent.
#[derive(Default)]
pub(in crate::tui) struct Conversation {
    pub(super) focus: Focus,
    pub(in crate::tui) streams: crate::tui::StreamUi,
    pub(in crate::tui) tools: crate::tui::tool_call_batch::ToolCallBatch,
    pub(in crate::tui) reasoning: crate::tui::reasoning_phase::ReasoningPhase,
    pub(in crate::tui) turn_start: Option<usize>,
    closed_rows: Option<usize>,
    transcript: Vec<Entry>,
    pub(super) earlier_reactions: Vec<usize>,
    lines: HistoryLineCache,
    images: markdown_image::MarkdownImageCache,
    images_dirty_from: Option<usize>,
    /// Pages not yet scanned for images, separate from edits to the live tail.
    images_dirty_prefix: usize,
    /// Lowest index whose entry was removed or moved since it was last
    /// taken; see [`Self::change_entries`].
    removed_from: Option<usize>,
    pub(super) viewport: HistoryScrollChrome,
    hovered_code_block_copy: Option<usize>,
    text_selection: Option<TextSelection>,
    pressed_card: Option<ToolCardTarget>,
    painted: Option<HistoryHits>,
    copy_notice: Option<CopyNotice>,
    header: Option<rows::CachedHeader>,
    /// The last frame left older rows to measure.
    older_rows_due: bool,
    /// What a key asked for and the rows measured so far don't have.
    wanted: Option<Wanted>,
    /// The place of the view when its rows were dropped, for the next layout.
    held_anchor: Option<Anchor>,
}

impl Conversation {
    pub(in crate::tui) fn new(mode: crate::tui::streaming_mode::StreamingMode) -> Self {
        Self {
            streams: crate::tui::StreamUi {
                mode,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// A shortcut overrides the saved streaming preference across sessions.
    /// Rows, focus, scroll position and live tools belong to the old one.
    pub(in crate::tui) fn next_session(&self) -> Self {
        let mut next = Self::new(self.streams.mode);
        next.streams.mode_from_shortcut = self.streams.mode_from_shortcut;
        next
    }

    pub(in crate::tui) fn close_rows(&mut self) {
        self.closed_rows = Some(self.len());
    }

    pub(in crate::tui) fn entries(&self) -> &[Entry] {
        &self.transcript
    }

    pub(in crate::tui) fn into_entries(self) -> Vec<Entry> {
        self.transcript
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
        if self.earlier_reactions.last().is_some_and(|at| *at >= first) {
            self.earlier_reactions.retain(|at| *at < first);
            self.earlier_reactions.extend(
                (first..self.len()).filter(|&at| matches!(self.transcript[at], Entry::Reaction(_))),
            );
        }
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

    pub(in crate::tui) fn set_entries(&mut self, entries: Vec<Entry>) {
        self.retire_targets();
        self.transcript = entries;
        self.earlier_reactions.clear();
        self.images_dirty_prefix = 0;
        self.removed_from = None;
        self.lines.mark_unmeasured(self.transcript.len());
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
        self.viewport.move_rows(rows, view);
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

    /// Drop cached history lines and mark markdown images dirty from `index`.
    pub(in crate::tui) fn invalidate_from(&mut self, index: usize) {
        self.lines.invalidate_from(index);
        self.mark_images_dirty(index);
    }

    fn mark_images_dirty(&mut self, index: usize) {
        self.images_dirty_from = Some(
            self.images_dirty_from
                .map_or(index, |dirty_from| dirty_from.min(index)),
        );
    }

    pub(in crate::tui) fn scroll_to_bottom(&mut self) {
        self.wanted = None;
        self.viewport.scroll_to_bottom();
    }

    /// Wait until all rows are measured so the thumb doesn't shrink as old
    /// entries come in above the viewport.
    pub(super) fn should_render_scrollbar(&self, now: Instant) -> bool {
        !self.has_unmeasured_prefix() && self.viewport.should_render(now)
    }

    pub(super) fn reveal_scrollbar(&mut self, now: Instant) {
        self.viewport
            .reveal(now, crate::tui::HISTORY_SCROLLBAR_REVEAL_DURATION);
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

    pub(in crate::tui) fn take_dirty_image_entries(
        &mut self,
    ) -> impl Iterator<Item = (usize, &Entry)> {
        let from = self.images_dirty_from.take().unwrap_or(self.len());
        let prefix = std::mem::take(&mut self.images_dirty_prefix).min(from);
        let entries = self.transcript.iter().enumerate();
        entries.clone().take(prefix).chain(entries.skip(from))
    }

    pub(in crate::tui) fn hovered_code_block_copy(&self) -> Option<usize> {
        self.hovered_code_block_copy
    }

    pub(in crate::tui) fn set_hovered_code_block_copy(&mut self, line: Option<usize>) {
        self.hovered_code_block_copy = line;
    }
}
