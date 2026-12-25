use pretty_assertions::assert_eq;

use super::*;

fn found(value: u64, label: &str, detail: Option<&str>) -> ToolFact {
    ToolFact::Count {
        label: label.into(),
        value,
        detail: detail.map(str::to_owned),
    }
}

fn why(text: &str) -> ToolFact {
    ToolFact::Meta { text: text.into() }
}

// Covers: a search card says its count once, under its header, and keeps why
// the search stopped early; output cut before its summary shows whole
// Owner: pure unit (presenter)
#[test]
fn search_cards_say_their_count_once() {
    let cases = [
        (
            "a.rs\n1 | x\n\n1 matches in 1 files",
            vec![found(1, "match", Some("in 1 file"))],
            vec!["a.rs", "1 | x"],
        ),
        (
            "a.rs\n1 | x\n... +2 more in this file\n\n1 matches shown (3 total) in 1 files (1 files truncated by max_per_file; raise max_per_file or narrow the pattern)",
            vec![
                found(3, "matches", Some("in 1 file · 1 shown")),
                why("1 files truncated by max_per_file; raise max_per_file or narrow the pattern"),
            ],
            vec!["a.rs", "1 | x", "... +2 more in this file"],
        ),
        (
            "a.rs\nb.rs\n\n2 files (time limit reached)",
            vec![found(2, "files", None), why("time limit reached")],
            vec!["a.rs", "b.rs"],
        ),
        (
            "no matches for 'x\ny' under .",
            vec![found(0, "matches", None)],
            vec![],
        ),
        (
            "no matches for 'x' under . (cancelled)",
            vec![why("no matches for 'x' under . (cancelled)")],
            vec![],
        ),
        ("a.rs\n1 | x", vec![], vec!["a.rs", "1 | x"]),
    ];
    let view = ToolView {
        kind: ToolKind::Grep,
        name: "grep".into(),
        arguments: serde_json::json!({ "pattern": "x" }),
        metadata: Default::default(),
    };
    for (content, facts, lines) in cases {
        let card = search_result_card(&view, content, /*ok*/ true, std::path::Path::new("."));
        assert_eq!(
            (card.facts, card.body.plain_lines()),
            (
                facts,
                lines.into_iter().map(str::to_owned).collect::<Vec<_>>()
            ),
            "{content}"
        );
    }
}
