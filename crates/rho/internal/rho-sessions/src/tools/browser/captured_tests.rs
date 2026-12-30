use super::*;
use pretty_assertions::assert_eq;
use rho_browser::cdp::runtime::ExceptionThrown;
use serde_json::json;

// Covers: an entry too long for a read hiding every one after it, as each
// read stops before it and names the same place to read on.
// Owner: browser capture tools
#[test]
fn reading_on_gets_past_entries_of_any_length() {
    let documents = [Document {
        number: 0,
        url: "about:blank".to_owned(),
    }];
    let listed = Listed {
        what: "requests",
        documents: &documents,
        dropped: 0,
        kept: 0,
        lost: Lost::default(),
        restarts: 0,
        stopped: None,
        next: 5,
    };
    let limit = NOTES_BYTES + 200;
    let mut after = 0;
    let mut seen = Vec::new();
    while after < listed.next {
        let items = (after + 1..=5).map(|cursor| Item {
            cursor,
            document: 0,
            line: format!("<{cursor}> {}", "long ".repeat(cursor as usize % 2 * 100)),
            wanted: cursor != 2,
        });
        let read = list(items, &listed, limit);
        assert!(read.len() <= limit, "{read}");
        seen.extend((1..=5).filter(|cursor| read.contains(&format!("<{cursor}>"))));
        let (_, next) = read.rsplit_once("after: ").unwrap();
        after = next.trim_end_matches(".]").parse().unwrap();
    }
    assert_eq!(seen, [1, 3, 4, 5]);
}

// Covers: a private key in an exception shown by its stack, whose lines say
// nothing of it one by one.
// Owner: browser capture tools
#[test]
fn a_stack_hides_a_secret_of_many_lines() {
    let thrown: ExceptionThrown = serde_json::from_value(json!({
        "timestamp": 0.0,
        "exceptionDetails": {
            "exceptionId": 1, "text": "Uncaught", "lineNumber": 0, "columnNumber": 0,
            "exception": {
                "type": "object",
                "description": "Error: bad key\n-----BEGIN PRIVATE KEY-----\nMIIEfirst\nMIIEsecond\n-----END PRIVATE KEY-----\n    at start (https://h/a.js:1:2)",
            },
        },
    }))
    .unwrap();
    let mut stacks = Stacks::default();
    stacks.thrown.push(thrown);
    let text = stacks_text(&stacks, 10_000);
    assert!(!text.contains("MIIE"), "{text}");
    assert!(text.contains("at start (https://h/a.js:1:2)"), "{text}");
}

// Covers: a secret shown because the text was cut before what gives it away,
// and what came before shrank to a mask, so the cut's end is shown.
// Owner: browser capture tools
#[test]
fn a_body_cut_inside_a_tag_hides_its_value() {
    let limit = 2_000;
    let tag = r#"<input value="hunter2" name="password">"#;
    let page = |filler: usize| format!("token={} {tag} {}", "A".repeat(filler), "x ".repeat(limit));
    // The cut falls on each place in the tag.
    for end in 0..tag.len() {
        let filler = 4 * limit - "token= ".len() - end;
        let shown = redacted_for(&page(filler), limit, redact::text).text;
        assert!(!shown.contains("hunter2"), "{end}: {shown}");
    }
}

// Covers: a header cut to nothing, as a long value without a space is, left
// out, so that the note on the cut stands under the header before it.
// Owner: browser capture tools
#[test]
fn a_header_cut_to_nothing_keeps_its_name() {
    let header = |name: &str, value: &str, cut_from| Header {
        name: name.to_owned(),
        value: value.to_owned(),
        cut_from,
    };
    let mut text = String::new();
    let sent = [
        header("accept", "*/*", None),
        header("x-trace", "", Some(20_000)),
    ];
    headers(&mut text, "Request headers", &sent);
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    assert_eq!(lines[1..3], ["accept: */*", "x-trace:"]);
    assert!(lines[3].starts_with("[cut: 20000 bytes"), "{text}");
}

// Covers: a search of the log finds the same entries whether a frame runs in a
// process of its own or not. Only then does a line name it, so a search for its
// address would find all it logged.
// Owner: browser capture tools
#[test]
fn a_search_leaves_out_the_frame_a_line_names() {
    let address = "https://frame.test/a";
    let origins = [
        Origin::Page,
        Origin::Frame(address.to_owned()),
        Origin::Worker("https://worker.test/w.js".to_owned()),
    ];
    let entries = origins.into_iter().zip(1..).map(|(origin, number)| Entry {
        number,
        document: 0,
        origin,
        level: Level::Info,
        source: Source::Console,
        text: format!("said {number}"),
        at: None,
        time: 0.0,
    });
    let console = Console {
        entries: entries.collect(),
        documents: vec![Document {
            number: 0,
            url: "https://page.test/".to_owned(),
        }],
        dropped: 0,
        lost: Lost::default(),
        next: 3,
    };
    for (text, expected) in [
        (address, vec![]),
        ("SAID 2", vec![2]),
        ("worker.test", vec![3]),
        ("said", vec![1, 2, 3]),
    ] {
        let filter = ConsoleFilter {
            level: Level::Debug,
            text: Some(text.to_owned()),
            after: 0,
            stacks: false,
        };
        let read = console_text(&console, &filter, /*limit*/ 10_000);
        let found = (1..=3).filter(|number| read.contains(&format!("said {number}")));
        assert_eq!(found.collect::<Vec<_>>(), expected, "{text}: {read}");
    }
}
