//! Rows below the transcript's entries: running tools and the text still
//! coming in, with the cards among them.

use std::ops::Range;

use ratatui::text::Line;

use super::Conversation;
use crate::tui::{
    feed_image::RenderedImagePlacement,
    history_cache::HistoryRenderSettings,
    render::{pad_display_line, padded_content_width, styled_line, LineFill},
    tool_call_batch::LiveToolKey,
    tool_card_hover::ToolCardTarget,
    tool_output_ui::{card_has_output, tool_output_toggleable},
    ReasoningChrome, StreamKind,
};

/// Live history paint output: lines plus the card spans in that walk.
#[derive(Default)]
pub(in crate::tui) struct LiveHistory {
    pub(in crate::tui) lines: Vec<Line<'static>>,
    pub(in crate::tui) decoration_rows: Vec<usize>,
    pub(in crate::tui) cards: Vec<LiveCard>,
    /// Pictures of the surfaces, by row of `lines`.
    pub(in crate::tui) pictures: Vec<RenderedImagePlacement>,
    /// The focused part of a surface, relative to the start of `lines`.
    pub(in crate::tui) surface_focus: Option<Range<usize>>,
    pub(in crate::tui) surfaces: std::collections::HashMap<String, Range<usize>>,
}

pub(in crate::tui) struct LiveCard {
    pub(in crate::tui) target: ToolCardTarget,
    /// Relative to the start of [`LiveHistory::lines`].
    pub(in crate::tui) lines: Range<usize>,
    /// It hides rows, or shows ones that it can hide again.
    pub(in crate::tui) openable: bool,
    pub(in crate::tui) expanded: bool,
    /// It has output to copy.
    pub(in crate::tui) has_output: bool,
}

impl From<LiveToolKey> for ToolCardTarget {
    fn from(key: LiveToolKey) -> Self {
        match key {
            LiveToolKey::Preview(index) => Self::Preview(index),
            LiveToolKey::Running(call_id) => Self::Running(call_id),
        }
    }
}

impl Conversation {
    /// A live tool needs a separator from an unfinished row, but a preview
    /// continues the row directly.
    pub(in crate::tui) fn live_rows(
        &self,
        settings: HistoryRenderSettings,
        shell_count: usize,
    ) -> LiveHistory {
        let mut live = LiveHistory::default();
        let has_tools = (!settings.zen_mode && shell_count > 0)
            || (settings.shows_work() && self.tools.live_entries().next().is_some());
        if has_tools && self.open_stream_tail(/*show_reasoning*/ true) {
            live.lines.push(Line::raw(""));
        }
        live
    }

    pub(in crate::tui) fn append_live_tools(
        &mut self,
        live: &mut LiveHistory,
        settings: HistoryRenderSettings,
    ) {
        if settings.shows_work() {
            self.tools.for_each_live_mut(|key, pending| {
                let start = live.lines.len();
                let rendered = pending.rendered_lines(
                    settings.width,
                    settings.max_tool_output_lines,
                    settings.max_image_height,
                );
                live.lines.extend_from_slice(rendered);
                live.cards.push(LiveCard {
                    target: key.into(),
                    lines: start..live.lines.len(),
                    openable: tool_output_toggleable(
                        pending,
                        settings.max_tool_output_lines,
                        settings.width,
                    ),
                    has_output: card_has_output(pending),
                    expanded: pending.expanded,
                });
            });
        }
    }

    pub(in crate::tui) fn append_preview(
        &mut self,
        live: &mut LiveHistory,
        settings: HistoryRenderSettings,
        reasoning: ReasoningChrome,
    ) {
        let show = self
            .streams
            .live_stream_preview
            .as_ref()
            .is_some_and(|preview| match preview.kind {
                StreamKind::Assistant => !settings.transcript.only_messages(),
                StreamKind::Reasoning => reasoning == ReasoningChrome::FullText,
            });
        if show {
            live.lines
                .extend_from_slice(self.streams.cached_preview_lines(settings.width));
        }
        if self.reasoning.is_open() && reasoning == ReasoningChrome::ThinkingPlaceholder {
            live.lines.push(pad_display_line(styled_line(
                "Thinking...".into(),
                padded_content_width(settings.width),
                StreamKind::Reasoning.style(),
                LineFill::Natural,
            )));
        }
    }
}
