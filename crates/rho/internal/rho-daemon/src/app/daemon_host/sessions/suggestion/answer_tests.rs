use pretty_assertions::assert_eq;

use super::{shown, MAX_CHARS};

// Covers: an answer that says nothing, or that could run something, hide
// something or link somewhere from the person's message box, is never
// shown, not even in part.
// Owner: the checks on a suggestion.
#[test]
fn only_a_plain_line_of_text_is_shown() {
    let longest = "é".repeat(MAX_CHARS);
    let too_long = "é".repeat(MAX_CHARS + 1);
    let cases = [
        ("Yes, commit it", Some("Yes, commit it")),
        ("  ship it\n", Some("ship it")),
        ("none of these, try again", Some("none of these, try again")),
        ("is 1/2 of $5 ok, a@b?", Some("is 1/2 of $5 ok, a@b?")),
        ("ja, mach weiter 👍", Some("ja, mach weiter 👍")),
        (&longest, Some(longest.as_str())),
        (&too_long, None),
        ("", None),
        (" \n", None),
        ("NONE", None),
        ("None.", None),
        ("commit it\nand push", None),
        ("commit it\rand push", None),
        ("commit it\u{2028}and push", None),
        ("commit it\u{2029}and push", None),
        ("commit\u{1b}[2J", None),
        ("commit\u{200b} it", None),
        ("commit \u{202e}ti", None),
        ("commit \u{e000}", None),
        ("commit \u{378}", None),
        ("read https://example.com", None),
        ("read www.example.com", None),
        ("/compact", None),
        (" !rm -rf .", None),
        ("$skill", None),
        ("@secrets.txt", None),
    ];
    for (answer, expected) in cases {
        assert_eq!(shown(answer), expected, "{answer:?}");
    }
}
