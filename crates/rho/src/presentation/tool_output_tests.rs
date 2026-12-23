use pretty_assertions::assert_eq;
use rho_protocol::display::{
    DiffRow, DiffRowKind, ToolBody, ToolCard, ToolCardStatus, ToolFact, ToolFamily, ToolHeader,
};

use super::strip_escapes;

// Covers: every kind of escape sequence leaves the output it decorates,
// also one that the output's size limit cut short, while a diff keeps the
// escapes of the file it shows.
// Owner: pure unit (card text). A PTY shows one sequence at a time.
#[test]
fn escapes_leave_output_but_not_file_content() {
    let card = |fact: &str, body| {
        ToolCard::new(
            ToolCardStatus::Ok,
            ToolFamily::FileCommand,
            ToolHeader::shell("$", None),
        )
        .with_facts(vec![ToolFact::Error { text: fact.into() }])
        .with_body(body)
    };
    let lines = |lines: &[&str]| ToolBody::Lines(lines.iter().map(|&line| line.into()).collect());
    let diff = || ToolBody::Diff(vec![DiffRow::new(DiffRowKind::Added, Some(1), "\x1b[1mx")]);
    for (body, shown) in [
        (
            lines(&[
                "\x1b[1;31mred\x1b[0m\tplain ✓",
                "\x1b]8;;http://x\x1b\\link\x1b]8;;\x07 \x1b(Bend",
                "cut\x1b[3",
            ]),
            lines(&["red\tplain ✓", "link end", "cut"]),
        ),
        (diff(), diff()),
    ] {
        let mut stripped = card("\x1b[31mboom\x1b[m", body);
        strip_escapes(&mut stripped);
        assert_eq!(stripped, card("boom", shown));
    }
}
