use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

// Covers: answers the user did not give must not read as theirs, also once a
// resumed session draws the card again.
// Owner: questionnaire card projection
#[test]
fn a_card_says_when_the_user_did_not_answer() {
    let arguments = json!({
        "questions": [{
            "id": "runner",
            "question": "Which runner?",
            "type": "choice",
            "choices": ["nextest", "cargo"],
        }],
    });
    let asked = card(&arguments, Some("Asked."), ToolCardStatus::Ok);
    assert_eq!(
        asked.facts,
        ["1. Which runner?", "  • nextest", "  • cargo"]
            .map(|text| ToolFact::Text { text: text.into() })
    );
    for (source, given_by) in [
        ("user", None),
        ("timeout_fallback", Some("no answer in time")),
        ("session", Some("answered by another agent")),
        ("agent", Some("answered by another agent")),
    ] {
        let answered = json!({
            "answers": [{"id": "runner", "answer": "nextest"}],
            "source": source,
        });

        let card = card(&arguments, Some(&answered.to_string()), ToolCardStatus::Ok);

        let expected: Vec<ToolFact> = std::iter::once("1. Which runner? → nextest")
            .chain(given_by)
            .map(|text| ToolFact::Text { text: text.into() })
            .collect();
        assert_eq!(card.facts, expected, "{source}");
    }
}
