use pretty_assertions::assert_eq;

use super::strip_escapes;

// Covers: a sequence other than a color shows as text, or one that never
// ends, as output cut at its size limit, hides the lines after it.
// Owner: pure unit (card text). A PTY shows one sequence at a time.
#[test]
fn escapes_leave_output_line_by_line() {
    for (output, shown) in [
        ("plain ✓\n", "plain ✓\n"),
        (
            "\x1b[1;31mred\x1b[0m\tplain ✓\n\x1b[0m\n",
            "red\tplain ✓\n\n",
        ),
        (
            "\x1b]8;;http://x\x1b\\link\x1b]8;;\x07 \x1b(Bend",
            "link end",
        ),
        ("a\x1b]0;title\nb\x1b[3\nc", "a\nb\nc"),
    ] {
        assert_eq!(strip_escapes(output), shown, "{output:?}");
    }
}
