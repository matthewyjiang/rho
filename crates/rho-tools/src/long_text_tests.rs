use pretty_assertions::assert_eq;

use super::*;

/// A stream of which `head` bytes were retained and the last `limit` of the
/// others kept.
fn captured(bytes: &[u8], head: usize, limit: usize) -> LongText {
    let mut tail = StreamTail::new(limit);
    for chunk in bytes[head..].chunks(3) {
        tail.push(chunk);
    }
    LongText::captured(&bytes[..head], &tail)
}

fn cut(text: &LongText, budget: usize) -> String {
    text.within(budget, |bytes| format!("[{bytes}]"))
}

// Covers: a cut names the exact bytes left out, falls on line ends unless one
// line is too long, and never splits a character, whether the middle is still
// there or was lost while capturing.
// Owner: pure unit (long output cut)
#[test]
fn cuts_on_line_ends_or_characters_and_counts_what_is_left_out() {
    let lines = "1234567\n".repeat(20);
    let windows = "123456\r\n".repeat(20);
    let wide = "é€😀".repeat(20);
    for (case, text, budget, expected) in [
        ("fits", "short", 5, "short".to_owned()),
        (
            "lines",
            &lines,
            61,
            format!("{0}[112]\n{0}{0}{0}{0}{0}", "1234567\n"),
        ),
        (
            "windows lines",
            &windows,
            61,
            format!("{0}[112]\n{0}{0}{0}{0}{0}", "123456\r\n"),
        ),
        (
            "one long line after a short one",
            &format!("a\n{}\n", "x".repeat(97)),
            27,
            format!("a\nxxx\n[80]\n{}\n", "x".repeat(14)),
        ),
        (
            "characters",
            &wide,
            47,
            "é€😀\n[140]\n😀é€😀é€😀é€😀".to_owned(),
        ),
        ("no room", &lines, 0, "[160]\n".to_owned()),
    ] {
        assert_eq!(cut(&LongText::whole(text), budget), expected, "{case}");
        // Every split of a character between what was retained, lost and kept.
        for head in 30..34 {
            for limit in 48..52 {
                if head + limit < text.len() {
                    let captured = captured(text.as_bytes(), head, limit);
                    assert_eq!(cut(&captured, budget), expected, "{case} {head} {limit}");
                }
            }
        }
    }
}
