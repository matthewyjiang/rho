//! What an edit tool tells the model about the text it saved: which lines
//! changed, and the lines at the edges of each changed place. What the model
//! just sent isn't repeated; what a host changed as it saved is shown.

use std::{fmt::Write, ops::Range};

use similar::{capture_diff_slices, Algorithm, DiffTag};

use super::{split_content_lines, LINE_BODY_SEP};
use crate::diff::MAX_DIFF_INPUT_BYTES;

/// Unchanged lines shown before and after a changed place.
const CONTEXT_LINES: usize = 2;

/// Numbered rows shown for one file of what the model sent: five places of one
/// line each. Their line numbers name the others.
const MAX_SENT_ROWS: usize = 25;

/// Numbered rows shown for one file of what a host changed, which the model
/// has not seen: as many as a formatter's usual few places take.
const MAX_HOST_ROWS: usize = 40;

/// Places whose line numbers are listed. With [`MAX_SENT_ROWS`], replacing 200
/// matches in a file of short lines answers with under 1 KB.
const MAX_LISTED_PLACES: usize = 50;

/// Bytes of one line shown. In this repository 1 of 100,000 lines of Rust and
/// 26 of 1,000 lines of Markdown are longer.
const MAX_ROW_BYTES: usize = 500;

/// One stretch of an old text and what replaced it in the new text, in bytes.
pub(crate) struct Splice {
    pub(crate) old: Range<usize>,
    pub(crate) new: Range<usize>,
}

/// One stretch of lines, from 0, and the lines that took its place.
struct LineChange {
    old: Range<usize>,
    new: Range<usize>,
}

/// Lines of a new text that differ from the old one, from 0. Empty where
/// lines were only removed: then it is the line that follows them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    lines: Range<usize>,
    /// How many old lines were here.
    removed: usize,
}

/// The parts of an edit tool's result that describe one saved file.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Receipt {
    /// How long the file is now, such as `12 lines`.
    pub(crate) length: String,
    /// Where the edit changed it, such as `lines 4, 9-12`; empty when it
    /// changed nothing, or when the whole file was sent.
    pub(crate) changed: String,
    /// Numbered lines, or empty when there is nothing the model must see.
    pub(crate) detail: String,
}

impl Receipt {
    /// Describes a file for which the tool sent `sent`, with its edits at
    /// `places`, and which holds `saved` now.
    pub(crate) fn new(places: &[Place], sent: &str, saved: &str) -> Self {
        let sent_lines = split_content_lines(sent);
        let saved_lines = split_content_lines(saved);
        let length = count(saved_lines.len(), "line");
        if sent_lines == saved_lines {
            let mut detail = String::new();
            if sent != saved {
                detail.push_str("The editor changed only line endings as it saved the file.\n");
            }
            detail.push_str(&rows(&saved_lines, places, Middle::AsSent));
            return Self {
                length,
                changed: line_list(places),
                detail: detail.trim_end_matches('\n').to_string(),
            };
        }

        let changes = line_changes(&sent_lines, &saved_lines);
        let edited: Vec<_> = places.iter().map(|place| moved(place, &changes)).collect();
        let differing: Vec<_> = changes
            .into_iter()
            .map(|change| Place {
                lines: change.new,
                removed: change.old.len(),
            })
            .collect();
        let detail = format!(
            "The editor changed the text as it saved the file. It differs from what you sent: {}\n{}",
            line_list(&differing),
            rows(&saved_lines, &differing, Middle::Shown)
        );
        Self {
            length,
            changed: line_list(&edited),
            detail: detail.trim_end_matches('\n').to_string(),
        }
    }
}

/// The places of `new` that `splices` changed, in order. Lines a splice left
/// as they were, at either end of it, don't count.
pub(crate) fn changed_places(old: &str, new: &str, splices: &[Splice]) -> Vec<Place> {
    let (old, new) = (Lines::of(old), Lines::of(new));
    let mut regions: Vec<LineChange> = Vec::with_capacity(splices.len());
    for splice in splices {
        let tight = without_common_lines(&old, &new, splice);
        let region = LineChange {
            old: old.holding(&tight.old),
            new: new.holding(&tight.new),
        };
        match regions.last_mut() {
            Some(last) if region.old.start < last.old.end || region.new.start < last.new.end => {
                last.old.end = last.old.end.max(region.old.end);
                last.new.end = last.new.end.max(region.new.end);
            }
            _ => regions.push(region),
        }
    }
    regions
        .into_iter()
        .filter_map(|region| {
            let (before, after) = common_ends(
                &old.pieces(region.old.clone()),
                &new.pieces(region.new.clone()),
            );
            let old_lines = old.content(region.old.start + before..region.old.end - after);
            let new_lines = new.content(region.new.start + before..region.new.end - after);
            (!old_lines.is_empty() || !new_lines.is_empty()).then_some(Place {
                lines: new_lines,
                removed: old_lines.len(),
            })
        })
        .collect()
}

/// Lists the 1-indexed lines that hold the bytes `starts` of `text`, in order.
pub(crate) fn lines_holding(text: &str, starts: impl Iterator<Item = usize>) -> String {
    let lines = Lines::of(text);
    let mut places: Vec<_> = starts
        .map(|start| Place {
            lines: lines.holding(&(start..start)),
            removed: 0,
        })
        .collect();
    places.dedup();
    line_list(&places)
}

/// A text cut into lines that keep their endings. A text that ends with a
/// newline has one more, empty line, so that every offset is in a line.
struct Lines<'t> {
    text: &'t str,
    starts: Vec<usize>,
}

impl<'t> Lines<'t> {
    fn of(text: &'t str) -> Self {
        let after_newlines = text.match_indices('\n').map(|(index, _)| index + 1);
        Self {
            text,
            starts: std::iter::once(0).chain(after_newlines).collect(),
        }
    }

    /// The lines that hold `bytes`, including the one its end is in.
    fn holding(&self, bytes: &Range<usize>) -> Range<usize> {
        let through = |offset| self.starts.partition_point(|start| *start <= offset);
        through(bytes.start) - 1..through(bytes.end)
    }

    fn pieces(&self, lines: Range<usize>) -> Vec<&'t str> {
        lines
            .map(|line| {
                let end = self.starts.get(line + 1).copied();
                &self.text[self.starts[line]..end.unwrap_or(self.text.len())]
            })
            .collect()
    }

    /// `lines` without the empty line after a final newline.
    fn content(&self, lines: Range<usize>) -> Range<usize> {
        let total = self.starts.len() - usize::from(self.starts.last() == Some(&self.text.len()));
        lines.start.min(total)..lines.end.min(total)
    }
}

/// `splice` without the lines at its ends that it sent back as they were,
/// such as the context lines of a patch.
fn without_common_lines(old: &Lines, new: &Lines, splice: &Splice) -> Splice {
    let old_pieces: Vec<_> = old.text[splice.old.clone()].split_inclusive('\n').collect();
    let new_pieces: Vec<_> = new.text[splice.new.clone()].split_inclusive('\n').collect();
    let (before, after) = common_ends(&old_pieces, &new_pieces);
    let bytes = |pieces: &[&str]| pieces.iter().map(|piece| piece.len()).sum::<usize>();
    let start = bytes(&old_pieces[..before]);
    let end = bytes(&old_pieces[old_pieces.len() - after..]);
    Splice {
        old: splice.old.start + start..splice.old.end - end,
        new: splice.new.start + start..splice.new.end - end,
    }
}

/// How many items `old` and `new` share at their start, and then at their end.
fn common_ends(old: &[&str], new: &[&str]) -> (usize, usize) {
    let same = |(old, new): &(&&str, &&str)| old == new;
    let before = old.iter().zip(new).take_while(same).count();
    let (old, new) = (&old[before..], &new[before..]);
    let after = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(same)
        .count();
    (before, after)
}

/// The stretches of lines in which `new` differs from `old`. Texts too long
/// to compare line by line get one stretch, from the first to the last.
fn line_changes(old: &[&str], new: &[&str]) -> Vec<LineChange> {
    let bytes = |lines: &[&str]| lines.iter().map(|line| line.len() + 1).sum::<usize>();
    if bytes(old) + bytes(new) > MAX_DIFF_INPUT_BYTES {
        let (before, after) = common_ends(old, new);
        return vec![LineChange {
            old: before..old.len() - after,
            new: before..new.len() - after,
        }];
    }
    capture_diff_slices(Algorithm::Myers, old, new)
        .into_iter()
        .filter(|change| change.tag() != DiffTag::Equal)
        .map(|change| LineChange {
            old: change.old_range(),
            new: change.new_range(),
        })
        .collect()
}

/// Where `place` is after `changes` to its text.
fn moved(place: &Place, changes: &[LineChange]) -> Place {
    let locate = |line: usize| {
        let passed = changes.partition_point(|change| change.old.end <= line);
        match changes.get(passed) {
            Some(change) if change.old.contains(&line) => change.new.clone(),
            _ => {
                let line = match passed.checked_sub(1).map(|last| &changes[last]) {
                    Some(last) => last.new.end + (line - last.old.end),
                    None => line,
                };
                line..line + 1
            }
        }
    };
    let start = locate(place.lines.start).start;
    let end = match place.lines.clone().last() {
        Some(last) => locate(last).end,
        None => start,
    };
    Place {
        lines: start..end,
        removed: place.removed,
    }
}

/// What to do with the lines between the first and last of a changed place.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Middle {
    /// Name them: they are what the model sent.
    AsSent,
    Shown,
}

/// The numbered lines of `places` and around them, one row a line, each row
/// ending with a newline. Names every line of a place that it leaves out.
fn rows(lines: &[&str], places: &[Place], middle: Middle) -> String {
    let mut out = String::new();
    let mut left = match middle {
        Middle::AsSent => MAX_SENT_ROWS,
        Middle::Shown => MAX_HOST_ROWS,
    };
    // The first line not written yet.
    let mut next = 0;
    for (index, place) in places.iter().enumerate() {
        let Range { start, end } = place.lines;
        let from = start.saturating_sub(CONTEXT_LINES).max(next);
        let to = places
            .get(index + 1)
            .map_or(lines.len(), |following| following.lines.start)
            .min(end + CONTEXT_LINES);
        let hidden = if middle == Middle::AsSent && end - start > 3 {
            start + 1..end - 1
        } else {
            end..end
        };
        let wanted = to - from - hidden.len();
        if wanted > left && index > 0 {
            out.push_str(&not_shown(places.len() - index, places.len(), from));
            return out;
        }
        if from > next && index > 0 {
            out.push_str("…\n");
        }
        for line in (from..hidden.start).chain(hidden.end..to).take(left) {
            if line == hidden.end && !hidden.is_empty() {
                writeln!(out, "… lines {}-{} as sent", hidden.start + 1, hidden.end)
                    .expect("writing to a String cannot fail");
            }
            if line == start && place.lines.is_empty() {
                out.push_str(&removed(place));
            }
            push_row(&mut out, line, lines[line]);
        }
        if to == start && place.lines.is_empty() {
            out.push_str(&removed(place));
        }
        if wanted > left {
            out.push_str(&not_shown(places.len(), places.len(), from + left));
            return out;
        }
        left -= wanted;
        next = to;
    }
    out
}

fn removed(place: &Place) -> String {
    format!("[{} removed]\n", count(place.removed, "line"))
}

fn not_shown(hidden: usize, total: usize, from: usize) -> String {
    format!(
        "\n[{hidden} of {total} changed places not shown in full, from line {} on; re-read with offset/limit]\n",
        from + 1
    )
}

fn push_row(out: &mut String, line: usize, text: &str) {
    let number = line + 1;
    let shown = &text[..rho_sdk::floor_char_boundary(text, MAX_ROW_BYTES)];
    write!(out, "{number}{LINE_BODY_SEP}{shown}").expect("writing to a String cannot fail");
    if shown.len() < text.len() {
        write!(
            out,
            "… [{} of {} bytes shown; re-read with offset {number}, limit 1]",
            shown.len(),
            text.len()
        )
        .expect("writing to a String cannot fail");
    }
    out.push('\n');
}

/// Names the lines of `places`, such as `lines 4, 9-12, after 20`.
fn line_list(places: &[Place]) -> String {
    let only_removed = places.iter().all(|place| place.lines.is_empty());
    let names: Vec<_> = places
        .iter()
        .take(MAX_LISTED_PLACES)
        .map(|place| match place.lines.len() {
            0 if only_removed => place.lines.start.to_string(),
            0 => format!("after {}", place.lines.start),
            1 => place.lines.end.to_string(),
            _ => format!("{}-{}", place.lines.start + 1, place.lines.end),
        })
        .collect();
    let noun = match places {
        [] => return String::new(),
        [place] if place.lines.len() < 2 => "line",
        _ => "lines",
    };
    let after = if only_removed { "after " } else { "" };
    let more = match places.len() - names.len() {
        0 => String::new(),
        more => format!(" and {more} more below"),
    };
    format!("{after}{noun} {}{more}", names.join(", "))
}

fn count(number: usize, noun: &str) -> String {
    let plural = if number == 1 { "" } else { "s" };
    format!("{number} {noun}{plural}")
}

#[cfg(test)]
#[path = "changed_tests.rs"]
mod tests;
