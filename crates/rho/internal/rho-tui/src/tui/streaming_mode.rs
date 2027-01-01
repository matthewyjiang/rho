//! Display-only release policy. Provider events and persisted output stay unchanged.

use super::App;

pub(super) use rho_sessions::config::StreamingMode;

impl App {
    pub(super) fn cycle_streaming_mode(&mut self) {
        self.set_streaming_mode(self.chat.streams.mode.next());
    }

    /// The cycle shortcut's change lasts until rho exits; it is not saved.
    pub(super) fn set_streaming_mode(&mut self, mode: StreamingMode) {
        self.info.services.settings.output_streaming = mode;
        self.chat.streams.mode_from_shortcut = true;
        self.apply_streaming_mode(mode);
        self.set_status(format!("output streaming: {}", mode.label()));
    }

    /// Reveals output as `mode` says from now on.
    pub(super) fn apply_streaming_mode(&mut self, mode: StreamingMode) {
        if self.chat.streams.mode != mode {
            // Reveal received text through the normal Markdown drain/preview path.
            // A preference change is not a message boundary: unfinished lines must
            // remain pending so continued fences and inline markup parse together.
            if let Some(kind) = self.chat.streams.current_stream_kind {
                self.chat.streams.flush_hold(kind);
            }
            self.chat.streams.mode = mode;
            self.chat.streams.clear_tick_deadline();
            if self.chat.streams.current_stream_kind.is_some() {
                self.chat.streams.stream_tick_deadline = Some(std::time::Instant::now());
            }
        }
    }
}

/// Incrementally finds blank-line boundaries, including whitespace-only CRLF lines.
/// Only newly appended bytes are scanned, even for a long unfinished paragraph.
#[derive(Default)]
pub(super) struct ParagraphBoundary {
    scanned: usize,
    line_has_text: bool,
    saw_newline: bool,
}

impl ParagraphBoundary {
    /// The caller must drain the returned prefix before appending more text.
    pub(super) fn release_end(&mut self, text: &str) -> usize {
        let mut end = 0;
        for (offset, byte) in text.as_bytes()[self.scanned..].iter().enumerate() {
            match byte {
                b'\n' => {
                    if self.saw_newline && !self.line_has_text {
                        end = self.scanned + offset + 1;
                    }
                    self.saw_newline = true;
                    self.line_has_text = false;
                }
                b' ' | b'\t' | b'\r' => {}
                _ => self.line_has_text = true,
            }
        }
        self.scanned = text.len() - end;
        end
    }
}

#[cfg(test)]
#[path = "streaming_mode_tests.rs"]
mod tests;
