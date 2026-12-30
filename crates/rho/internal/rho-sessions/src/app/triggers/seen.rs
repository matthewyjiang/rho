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
        seen.take_new(output, "", usize::MAX);
        seen
    }

    /// The lines of `output` that are new, each once and in order, to follow
    /// `waiting`, the new lines no turn has taken yet; remembered from now on.
    ///
    /// Both together stay within `max_bytes`. New lines past it are not
    /// remembered, so a later output brings them again; only a line too long
    /// to ever fit is cut. An output without lines clears the memory: what
    /// was wrong is over, and is new when it comes back.
    pub(super) fn take_new(&mut self, output: &str, waiting: &str, max_bytes: usize) -> String {
        let mut printed = HashSet::new();
        let lines: Vec<(u64, &str)> = output
            .lines()
            .map(str::trim_end)
            .filter(|line| !line.is_empty())
            .map(|line| (hash(line), line))
            .filter(|(hash, _)| printed.insert(*hash))
            .collect();
        if lines.is_empty() {
            self.0.clear();
            return String::new();
        }
        let known: HashSet<u64> = self.0.iter().copied().collect();
        let mut new = String::new();
        let mut kept = Vec::with_capacity(lines.len());
        let mut full = false;
        for (hash, line) in lines {
            if !known.contains(&hash) {
                let used = waiting.len() + new.len();
                // Each line with the newline that ends it.
                full = full || (used > 0 && used + line.len() + 1 > max_bytes);
                if full {
                    continue;
                }
                push_line(&mut new, line, max_bytes);
            }
            kept.push(hash);
        }
        self.0.retain(|hash| !printed.contains(hash));
        let remembered = REMEMBERED.max(kept.len());
        self.0.append(&mut kept);
        self.0.drain(..self.0.len().saturating_sub(remembered));
        new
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
