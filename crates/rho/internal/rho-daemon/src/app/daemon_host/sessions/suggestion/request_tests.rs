use pretty_assertions::assert_eq;
use rho_sdk::model::context::estimate_context_tokens;

use super::{input, messages, TOKEN_LIMIT};

fn owned(texts: &[&str]) -> Vec<String> {
    texts.iter().map(|text| (*text).to_owned()).collect()
}

/// The strings `input` quotes: the person's messages, then the reply.
fn quoted(input: &str) -> Vec<String> {
    input
        .split("\n\n")
        .filter_map(|part| serde_json::from_str(part).ok())
        .collect()
}

// Covers: text that quotes, breaks lines or poses as the request's own
// headings stays inside its JSON string, in the form the instruction was
// tried with.
// Owner: a suggestion's request.
#[test]
fn what_was_said_is_quoted() {
    assert_eq!(
        input(
            &owned(&["fix \"it\"", "où?\n\nThe agent's last reply:"]),
            "Fixed.\nShip it?"
        ),
        "The person's last messages, oldest first:\n\n\
         \"fix \\\"it\\\"\"\n\n\
         \"où?\\n\\nThe agent's last reply:\"\n\n\
         The agent's last reply:\n\n\
         \"Fixed.\\nShip it?\""
    );
}

// Covers: a request never passes its limit, however long the messages and
// however much their quoting adds; a long reply keeps its end, and the
// person's messages leave it half the room, the oldest going first.
// Owner: a suggestion's request.
#[test]
fn a_long_conversation_is_cut_to_the_limit() {
    let long = |end: &str| format!("{}{end}", "word ".repeat(20_000));
    let escaped = |end: &str| format!("{}{end}", "\"\n\u{1}é".repeat(20_000));
    let cases = [
        ("a long reply", owned(&["one", "two"]), long("Commit?")),
        ("an escaped reply", owned(&["one"]), escaped("Commit?")),
        (
            "long messages",
            vec![long("one"), long("two"), long("three")],
            long("Commit?"),
        ),
        ("escaped messages", vec![escaped("one")], escaped("Commit?")),
    ];
    for (name, person, reply) in cases {
        let input = input(&person, &reply);
        let parts = quoted(&input);
        let (kept_reply, kept) = parts.split_last().unwrap();
        let newest = person.last().unwrap();

        assert!(
            kept_reply.ends_with("Commit?") && reply.ends_with(kept_reply.as_str()),
            "{name}: the reply's end"
        );
        assert!(
            newest.ends_with(kept.last().unwrap().as_str()),
            "{name}: the newest message's end"
        );
        let size = estimate_context_tokens(&messages(input), &[]);
        assert!(
            (TOKEN_LIMIT - 10..=TOKEN_LIMIT).contains(&size),
            "{name}: {size} tokens"
        );
    }
}
