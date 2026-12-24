use super::decode;
use pretty_assertions::assert_eq;

// Covers: a page that logs half an emoji closing the connection every
// session's tabs share, as its message is no JSON serde reads.
// Owner: browser connection
#[test]
fn half_a_surrogate_pair_reads_as_a_replacement() {
    let cases = [
        (r#""\ud83d""#, Some("\u{fffd}")),
        (r#""a\ude00\ud83db""#, Some("a\u{fffd}\u{fffd}b")),
        (r#""\ud83d\ud83d\ude00""#, Some("\u{fffd}😀")),
        // An escaped backslash, then plain text.
        (r#""\\ud83d \ud83d""#, Some("\\ud83d \u{fffd}")),
        (r#""\ud83d"#, None),
        ("nonsense", None),
    ];
    for (json, expected) in cases {
        let decoded = decode::<String>(json.as_bytes()).ok();
        assert_eq!(decoded.as_deref(), expected, "{json}");
    }
}
