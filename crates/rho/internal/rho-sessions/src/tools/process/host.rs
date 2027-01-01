//! Display metadata and retained output for clients, independent of agent polls.

use super::{manager::snapshot, ProcessManager};

impl ProcessManager {
    /// Retained output from chunk `cursor` on for the host peek view; a host
    /// that keeps the earlier chunks itself passes where it left off.
    ///
    /// Host UI only. Unlike [`Self::poll_bounded`], this does not wait, mark a
    /// terminal process observed, or consume an agent-visible cursor.
    pub fn host_view_from(&self, id: &str, cursor: u64) -> Result<super::HostProcessView, String> {
        let rec = self.get(id)?;
        let mut snapshot = snapshot(&rec, cursor);
        // Chunk by chunk, as the host appends them: a secret two reads
        // split shows here unmasked, to the people the session's clients
        // show it to, never to the agent.
        for chunk in &mut snapshot.chunks {
            chunk.text = self.text_filter.filter(&chunk.text).into_owned();
        }
        let record = rec.lock().unwrap();
        let (elapsed_seconds, quiet_seconds) = record.host_timing();
        Ok(super::HostProcessView {
            snapshot,
            elapsed_seconds,
            quiet_seconds,
        })
    }

    pub(super) fn display_title(&self, title: Option<String>) -> Option<String> {
        let title = title?.split_whitespace().collect::<Vec<_>>().join(" ");
        (!title.is_empty()).then(|| self.text_filter.filter(&title).into_owned())
    }

    /// The name the agent gave the command, independent of its output.
    pub fn title(&self, id: &str) -> Option<String> {
        self.get(id).ok()?.lock().unwrap().title.clone()
    }

    /// Read only the last nonblank line, across chunk boundaries. Like
    /// `host_view_from`, this never takes output from the agent's cursor.
    pub fn preview(&self, id: &str) -> Option<String> {
        // Two widths of a 260 px process panel (~40 Latin characters).
        const PREVIEW_CHARS: usize = 80;
        let record = self.get(id).ok()?;
        let record = record.lock().unwrap();
        // Read backwards only until the line or the panel ends. Keep the
        // boundary chunk intact so clipping doesn't defeat the text filter.
        let mut parts = Vec::new();
        let mut remaining = PREVIEW_CHARS;
        for item in record.chunks.iter().rev() {
            let mut text = item.chunk.text.as_str();
            if parts.is_empty() {
                text = text.trim_end();
                if text.is_empty() {
                    continue;
                }
            }
            if let Some((_, last)) = text.rsplit_once(['\r', '\n']) {
                parts.push(last);
                break;
            }
            parts.push(text);
            remaining -= text.chars().take(remaining).count();
            if remaining == 0 {
                break;
            }
        }
        if parts.is_empty() {
            return None;
        }
        parts.reverse();
        let line = parts.concat();
        drop(record);
        let line = self.text_filter.filter(line.trim_start());
        let start = line
            .char_indices()
            .rev()
            .nth(PREVIEW_CHARS - 1)
            .map_or(0, |(at, _)| at);
        Some(line[start..].to_owned())
    }
}
