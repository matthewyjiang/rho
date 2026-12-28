use pretty_assertions::assert_eq;
use rho_protocol::display::NotificationUrgency;
use serde_json::Value;

use super::answered_row;
use crate::tools::ui::{SurfaceAction, SurfaceAnswer};

fn action(surface: &str, answers: &[(Option<&str>, &str)]) -> SurfaceAction {
    SurfaceAction {
        surface: surface.to_owned(),
        action: Value::Null,
        answers: answers
            .iter()
            .map(|(question, reply)| SurfaceAnswer {
                question: question.map(str::to_owned),
                reply: (*reply).to_owned(),
            })
            .collect(),
        settles: Vec::new(),
    }
}

// Covers: all that a turn takes at once is one row with one routine item,
// whose line says the answer, or how many and which; opened, it shows every
// question and answer whole, and what the user typed as it was typed, never
// as Markdown
// Owner: surface answer row
#[test]
fn a_turns_answers_are_one_line_that_opens_to_each_question() {
    let long = "word ".repeat(40);
    let long = long.trim();
    let cases = [
        (
            "one",
            vec![action("s", &[(Some("Which store?"), "File")])],
            "Which store? File".to_owned(),
            "- **Which store?** File".to_owned(),
        ),
        (
            "one whose question doesn't ask",
            vec![action("s", &[(Some("Renew it"), "Done")])],
            "Renew it: Done".to_owned(),
            "- **Renew it** Done".to_owned(),
        ),
        (
            "several, of two actions",
            vec![
                action("s", &[(Some("Which?"), "File"), (None, "Email me")]),
                action("t", &[(Some("Merge?"), "Merge")]),
            ],
            "3 answers: File, Email me, Merge".to_owned(),
            "- **Which?** File\n- Email me\n- **Merge?** Merge".to_owned(),
        ),
        (
            "a long one",
            vec![action("s", &[(None, long)])],
            format!("{}…", "word ".repeat(16).trim()),
            format!("- {long}"),
        ),
        (
            "too many for a line",
            vec![action("s", &[(None, "y"); 90])],
            format!("90 answers: {}, …", ["y"; 64].join(", ")),
            ["- y"; 90].join("\n"),
        ),
        (
            "Markdown, over lines",
            vec![action("s", &[(Some("a_b"), "*x* [y](z)\n\n# no\n    12. no")])],
            "a_b: *x* [y](z) # no 12. no".to_owned(),
            "- **a\\_b** \\*x\\* \\[y\\](z)  \n    \n  \\# no  \n  \u{a0}\u{a0}\u{a0}\u{a0}12\\. no".to_owned(),
        ),
    ];
    for (case, actions, title, body) in cases {
        let row = answered_row(&actions);
        let info = row.info.unwrap();
        let items: Vec<_> = info
            .items
            .into_iter()
            .map(|item| (item.text, item.urgency))
            .collect();
        assert_eq!(
            (row.card.title, row.card.body, items),
            (
                title.clone(),
                body,
                vec![(title, NotificationUrgency::Routine)]
            ),
            "{case}"
        );
    }
}
