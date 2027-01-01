//! Streaming text, completed rows and notices share one ordering boundary.
use super::Conversation;
use crate::tui::{
    markdown_image::markdown_image_suffix_may_have_changed, render::padded_content_width,
    stream::StreamFragment, turn_end::TurnReceipt, AssistantEntry, Entry, LiveStreamPreview,
    ReasoningEntry, StreamKind,
};
use std::time::Instant;
impl Conversation {
    pub(in crate::tui) fn open_stream_tail(&self, show_reasoning: bool) -> bool {
        match self.streams.current_stream_kind {
            None => false,
            Some(StreamKind::Assistant) => {
                matches!(self.last(), Some(Entry::Assistant(_)))
                    && self.closed_rows != Some(self.len())
            }
            Some(StreamKind::Reasoning) => {
                show_reasoning
                    && matches!(
                        self.last(),
                        Some(Entry::Reasoning(reasoning)) if !reasoning.text.is_empty()
                    )
            }
        }
    }

    pub(in crate::tui) fn reopen_rows(&mut self) {
        self.closed_rows = None;
    }
    pub(in crate::tui) fn reset_streams(&mut self) {
        self.flush_pending_notices();
        self.streams.reset();
        // Discard an unfinished reasoning phase. Callers that should keep a
        // summary must finalize before reset (for example `finish_streams`).
        self.reasoning.reset();
    }

    pub(in crate::tui) fn switch_stream_kind(&mut self, kind: StreamKind) -> bool {
        let inserted = if self
            .streams
            .current_stream_kind
            .is_some_and(|current| current != kind)
        {
            self.finish_current_stream()
        } else {
            false
        };
        // Closing into assistant ends the reasoning phase so the thought
        // footer lands after any finished reasoning text.
        let thought = if kind == StreamKind::Assistant
            && self.streams.current_stream_kind != Some(StreamKind::Assistant)
        {
            self.close_reasoning_phase()
        } else {
            false
        };
        self.streams.current_stream_kind = Some(kind);
        self.streams.schedule_tick(kind, Instant::now());
        inserted || thought
    }

    pub(in crate::tui) fn drain_stream(&mut self, width: usize, kind: StreamKind) -> bool {
        let inner_width = padded_content_width(width);
        let in_code_block = self.streams.code_fence(kind).is_open();
        let fragment = self
            .streams
            .stream_mut(kind)
            .drain_renderable_markdown(inner_width, in_code_block);
        if let Some(fragment) = fragment {
            self.streams.set_live_preview(None);
            self.insert_stream_fragment(fragment, kind);
            true
        } else {
            false
        }
    }

    fn finish_current_stream(&mut self) -> bool {
        self.streams
            .current_stream_kind
            .is_some_and(|kind| self.finish_stream(kind))
    }

    pub(in crate::tui) fn refresh_stream_preview(
        &mut self,
        width: usize,
        kind: StreamKind,
    ) -> bool {
        let inner_width = padded_content_width(width);
        let in_code_block = self.streams.code_fence(kind).is_open();
        let preview = self
            .streams
            .stream(kind)
            .drain_preview_markdown(inner_width, in_code_block);
        if let Some(preview) = preview {
            self.streams.set_live_preview(Some(LiveStreamPreview {
                kind,
                text: preview.render_text().to_string(),
                line_start: preview.line_start(),
                include_leading_blank: preview.include_leading_blank(),
            }));
            true
        } else if self.streams.live_stream_preview.is_some() {
            self.streams.set_live_preview(None);
            true
        } else {
            false
        }
    }

    /// Writes `text`, replayed, as more of the message the running turn's
    /// stream of `kind` shows. It goes through that stream, whole and at
    /// once, so the stream's fence, wrap, and emitted text account for it
    /// when live text continues the message.
    pub(in crate::tui) fn continue_stream_with_replayed(&mut self, kind: StreamKind, text: &str) {
        self.streams.stream_mut(kind).push_delta(text);
        if let Some(fragment) = self.streams.stream_mut(kind).finish() {
            self.insert_stream_fragment(fragment, kind);
        }
    }

    /// Appends `entry` as a row of its own, even after a row of its kind
    /// that it would otherwise extend: a new message starts a new row.
    pub(in crate::tui) fn open_transcript_row(&mut self, entry: Entry) {
        self.invalidate_from(self.len());
        self.transcript.push(entry);
    }
    pub(in crate::tui) fn push_transcript_entry(&mut self, entry: Entry) {
        let len = self.len();
        let index = len.saturating_sub(1);
        match (self.transcript.last_mut(), entry) {
            (Some(Entry::Assistant(previous)), Entry::Assistant(next))
                if previous.receipt.is_none()
                    && next.receipt.is_none()
                    && self.closed_rows != Some(len) =>
            {
                previous.push_str(&next.text);
                self.lines.entry_appended(index);
                if markdown_image_suffix_may_have_changed(&previous.text, &next.text) {
                    self.mark_images_dirty(index);
                }
            }
            (Some(Entry::Reasoning(previous)), Entry::Reasoning(next))
                if previous.thought_for.is_none() =>
            {
                previous.text.push_str(&next.text);
                previous.thought_for = next.thought_for;
                if previous.thought_for.is_some() {
                    // A duration adds a footer the incremental renderer cannot append.
                    self.lines.invalidate_from(index);
                } else {
                    self.lines.entry_appended(index);
                }
            }
            (previous, entry) => {
                // A closed assistant row may now need its trailing separator.
                let first = if matches!(
                    (&previous, &entry),
                    (Some(Entry::Assistant(_)), Entry::Assistant(_))
                ) {
                    index
                } else {
                    len
                };
                self.lines.invalidate_from(first);
                if matches!(entry, Entry::Assistant(_)) {
                    self.mark_images_dirty(first);
                }
                self.transcript.push(entry);
            }
        }
    }
    pub(in crate::tui) fn finish_streams(&mut self) -> bool {
        let text_finished = self.finish_stream_text();
        let notices_finished = self.flush_pending_notices();
        text_finished || notices_finished
    }

    /// Final answers may still supply missing text; reconcile it before notices.
    pub(in crate::tui) fn finish_stream_text(&mut self) -> bool {
        let reasoning_finished = self.finish_stream(StreamKind::Reasoning);
        let assistant_finished = self.finish_stream(StreamKind::Assistant);
        self.streams.current_stream_kind = None;
        self.streams.clear_tick_deadline();
        self.streams.set_live_preview(None);
        let thought = self.close_reasoning_phase();
        reasoning_finished || assistant_finished || thought
    }

    /// Ends the current reasoning stretch, attaching or inserting a thought duration.
    fn close_reasoning_phase(&mut self) -> bool {
        let Some(elapsed) = self.reasoning.finalize() else {
            return false;
        };
        match self.transcript.last_mut() {
            Some(Entry::Reasoning(reasoning)) if reasoning.thought_for.is_none() => {
                reasoning.thought_for = Some(elapsed);
                let index = self.len().saturating_sub(1);
                self.lines.invalidate_from(index);
                true
            }
            _ => {
                self.record(Entry::Reasoning(ReasoningEntry::summary_only(elapsed)));
                true
            }
        }
    }

    /// Stamps this turn's last open assistant row, or inserts the receipt alone.
    ///
    /// Generated-image tool rows can sit after the answer, so this searches
    /// backward from the turn tail. Missing `turn_start` never scans
    /// earlier history.
    pub(in crate::tui) fn attach_turn_receipt(&mut self, receipt: TurnReceipt) {
        let Some(start) = self.turn_start else {
            self.record(Entry::Assistant(AssistantEntry::receipt_only(receipt)));
            return;
        };
        let start = start.min(self.len());
        if let Some(index) =
            self.entries()[start..]
                .iter()
                .enumerate()
                .rev()
                .find_map(|(offset, entry)| match entry {
                    Entry::Assistant(assistant) if assistant.receipt.is_none() => {
                        Some(start + offset)
                    }
                    _ => None,
                })
        {
            if let Entry::Assistant(assistant) = &mut self.entries_mut()[index] {
                assistant.receipt = Some(receipt);
            }
            self.lines.invalidate_from(index);
            return;
        }
        self.record(Entry::Assistant(AssistantEntry::receipt_only(receipt)));
    }

    fn finish_stream(&mut self, kind: StreamKind) -> bool {
        if self.streams.current_stream_kind == Some(kind) {
            self.streams.flush_hold(kind);
        }
        let fragment = self.streams.stream_mut(kind).finish();
        self.streams.clear_tick_deadline();
        if let Some(fragment) = fragment {
            self.streams.set_live_preview(None);
            self.insert_stream_fragment(fragment, kind);
            true
        } else {
            false
        }
    }

    fn insert_stream_fragment(&mut self, fragment: StreamFragment, kind: StreamKind) {
        let render_text = fragment.render_text();
        if !render_text.is_empty() {
            self.streams.advance_code_fence(kind, render_text);
        }
        let text = fragment.into_text();
        self.push_transcript_entry(kind.entry(text));
    }

    pub(in crate::tui) fn record(&mut self, entry: Entry) {
        // Runtime boundary displays arrive through BoundaryInputApplied in
        // event order. Local notices must also wait while a message is open,
        // including between deltas when no text remains in the typewriter.
        match entry {
            Entry::Notice(text)
                if self.streams.current_stream_kind.is_some()
                    || !self.streams.hold.is_empty()
                    || !self.streams.assistant_stream.pending_text().is_empty()
                    || !self.streams.reasoning_stream.pending_text().is_empty() =>
            {
                self.streams.pending_notices.push(text);
            }
            entry => self.push_transcript_entry(entry),
        }
    }

    fn flush_pending_notices(&mut self) -> bool {
        let changed = !self.streams.pending_notices.is_empty();
        for notice in std::mem::take(&mut self.streams.pending_notices) {
            self.push_transcript_entry(Entry::Notice(notice));
        }
        changed
    }
}
