//! Which lines of a check's output are new: those not among the lines its
//! earlier outputs held, as far back as rho remembers.

use std::collections::HashSet;

use rho_sdk::TRUNCATION_MARKER;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// How many distinct lines of a check rho remembers, or all of its last
/// output, if that is more. A list cut to its newest entries can bring an
/// old line back, which stays known for this long. At 8 bytes a line, and at
/// most 20 as JSON, the state file holds 40 kB for each trigger.
const REMEMBERED: usize = 2_000;

/// The lines a check printed, by hash, the longest unseen first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct Seen(Vec<u64>);

impl Seen {
    /// The memory of a check that printed `output`, none of it new.
    pub(super) fn all(output: &str) -> Self {
        let mut seen = Self::default();
        seen.take_new(output, |_| true);
        seen
    }

    /// Has `take` take the lines of `output` that are new, each once and in
    /// order. Those it takes are remembered from now on; one it leaves is
    /// not, so a later output brings it again. An output without lines clears
    /// the memory: what was wrong is over, and is new when it comes back.
    pub(super) fn take_new(&mut self, output: &str, mut take: impl FnMut(&str) -> bool) {
        let mut printed = HashSet::new();
        let lines: Vec<(u64, &str)> = lines_of(output)
            .map(|line| (hash(line), line))
            .filter(|(hash, _)| printed.insert(*hash))
            .collect();
        if lines.is_empty() {
            self.0.clear();
            return;
        }
        let known: HashSet<u64> = self.0.iter().copied().collect();
        let mut kept = Vec::with_capacity(lines.len());
        for (hash, line) in lines {
            if known.contains(&hash) || take(line) {
                kept.push(hash);
            }
        }
        self.0.retain(|hash| !printed.contains(hash));
        let remembered = REMEMBERED.max(kept.len());
        self.0.append(&mut kept);
        self.0.drain(..self.0.len().saturating_sub(remembered));
    }
}

/// The lines of `text` that say something.
pub(super) fn lines_of(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
}

/// The bytes that new lines may take beside what waits already.
pub(super) struct Room {
    used: usize,
    max_bytes: usize,
    full: bool,
}

impl Room {
    pub(super) fn new(used: usize, max_bytes: usize) -> Self {
        Self {
            used,
            max_bytes,
            full: false,
        }
    }

    /// Whether `line` may still come, whole. Once one may not, none after it
    /// may, so that they come in order.
    pub(super) fn fits(&mut self, line: &str) -> bool {
        // Each line with the newline that ends it.
        self.full = self.full || self.used + line.len() + 1 > self.max_bytes;
        !self.full
    }

    /// [`Self::fits`], or it is alone and too long to ever fit, so comes cut.
    pub(super) fn fits_cut(&mut self, line: &str) -> bool {
        (self.used == 0 && !self.full) || self.fits(line)
    }

    /// Adds `line`, which fits, to `text`.
    pub(super) fn push(&mut self, line: &str, text: &mut String) {
        let before = text.len();
        push_line(text, line, self.max_bytes);
        self.used += text.len() - before;
    }
}

/// `text`, which came with a run instead of a check's lines, cut to
/// `max_bytes` if it is longer.
pub(super) fn fitted(text: &str, max_bytes: usize) -> String {
    let mut fitted = String::new();
    if !text.trim().is_empty() {
        push_line(&mut fitted, text.trim_end(), max_bytes);
    }
    fitted
}

/// Adds `line` to `text`, cut to `max_bytes` if it is longer by itself.
fn push_line(text: &mut String, line: &str, max_bytes: usize) {
    if line.len() < max_bytes {
        text.push_str(line);
    } else {
        let room = max_bytes.saturating_sub(TRUNCATION_MARKER.len() + 1);
        text.push_str(&line[..line.floor_char_boundary(room)]);
        text.push_str(TRUNCATION_MARKER);
    }
    text.push('\n');
}

/// The first 8 bytes of the line's SHA-256, so that a line someone else
/// wrote can't be made to pass for one already seen.
fn hash(line: &str) -> u64 {
    let digest = Sha256::digest(line.as_bytes());
    digest
        .iter()
        .take(8)
        .fold(0, |hash, byte| hash << 8 | u64::from(*byte))
}

#[cfg(test)]
#[path = "seen_tests.rs"]
mod tests;
