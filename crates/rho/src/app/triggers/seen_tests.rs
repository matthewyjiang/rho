use pretty_assertions::assert_eq;

use super::{Room, Seen, REMEMBERED};

const ROOM: usize = 64_000;

/// Numbered lines `from..to`.
fn lines(from: usize, to: usize) -> String {
    (from..to).map(|line| format!("line {line}\n")).collect()
}

/// The new lines of `output` that fit in `max_bytes` beside `waiting`.
fn taken(seen: &mut Seen, output: &str, waiting: &str, max_bytes: usize) -> String {
    let mut room = Room::new(waiting.len(), max_bytes);
    let mut new = String::new();
    seen.take_new(output, |line| {
        let fits = room.fits_cut(line);
        if fits {
            room.push(line, &mut new);
        }
        fits
    });
    new
}

// Covers: an event told twice, or never
// Owner: pure unit
#[test]
fn only_lines_not_seen_before_are_new() {
    let mut seen = Seen::all("a\nb\n");
    // Each output in turn, and what is new in it.
    let outputs = [
        ("a\nb\n", ""),
        ("c\r\na\n\nd  \nc\n", "c\nd\n"),
        // Gone from one output and back in the next: still known.
        ("d\n", ""),
        ("a\nb\nc\nd\n", ""),
        // Nothing printed: over, and new when it comes back.
        ("\n  \n", ""),
        ("a\n", "a\n"),
    ];
    for (output, new) in outputs {
        assert_eq!(taken(&mut seen, output, "", ROOM), new, "{output:?}");
    }
}

// Covers: new lines past the size limit lost instead of told next time
// Owner: pure unit
#[test]
fn lines_past_the_limit_come_next_time() {
    let mut seen = Seen::default();
    let output = "one\ntwo\nthree\n4\n";
    assert_eq!(taken(&mut seen, output, "", 10), "one\ntwo\n");
    // The waiting lines take the room until a turn takes them.
    assert_eq!(taken(&mut seen, output, "one\ntwo\n", 10), "");
    assert_eq!(taken(&mut seen, output, "", 10), "three\n4\n");
    assert_eq!(taken(&mut seen, output, "", 10), "");

    // A line that never fits is cut rather than left for good.
    let long = "é".repeat(100);
    let cut = taken(&mut seen, &long, "", 50);
    assert!(cut.starts_with('é') && cut.len() <= 50, "{cut:?}");
    assert_eq!(taken(&mut seen, &long, "", 50), "");
}

// Covers: a long list telling its old lines again, and memory without end
// Owner: pure unit
#[test]
fn the_longest_unseen_lines_are_forgotten_first() {
    // More than is remembered in one output: all of it is.
    let long = lines(0, REMEMBERED + 500);
    let mut seen = Seen::all(&long);
    assert_eq!(taken(&mut seen, &long, "", ROOM), "");

    // Line 0 was printed again last, so the others go first.
    taken(&mut seen, "line 0\n", "", ROOM);
    let next = lines(5_000, 5_000 + REMEMBERED - 1);
    taken(&mut seen, &next, "", ROOM);
    assert_eq!(seen.0.len(), REMEMBERED);
    assert_eq!(taken(&mut seen, "line 0\nline 1\n", "", ROOM), "line 1\n");
}
