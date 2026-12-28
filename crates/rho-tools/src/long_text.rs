//! Cuts long text, such as a command's output, down to its start and its end.
//!
//! A command says what went wrong last, so the end must survive. The start
//! says what ran and often holds the first of many errors.

use crate::process_stream::StreamTail;

/// The start gets one part in this many, the end the rest: how the TUI folds
/// a shell card, so the model and the reader lose the same part.
const START_PART: usize = 4;

/// The most of a stream's start that a result of `max` bytes shows.
pub(crate) fn most_start(max: usize) -> usize {
    max / START_PART
}

/// Text of which a middle part may already be gone.
#[derive(Debug)]
pub struct LongText {
    start: String,
    /// Bytes lost between `start` and `end`. The others count as decoded, where
    /// a byte that isn't UTF-8 takes three.
    lost: usize,
    end: String,
}

impl LongText {
    pub(crate) fn whole(text: impl Into<String>) -> Self {
        Self {
            start: text.into(),
            lost: 0,
            end: String::new(),
        }
    }

    /// A stream's retained start and what was kept of the bytes after it.
    pub fn captured(head: &[u8], tail: &StreamTail) -> Self {
        let lost = tail.lost();
        if lost == 0 {
            // Contiguous: one decode keeps a character the two share whole.
            let bytes = [head, tail.bytes()].concat();
            return Self::whole(String::from_utf8_lossy(&bytes));
        }
        // What is left of a character the loss cut in two is lost as well.
        let start = without_partial_char(head);
        let is_inside_char = |byte: &&u8| **byte & 0b1100_0000 == 0b1000_0000;
        let cut = tail
            .bytes()
            .iter()
            .take(3)
            .take_while(is_inside_char)
            .count();
        Self {
            start: String::from_utf8_lossy(start).into_owned(),
            lost: lost + head.len() - start.len() + cut,
            end: String::from_utf8_lossy(&tail.bytes()[cut..]).into_owned(),
        }
    }

    /// Without a character that `last`, the raw bytes the text ends with,
    /// holds only a part of: the rest may still come.
    pub(crate) fn without_partial_end(mut self, last: &[u8]) -> Self {
        if without_partial_char(last).len() < last.len() {
            let end = if self.lost == 0 {
                &mut self.start
            } else {
                &mut self.end
            };
            // Decoded, it is one replacement character.
            end.pop();
        }
        self
    }

    pub(crate) fn len(&self) -> usize {
        self.start.len() + self.lost + self.end.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The text if it fits in `budget` bytes, else its start and end around
    /// the line `note` makes of how many bytes are left out. Only a note
    /// longer than `budget` makes the result longer.
    pub(crate) fn within(&self, budget: usize, note: impl Fn(usize) -> String) -> String {
        if self.lost == 0 && self.len() <= budget {
            return self.start.clone();
        }
        // The count left out is below the length, so its note is no longer.
        let around = note(self.len()).len() + "\n\n".len();
        let room = budget.saturating_sub(around);
        let start = start_within(&self.start, most_start(room));
        let rest = if self.lost == 0 {
            &self.start[start.len()..]
        } else {
            &self.end
        };
        let end = end_within(rest, room - start.len());
        let left_out = self.len() - start.len() - end.len();
        let line_end = if start.is_empty() || start.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        format!("{start}{line_end}{}\n{end}", note(left_out))
    }
}

/// A command's stdout and stderr in `room` bytes together, each cut in its
/// middle, where the line `note` makes says how many bytes are left out. A
/// stream shorter than half the room stays whole and leaves the rest of its
/// half to the other.
pub fn streams_within(
    stdout: &LongText,
    stderr: &LongText,
    room: usize,
    note: impl Fn(usize) -> String,
) -> (String, String) {
    let share = |other: &LongText| room.saturating_sub(other.len()).max(room / 2);
    (
        stdout.within(share(stderr), &note),
        stderr.within(share(stdout), &note),
    )
}

/// The first bytes of `text`, at most `budget`, up to a line end unless that
/// costs over half of them, as in one huge line.
fn start_within(text: &str, budget: usize) -> &str {
    let kept = &text[..rho_sdk::floor_char_boundary(text, budget)];
    if kept.len() == text.len() {
        return kept;
    }
    match kept.rfind('\n') {
        Some(at) if (at + 1) * 2 >= kept.len() => &kept[..=at],
        _ => kept,
    }
}

/// The last bytes of `text`, at most `budget`, from a line start unless that
/// costs over half of them, as in one huge line.
pub fn end_within(text: &str, budget: usize) -> &str {
    let from = rho_sdk::ceil_char_boundary(text, text.len().saturating_sub(budget));
    let kept = &text[from..];
    if from == 0 || text[..from].ends_with('\n') {
        return kept;
    }
    match kept.find('\n') {
        Some(at) if at < kept.len() / 2 => &kept[at + 1..],
        _ => kept,
    }
}

/// `bytes` without a last UTF-8 character that is cut short.
fn without_partial_char(bytes: &[u8]) -> &[u8] {
    for back in 1..=bytes.len().min(3) {
        let at = bytes.len() - back;
        if bytes[at] & 0b1100_0000 == 0b1000_0000 {
            continue;
        }
        let width = bytes[at].leading_ones() as usize;
        return if width > back { &bytes[..at] } else { bytes };
    }
    bytes
}

#[cfg(test)]
#[path = "long_text_tests.rs"]
mod tests;
