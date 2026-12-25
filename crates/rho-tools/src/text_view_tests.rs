use pretty_assertions::assert_eq;

use super::*;

// Covers: empty and trailing-newline files must not invent phantom content lines
// Owner: text view
#[test]
fn split_content_lines_handles_empty_and_trailing_newline() {
    assert!(split_content_lines("").is_empty());
    assert_eq!(split_content_lines("a\nb"), vec!["a", "b"]);
    assert_eq!(split_content_lines("a\nb\n"), vec!["a", "b"]);
    assert_eq!(split_content_lines("\n"), vec![""]);
    assert_eq!(split_content_lines("a\r\nb\r\n"), vec!["a", "b"]);

    assert_eq!(
        iter_content_lines("").collect::<Vec<_>>(),
        Vec::<&str>::new()
    );
    assert_eq!(
        iter_content_lines("a\nb").collect::<Vec<_>>(),
        vec!["a", "b"]
    );
    assert_eq!(
        iter_content_lines("a\nb\n").collect::<Vec<_>>(),
        vec!["a", "b"]
    );
    assert_eq!(iter_content_lines("\n").collect::<Vec<_>>(), vec![""]);
    assert_eq!(
        iter_content_lines("a\r\nb\r\n").collect::<Vec<_>>(),
        vec!["a", "b"]
    );
}

// Covers: numbered reads keep absolute line numbers under a path header
// Owner: text view
#[test]
fn numbered_view_uses_absolute_lines_and_path_header() {
    let text = "one\ntwo\nthree\nfour\n";
    let view = format_numbered_view("src/a.rs", text, Some(2), Some(2)).unwrap();
    assert_eq!(
        view,
        "src/a.rs\n2:two\n3:three\n\n[lines 2-3 of 4 shown; re-read with a different offset or limit for the rest]"
    );
}

// Covers: a budget-cut read keeps the model text of an ordinary truncation,
// while the window keeps only rows that text shows whole and that fit as JSON
// Owner: text view
#[test]
fn bounded_render_keeps_rows_shown_whole() {
    let short = "one\ntwo\nthree\n";
    let numbered = "x\n".repeat(100_003);
    let long_header = "h".repeat(50);
    // Window JSON `{"start_line":1,"lines":[],"total_lines":3}` is 43 bytes and
    // `"one"` adds 5, so `short` (24 bytes of text) is bounded by JSON. Rows
    // `\n100000:x` are 9 text bytes but 4 JSON bytes, so under a 50-byte header
    // a 70-byte budget ends after two whole rows (50 + 9 + 9) by text.
    let cases = [
        (
            short,
            "f.rs",
            None,
            usize::MAX,
            Some(&["one", "two", "three"][..]),
        ),
        (short, "f.rs", None, 48, Some(&["one"][..])),
        (short, "f.rs", None, 42, None),
        (short, "f.rs", None, 5, None),
        (
            numbered.as_str(),
            long_header.as_str(),
            Some(100_000),
            70,
            Some(&["x", "x"][..]),
        ),
    ];
    for (text, header, offset, budget, expected_lines) in cases {
        let limit = offset.map(|_| 3);
        let start = offset.unwrap_or(1);
        let total = split_content_lines(text).len();
        let expected_text = crate::tool::truncate(
            format_numbered_view(header, text, offset, limit).unwrap(),
            budget,
        );
        let expected_window = expected_lines.map(|lines| {
            let lines = lines.iter().copied().map(Cow::Borrowed).collect();
            TextWindow::new(start, lines, total).unwrap()
        });
        let bounded = select_window(text, offset, limit)
            .unwrap()
            .render_bounded(header, budget);
        assert_eq!(bounded, (expected_text, expected_window), "budget={budget}");
    }
}
