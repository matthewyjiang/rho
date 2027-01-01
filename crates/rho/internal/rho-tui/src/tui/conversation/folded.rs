//! Find in what folded cards hide.
//!
//! A card's hidden rows are painted as opening it would, once, and kept with
//! the card while find is open. A match in them stands on the row that says
//! how many are hidden. Going to it opens the card, and leaving the card
//! folds it again, so only the card with the focused match is ever open for
//! find. Opening one adds no matches and takes none away, so `3/17` holds.

use std::{ops::Range, time::Instant};

use ratatui::text::Line;

use super::{Conversation, Focus};
use crate::tui::{
    frame_context::FrameContext,
    older_rows::MEASURE_SLICE,
    path_links::PathLinker,
    render::{display_width, padded_content_width},
    tool_call_batch::LiveToolKey,
    tool_card_hover::ToolCardTarget,
    tool_card_render::paint_entry_sections,
    transcript_search::{scan_line, Needle, ScanBuffers, TranscriptMatch},
    Entry, ToolEntry,
};

/// What a card hides while folded, at one width and row budget.
#[derive(Debug)]
pub(in crate::tui) struct FoldedRows {
    width: usize,
    max_tool_output_lines: usize,
    hidden: Vec<Line<'static>>,
    /// The card's rows that say how many it hides; empty when it doesn't say.
    notice: Range<usize>,
    /// Columns of the text on the first of them.
    columns: Range<usize>,
    /// The folded card's rows, without an image and the blank row below.
    height: usize,
    /// Matches in `hidden` of the query last asked for.
    counted: Option<(Needle, usize)>,
}

impl FoldedRows {
    fn of(tool: &ToolEntry, width: usize, max_tool_output_lines: usize) -> Self {
        let paint = |open| {
            let inner = padded_content_width(width);
            let links = &mut PathLinker::off();
            paint_entry_sections(tool, open, inner, max_tool_output_lines, links).sections
        };
        let folded = paint(/*open*/ false);
        let at = folded.hidden_at;
        let after = folded.body.len() - at.end;
        let mut open = paint(/*open*/ true);
        let mut hidden = open
            .facts
            .split_off(folded.facts.len().min(open.facts.len()));
        open.body.truncate(open.body.len().saturating_sub(after));
        hidden.extend(open.body.drain(at.start.min(open.body.len())..));
        let before = folded.header.len() + folded.facts.len();
        let columns = folded
            .body
            .get(at.clone())
            .and_then(<[_]>::first)
            .map_or(0..0, |line| {
                let text: String = line.spans.iter().map(|span| &*span.content).collect();
                // Cards are drawn one column in.
                1..1 + display_width(text.trim_end())
            });
        Self {
            width,
            max_tool_output_lines,
            hidden,
            notice: before + at.start..before + at.end,
            columns,
            height: before + folded.body.len(),
            counted: None,
        }
    }

    /// Adds the matches in the card at `target`, whose first row is `top`.
    fn collect(
        &mut self,
        found: &mut FoldedMatches,
        needle: &Needle,
        target: &ToolCardTarget,
        top: usize,
    ) {
        if self.hidden.is_empty() {
            return;
        }
        let line = if self.notice.is_empty() {
            top + self.notice.start.saturating_sub(1)
        } else {
            found
                .notices
                .push(top + self.notice.start..top + self.notice.end);
            top + self.notice.start
        };
        if self.counted.as_ref().is_none_or(|(of, _)| of != needle) {
            let mut count = 0;
            for row in &self.hidden {
                scan_line(row, needle, &mut found.buffers, |_| count += 1);
            }
            self.counted = Some((needle.clone(), count));
        }
        let count = self.counted.as_ref().map_or(0, |(_, count)| *count);
        let hit = TranscriptMatch {
            line,
            columns: self.columns.clone(),
            folded: Some(target.clone()),
        };
        found.matches.extend(std::iter::repeat_n(hit, count));
    }
}

#[derive(Default)]
struct FoldedMatches {
    matches: Vec<TranscriptMatch>,
    /// Rows that say how many a card hides, in order.
    notices: Vec<Range<usize>>,
    buffers: ScanBuffers,
}

impl FoldedMatches {
    /// Puts these among `matches`, the ones on the document's rows. A row
    /// that says how many are hidden goes away as its card opens, so its own
    /// words don't count.
    fn merge_into(mut self, matches: &mut Vec<TranscriptMatch>) {
        matches.retain(|hit| {
            let next = self.notices.partition_point(|rows| rows.end <= hit.line);
            !self
                .notices
                .get(next)
                .is_some_and(|rows| rows.contains(&hit.line))
        });
        if !self.matches.is_empty() {
            matches.append(&mut self.matches);
            // Stable, so matches on one row keep the order the card has them in.
            matches.sort_by_key(|hit| hit.line);
        }
    }
}

impl ToolEntry {
    /// What the card hides while folded, kept until its content changes or
    /// find closes.
    fn folded_rows(&mut self, width: usize, max_tool_output_lines: usize) -> &mut FoldedRows {
        let current = self.folded_rows.as_ref().is_some_and(|rows| {
            rows.width == width && rows.max_tool_output_lines == max_tool_output_lines
        });
        if !current {
            self.folded_rows = None;
        }
        if self.folded_rows.is_none() {
            let rows = FoldedRows::of(self, width, max_tool_output_lines);
            self.folded_rows = Some(Box::new(rows));
        }
        self.folded_rows.as_mut().expect("set just above")
    }
}

impl Conversation {
    /// The card at `target` while its call has not ended.
    pub(in crate::tui) fn live_card_mut(
        &mut self,
        target: &ToolCardTarget,
    ) -> Option<&mut ToolEntry> {
        let key = match target {
            ToolCardTarget::Transcript(_) => return None,
            ToolCardTarget::Preview(index) => LiveToolKey::Preview(*index),
            ToolCardTarget::Running(call_id) => LiveToolKey::Running(call_id.clone()),
        };
        self.tools.get_mut(&key)
    }

    /// Opens or folds the card at `target` and no other, for find.
    pub(in crate::tui) fn set_card_open(&mut self, target: &ToolCardTarget, open: bool) {
        if let ToolCardTarget::Transcript(index) = target {
            if let Some(Entry::Tool(tool)) = self.entries_mut().get_mut(*index) {
                if tool.expanded != open {
                    tool.expanded = open;
                    self.lines_mut().resplice_entries([*index]);
                }
            }
        } else if let Some(tool) = self.live_card_mut(target) {
            tool.expanded = open;
        }
    }

    /// Paints what the cards from entry `from` back to the first one hide,
    /// newest first, for one [`MEASURE_SLICE`]. Returns the entry it got to.
    pub(in crate::tui) fn index_folded_cards(&mut self, ctx: &FrameContext, from: usize) -> usize {
        let deadline = Instant::now() + MEASURE_SLICE;
        let entries = self.entries_mut();
        for index in (0..from.min(entries.len())).rev() {
            if ctx.settings.hides_entry(&entries[index]) {
                continue;
            }
            if let Entry::Tool(tool) = &mut entries[index] {
                tool.folded_rows(ctx.width, ctx.settings.max_tool_output_lines);
                if Instant::now() >= deadline {
                    return index;
                }
            }
        }
        0
    }

    /// Adds to `matches` the ones that folded cards hide: the transcript's
    /// from entry `from` on, and the running ones.
    pub(in crate::tui) fn add_folded_matches(
        &mut self,
        ctx: &FrameContext,
        needle: &Needle,
        from: usize,
        matches: &mut Vec<TranscriptMatch>,
    ) {
        let width = ctx.width;
        let max_lines = ctx.settings.max_tool_output_lines;
        let mut found = FoldedMatches::default();
        for index in from..self.len() {
            let Some(rows) = self.lines().entry_line_range(index) else {
                continue;
            };
            let entry = &mut self.entries_mut()[index];
            if ctx.settings.hides_entry(entry) {
                continue;
            }
            if let Entry::Tool(tool) = entry {
                if !tool.expanded {
                    let target = ToolCardTarget::Transcript(index);
                    let has_image = tool.image.is_some();
                    let folded = tool.folded_rows(width, max_lines);
                    // From the end: a path's icon can wrap the header of the
                    // card on screen once more than here.
                    let top = if has_image {
                        rows.start
                    } else {
                        rows.end.saturating_sub(folded.height + 1)
                    };
                    let top = ctx.header_len + top;
                    folded.collect(&mut found, needle, &target, top);
                }
            }
        }
        let live_from = ctx.history_len - ctx.live_history.lines.len();
        for card in &ctx.live_history.cards {
            if card.expanded {
                continue;
            }
            if let Some(tool) = self.live_card_mut(&card.target) {
                tool.folded_rows(width, max_lines).collect(
                    &mut found,
                    needle,
                    &card.target,
                    live_from + card.lines.start,
                );
            }
        }
        found.merge_into(matches);
    }

    /// Opens the card that hides `hit`, and folds the one find opened before
    /// unless `hit` is in it. Returns whether any card changed.
    pub(in crate::tui) fn open_card_for_match(
        &mut self,
        ctx: &FrameContext,
        hit: Option<&TranscriptMatch>,
    ) -> bool {
        let Focus::Search(search) = &self.focus else {
            return false;
        };
        let opened = search.opened.clone();
        let next = match hit {
            Some(hit) => hit.folded.clone().or_else(|| {
                opened.clone().filter(|target| {
                    self.tool_card_rows(ctx, target)
                        .is_some_and(|rows| rows.contains(&hit.line))
                })
            }),
            None => None,
        };
        // A click may have folded it since.
        if next == opened && hit.is_none_or(|hit| hit.folded.is_none()) {
            return false;
        }
        if let Some(target) = opened.as_ref().filter(|_| next != opened) {
            self.set_card_open(target, /*open*/ false);
        }
        if let Some(target) = &next {
            self.set_card_open(target, /*open*/ true);
        }
        if let Focus::Search(search) = &mut self.focus {
            search.opened = next;
        }
        true
    }

    /// The document's rows of the card at `target`.
    fn tool_card_rows(&self, ctx: &FrameContext, target: &ToolCardTarget) -> Option<Range<usize>> {
        let (rows, from) = match target {
            ToolCardTarget::Transcript(index) => {
                (self.lines().entry_line_range(*index)?, ctx.header_len)
            }
            ToolCardTarget::Preview(_) | ToolCardTarget::Running(_) => {
                let mut cards = ctx.live_history.cards.iter();
                let card = cards.find(|card| card.target == *target)?;
                (
                    card.lines.clone(),
                    ctx.history_len - ctx.live_history.lines.len(),
                )
            }
        };
        Some(from + rows.start..from + rows.end)
    }

    /// Drops what [`Self::index_folded_cards`] kept.
    pub(in crate::tui) fn forget_folded_rows(&mut self) {
        for entry in self.entries_mut() {
            if let Entry::Tool(tool) = entry {
                tool.folded_rows = None;
            }
        }
    }
}
