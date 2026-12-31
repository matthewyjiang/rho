//! Rows below the transcript's entries: running tools and the text still
//! coming in, with the cards among them.

use std::ops::Range;

use ratatui::text::Line;

use super::{
    feed_image::RenderedImagePlacement, tool_call_batch::LiveToolKey,
    tool_card_hover::ToolCardTarget,
};

/// Live history paint output: lines plus the card spans in that walk.
#[derive(Default)]
pub(super) struct LiveHistory {
    pub(super) lines: Vec<Line<'static>>,
    pub(super) cards: Vec<LiveCard>,
    /// Pictures of the surfaces, by row of `lines`.
    pub(super) pictures: Vec<RenderedImagePlacement>,
    /// The focused part of a surface, relative to the start of `lines`.
    pub(super) surface_focus: Option<Range<usize>>,
    pub(super) surfaces: std::collections::HashMap<String, Range<usize>>,
}

pub(super) struct LiveCard {
    pub(super) target: ToolCardTarget,
    /// Relative to the start of [`LiveHistory::lines`].
    pub(super) lines: Range<usize>,
    /// It hides rows, or shows ones that it can hide again.
    pub(super) openable: bool,
    pub(super) expanded: bool,
    /// It has output to copy.
    pub(super) has_output: bool,
}

impl LiveHistory {
    /// The card at `live_line` that a click opens or closes.
    pub(super) fn card_hit_at(&self, live_line: usize) -> Option<(ToolCardTarget, Range<usize>)> {
        self.cards
            .iter()
            .find(|card| card.openable && card.lines.contains(&live_line))
            .map(|card| (card.target.clone(), card.lines.clone()))
    }
}

impl From<LiveToolKey> for ToolCardTarget {
    fn from(key: LiveToolKey) -> Self {
        match key {
            LiveToolKey::Preview(index) => Self::Preview(index),
            LiveToolKey::Running(call_id) => Self::Running(call_id),
        }
    }
}
