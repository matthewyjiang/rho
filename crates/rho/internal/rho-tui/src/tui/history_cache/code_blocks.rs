//! Where a transcript's copyable code blocks are, and what each one copies.

use std::sync::Arc;

use super::{incremental_entry_source, CachedCodeBlock, HistoryLineCache};
use crate::tui::Entry;

impl HistoryLineCache {
    /// Rows of the copyable blocks of transcript entry `index`, each counted
    /// from the entry's first row. Valid only while the cache is current,
    /// like [`Self::entry_line_range`].
    pub(in crate::tui) fn entry_code_block_rows(
        &self,
        index: usize,
    ) -> impl DoubleEndedIterator<Item = usize> + '_ {
        self.cache_index(index)
            .and_then(|index| self.entries.get(index))
            .into_iter()
            .flat_map(|entry| entry.code_blocks.iter().map(|block| block.line))
    }

    /// Every measured block, on the rows of the whole transcript.
    pub(super) fn project_code_blocks(&self, transcript: &[Entry]) -> Vec<CachedCodeBlock> {
        let mut blocks = Vec::new();
        for ((entry, range), source) in self
            .entries
            .iter()
            .zip(&self.entry_ranges)
            .zip(&transcript[self.measured_from..])
        {
            blocks.extend(entry.code_blocks.iter().map(|block| {
                CachedCodeBlock {
                    line: range.start.saturating_add(block.line),
                    copy_columns: block.copy_columns.clone(),
                    text: entry
                        .incremental
                        .as_ref()
                        .and_then(|cache| {
                            incremental_entry_source(source)
                                .and_then(|(text, _)| cache.fence_copy_source(text, block.line))
                        })
                        .map_or_else(|| Arc::clone(&block.text), Arc::from),
                }
            }));
        }
        blocks
    }
}
