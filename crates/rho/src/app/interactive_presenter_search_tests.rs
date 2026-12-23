use pretty_assertions::assert_eq;

use super::result_count;

// Covers: a search card counted its result's rows, so paths, blank lines and
// the summary were matches, and a path with a `:` was a file of its own;
// a search that found nothing had 1 match.
// Owner: pure unit (search card).
#[test]
fn counts_come_from_the_search_summary() {
    for (case, content, want) in [
        (
            "matches under paths",
            "a:b/c:1.txt\n2 | x: y\nplain.txt\n1 | x\n2 | x\n\n3 matches in 2 files",
            Some("3 matches in 2 files"),
        ),
        (
            "one of each",
            "a.rs\n1 | x\n\n1 matches in 1 files",
            Some("1 match in 1 file"),
        ),
        (
            "rows held back",
            "a.rs\n1 | x\n... +2 more in this file\n\n1 matches shown (3 total) in 1 files (result limit reached; narrow the pattern, path, or glob)",
            Some("3 matches in 1 file · 1 shown"),
        ),
        ("paths alone", "a:1.rs\nb.rs\n\n2 files", Some("2 files")),
        (
            "paths cut short",
            "a.rs\n\n1 files (time limit reached)",
            Some("1 file"),
        ),
        ("no match", "no matches for 'x: y' under .", Some("0 matches")),
        (
            "no file",
            "no files matching '*.zip' under . (cancelled)",
            Some("0 files"),
        ),
        ("summary lost", "a.rs\n1 | 3 files\n[truncated]", None),
    ] {
        assert_eq!(
            result_count(content).map(|fact| fact.plain_text()).as_deref(),
            want,
            "{case}"
        );
    }
}
