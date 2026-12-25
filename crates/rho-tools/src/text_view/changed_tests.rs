use pretty_assertions::assert_eq;

use super::*;

/// `line-1` to `line-{count}`, each ending with `ending`.
fn numbered(count: usize, ending: &str) -> String {
    (1..=count)
        .map(|line| format!("line-{line}{ending}"))
        .collect()
}

/// The new text and the receipt after each `old` in `text` becomes `new`.
fn replace(text: &str, old: &str, new: &str) -> (String, Receipt) {
    let mut updated = String::new();
    let mut splices = Vec::new();
    let mut copied = 0;
    for (start, _) in text.match_indices(old) {
        updated.push_str(&text[copied..start]);
        let new_start = updated.len();
        updated.push_str(new);
        copied = start + old.len();
        splices.push(Splice {
            old: start..copied,
            new: new_start..updated.len(),
        });
    }
    updated.push_str(&text[copied..]);
    let receipt = Receipt::new(
        &changed_places(text, &updated, &splices),
        &updated,
        &updated,
    );
    (updated, receipt)
}

// Covers: an edit's result names the lines it changed as `read_file` numbers
// them and shows their edges, wherever they are and however the edit was cut.
// Owner: text view
#[test]
fn shows_the_edges_of_what_an_edit_changed() {
    let lf = numbered(80, "\n");
    let crlf = numbered(80, "\r\n");
    let block = "a\nb\nc\nd\ne\n";
    // (name, text, old, new, changed lines, rows)
    let cases = [
        (
            "one line in the middle",
            lf.as_str(),
            "line-50",
            "new",
            "line 50",
            "48:line-48\n49:line-49\n50:new\n51:line-51\n52:line-52",
        ),
        (
            "context sent back unchanged",
            &lf,
            "line-48\nline-49\nline-50\nline-51\n",
            "line-48\nline-49\nnew\nline-51\n",
            "line 50",
            "48:line-48\n49:line-49\n50:new\n51:line-51\n52:line-52",
        ),
        (
            "first line",
            &lf,
            "line-1\n",
            "new\n",
            "line 1",
            "1:new\n2:line-2\n3:line-3",
        ),
        (
            "last line without a newline",
            "a\nb\nc\nd",
            "d",
            "new",
            "line 4",
            "2:b\n3:c\n4:new",
        ),
        (
            "CRLF",
            &crlf,
            "line-50\r\n",
            "new\r\n",
            "line 50",
            "48:line-48\n49:line-49\n50:new\n51:line-51\n52:line-52",
        ),
        (
            "long replacement",
            &lf,
            "line-50\n",
            block,
            "lines 50-54",
            "48:line-48\n49:line-49\n50:a\n… lines 51-53 as sent\n54:e\n55:line-51\n56:line-52",
        ),
        (
            "whole file",
            "x\n",
            "x\n",
            block,
            "lines 1-5",
            "1:a\n… lines 2-4 as sent\n5:e",
        ),
        (
            "removed lines",
            &lf,
            "line-50\nline-51\n",
            "",
            "after line 49",
            "48:line-48\n49:line-49\n[2 lines removed]\n50:line-52\n51:line-53",
        ),
        (
            "removed from the newline before them",
            &lf,
            "\nline-50\nline-51",
            "",
            "after line 49",
            "48:line-48\n49:line-49\n[2 lines removed]\n50:line-52\n51:line-53",
        ),
        (
            "removed last line",
            "a\nb\nc\n",
            "c\n",
            "",
            "after line 2",
            "1:a\n2:b\n[1 line removed]",
        ),
        (
            "removed last lines of a text without a final newline",
            "a\nb\nc\nd",
            "\nc\nd",
            "",
            "after line 2",
            "1:a\n2:b\n[2 lines removed]",
        ),
        (
            "a final newline added",
            "a\nb",
            "b",
            "b\n",
            "line 2",
            "1:a\n2:b",
        ),
        (
            "nothing left",
            "a\nb\n",
            "a\nb\n",
            "",
            "after line 0",
            "[2 lines removed]",
        ),
        (
            "neighbors removed one by one",
            "a\nx\nx\nb\n",
            "x\n",
            "",
            "after line 1",
            "1:a\n[2 lines removed]\n2:b",
        ),
        (
            "neighbors changed",
            "a\nx\nx\nb\n",
            "x",
            "y",
            "lines 2, 3",
            "1:a\n2:y\n3:y\n4:b",
        ),
        (
            "ends of neighboring lines",
            "a;\nb;\nc;\nd;\ne;\n",
            ";\n",
            "\n",
            "lines 1, 2, 3, 4, 5",
            "1:a\n2:b\n3:c\n4:d\n5:e",
        ),
        (
            "blank lines between others",
            "a\n\nb\n\nc\n",
            "\n\n",
            "\n",
            "after lines 1, 2",
            "1:a\n[1 line removed]\n2:b\n[1 line removed]\n3:c",
        ),
        (
            "matches that share a line, with text between them",
            "x foo x bar x\n",
            "x",
            "1\n2",
            "lines 1-4",
            "1:1\n2:2 foo 1\n3:2 bar 1\n4:2",
        ),
        (
            "far apart, one removed line each",
            "x\na\nb\nc\nd\ne\nf\nx\n",
            "x\n",
            "",
            "after lines 0, 6",
            "[1 line removed]\n1:a\n2:b\n…\n5:e\n6:f\n[1 line removed]",
        ),
    ];
    for (name, text, old, new, changed, detail) in cases {
        let (_, receipt) = replace(text, old, new);
        assert_eq!(
            (receipt.changed.as_str(), receipt.detail.as_str()),
            (changed, detail),
            "{name}"
        );
    }
}

// Covers: many places stay bounded, whole, and say how many are left out and
// where they start; a list of line numbers too long says the same.
// Owner: text view
#[test]
fn names_the_places_it_does_not_show() {
    // Every tenth line of 2,000 matches; each place takes 5 rows of 25.
    let text: String = (1..=2_000)
        .map(|line| if line % 10 == 0 { "old\n" } else { "-\n" })
        .collect();
    let (_, receipt) = replace(&text, "old", "new");

    let listed = (1..=50)
        .map(|place| (place * 10).to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let places = (1..=5)
        .map(|place| {
            let line = place * 10;
            format!(
                "{}:-\n{}:-\n{line}:new\n{}:-\n{}:-\n",
                line - 2,
                line - 1,
                line + 1,
                line + 2
            )
        })
        .collect::<Vec<_>>()
        .join("…\n");
    assert_eq!(
        receipt,
        Receipt {
            length: "2000 lines".into(),
            changed: format!("lines {listed}, and 150 more after line 500"),
            detail: format!(
                "{places}\n[195 of 200 changed places not shown in full, from line 58 on; re-read with offset/limit]"
            ),
        }
    );
}

// Covers: a long line is cut on a character boundary, and the cut is named.
// Owner: text view
#[test]
fn names_the_cut_of_a_long_line() {
    let long = "é".repeat(10_000);
    let (_, receipt) = replace(&format!("{long}\nold\n"), "old", "new");
    assert_eq!(
        receipt.detail,
        format!(
            "1:{}… [500 of 20000 bytes shown; re-read with offset 1, limit 1]\n2:new",
            "é".repeat(250)
        )
    );
}

// Covers: when a host saves other text than it was sent, the result shows
// every line that differs, up to its cap, and numbers the edit as saved.
// Owner: text view
#[test]
fn shows_what_a_host_changed() {
    let intro = |lines: &str| {
        format!(
            "The editor changed the text as it saved the file. It differs from what you sent: {lines}\n"
        )
    };
    let long_sent = numbered(60, "\n");
    let long_saved = long_sent.replace("line", "LINE");
    let long_rows: String = (1..=40)
        .map(|line| format!("{line}:LINE-{line}\n"))
        .collect();
    // (name, sent, saved, length, the edit of `EDIT` as saved, detail)
    let cases = [
        (
            "wrapped lines above the edit",
            "f(a, b)\n1\n2\n3\nEDIT\n",
            "f(\n  a,\n  b\n)\n1\n2\n3\nEDIT\n",
            "8 lines",
            "line 8",
            intro("lines 1-4") + "1:f(\n2:  a,\n3:  b\n4:)\n5:1\n6:2",
        ),
        (
            "blank lines removed above the edit",
            "1\n\n\nEDIT\n",
            "1\nEDIT\n",
            "2 lines",
            "line 2",
            intro("after line 1") + "1:1\n[2 lines removed]\n2:EDIT",
        ),
        (
            "the edited line",
            "1\nEDIT \n",
            "1\nEDIT\n",
            "2 lines",
            "line 2",
            intro("line 2") + "1:1\n2:EDIT",
        ),
        (
            "a final newline",
            "1\nEDIT",
            "1\nEDIT\n",
            "2 lines",
            "line 2",
            "The editor changed only line endings as it saved the file.\n1:1\n2:EDIT".to_string(),
        ),
        (
            "more lines than it shows",
            &long_sent,
            &long_saved,
            "60 lines",
            "",
            intro("lines 1-60")
                + &long_rows
                + "\n[1 of 1 changed places not shown in full, from line 41 on; re-read with offset/limit]",
        ),
    ];
    for (name, sent, saved, length, changed, detail) in cases {
        let places: Vec<_> = sent
            .lines()
            .position(|line| line.starts_with("EDIT"))
            .map(|line| Place {
                lines: line..line + 1,
                removed: 1,
                middle_sent: true,
            })
            .into_iter()
            .collect();
        assert_eq!(
            Receipt::new(&places, sent, saved),
            Receipt {
                length: length.into(),
                changed: changed.into(),
                detail: detail.trim_end().into(),
            },
            "{name}"
        );
    }
}

// Covers: edits a host joined into one line are named once.
// Owner: text view
#[test]
fn names_edits_a_host_joined_once() {
    let sent = "f(\n  a,\n  b,\n)\n";
    let places: Vec<_> = [1, 2]
        .map(|line| Place {
            lines: line..line + 1,
            removed: 1,
            middle_sent: true,
        })
        .into();
    assert_eq!(Receipt::new(&places, sent, "f(a, b)\n").changed, "line 1");
}

// Covers: in a file too long to compare line by line, an edit between two
// lines a host changed is not given a position it may not have.
// Owner: text view
#[test]
fn does_not_guess_where_an_edit_is_in_a_long_file() {
    let sent = format!("first\n{}last\n", numbered(20_000, "\n"));
    let saved = sent.replace("first", "FIRST").replace("last", "LAST");
    let changed = |lines: Range<usize>| {
        let place = Place {
            lines,
            removed: 1,
            middle_sent: true,
        };
        Receipt::new(&[place], &sent, &saved).changed
    };
    assert_eq!(
        [changed(700..701), changed(700..700)],
        ["somewhere in lines 1-20002"; 2]
    );
}
