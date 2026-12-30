use super::*;

fn form(fallbacks: [Value; 3]) -> Value {
    let [color, checks, extra] = fallbacks;
    let mut questions = json!([
        {"id":"color", "question":"Color?", "type":"choice", "choices":["red","blue"], "default":"red"},
        {"id":"checks", "question":"Checks?", "type":"multi_select", "choices":["unit","pty"]},
        {"id":"extra", "question":"Extra?", "type":"confirm", "required":false}
    ]);
    for (question, fallback) in [color, checks, extra].into_iter().enumerate() {
        if !fallback.is_null() {
            questions[question]["if_unanswered"] = fallback;
        }
    }
    json!({ "questions": questions })
}

// Covers: the line that stands in for a missing assumption names the
// answer alone for one question, each question's header for several, and
// is never blank, even for a fallback that answers nothing.
// Owner: questionnaire fallback summary.
#[test]
fn a_fallback_summary_is_one_nonblank_line() {
    use rho_sdk::{HostChoice, HostQuestion, SelectionMode};
    let questions = [
        HostQuestion::new(
            "runner",
            "Runner?",
            vec![HostChoice::new("nextest", "cargo-nextest")],
            SelectionMode::One,
        )
        .unwrap()
        .with_header("Runner")
        .optional(),
        HostQuestion::new(
            "suites",
            "Suites?",
            vec![
                HostChoice::new("unit", "Unit"),
                HostChoice::new("pty", "PTY"),
            ],
            SelectionMode::Many,
        )
        .unwrap()
        .optional(),
    ];
    let answers = |pairs: &[(&str, &[&str])]| {
        pairs
            .iter()
            .map(|(id, values)| {
                let values = values.iter().map(|value| (*value).to_owned()).collect();
                ((*id).to_owned(), values)
            })
            .collect::<std::collections::BTreeMap<String, Vec<String>>>()
    };
    let cases = [
        ("one", answers(&[("runner", &["nextest"])]), "cargo-nextest"),
        (
            "several",
            answers(&[("runner", &["nextest"]), ("suites", &["unit", "pty"])]),
            "Runner: cargo-nextest; suites: Unit, PTY",
        ),
        ("an empty answer", answers(&[("suites", &[])]), "none"),
        ("no answers", answers(&[]), "no answers"),
    ];
    for (case, answers, expected) in cases {
        assert_eq!(fallback_summary(&questions, &answers), expected, "{case}");
    }
}

// Covers: a form expires only when every required question has a fallback
// in its own answer shape; a default never stands in for one, and the old
// form-level on_timeout still parses into the same fallback.
// Owner: questionnaire argument parser.
#[test]
fn fallbacks_cover_every_required_question_before_a_form_expires() {
    let covered = rho_sdk::HostInputResponse::new()
        .answer("color", ["blue"])
        .answer("checks", ["pty"])
        .answer("extra", ["no"]);
    let mut assumed = form([json!("Blue"), json!(["pty", "PTY"]), json!(false)]);
    assumed["assumption"] = json!(" carrying on with blue ");
    let mut legacy = form([Value::Null, Value::Null, Value::Null]);
    legacy["on_timeout"] = json!({
        "answers": {"color": "blue", "checks": ["pty"], "extra": false},
        "reason": "carrying on with blue"
    });
    let mut optional_left_out = form([json!("blue"), json!("pty"), Value::Null]);
    optional_left_out["assumption"] = json!("carrying on with blue");
    let blue = Some("carrying on with blue");
    for (case, input, fallback, assumption) in [
        ("every question", assumed, Some(covered.clone()), blue),
        ("legacy on_timeout", legacy, Some(covered), blue),
        (
            "optional question left out",
            optional_left_out,
            Some(
                rho_sdk::HostInputResponse::new()
                    .answer("color", ["blue"])
                    .answer("checks", ["pty"]),
            ),
            blue,
        ),
        (
            "required question left out",
            form([json!("blue"), Value::Null, json!(true)]),
            None,
            None,
        ),
        (
            "defaults alone",
            form([Value::Null, Value::Null, Value::Null]),
            None,
            None,
        ),
        (
            "optional questions without fallbacks",
            json!({"questions": [{"question": "Extra?", "type": "confirm", "required": false}]}),
            None,
            None,
        ),
    ] {
        let request = parse_request(input).unwrap();
        pretty_assertions::assert_eq!(
            (request.fallback(), request.assumption.as_deref()),
            (fallback, assumption),
            "{case}"
        );
    }
}

// Covers: a fallback that does not fit its question is refused with the
// rest of the form, so the model fixes it instead of the form silently
// never expiring.
// Owner: questionnaire argument parser.
#[test]
fn fallbacks_that_do_not_fit_their_question_are_refused() {
    let fits = || form([json!("blue"), json!(["pty"]), json!(true)]);
    parse_request(fits()).unwrap();
    for (case, pointer, value) in [
        (
            "unknown choice",
            "/questions/0/if_unanswered",
            json!("green"),
        ),
        (
            "list for a choice",
            "/questions/0/if_unanswered",
            json!(["blue"]),
        ),
        (
            "object",
            "/questions/0/if_unanswered",
            json!({"value":"blue"}),
        ),
        (
            "unknown multi_select choice",
            "/questions/1/if_unanswered",
            json!(["e2e"]),
        ),
        (
            "empty required multi_select",
            "/questions/1/if_unanswered",
            json!([]),
        ),
        (
            "confirm that is not yes or no",
            "/questions/2/if_unanswered",
            json!("maybe"),
        ),
        (
            "legacy unknown question",
            "/on_timeout",
            json!({"answers": {"shade": "blue"}}),
        ),
        (
            "legacy and new on one question",
            "/on_timeout",
            json!({"answers": {"color": "red"}}),
        ),
        (
            "legacy unknown field",
            "/on_timeout",
            json!({"answers": {}, "timeout_seconds": 1}),
        ),
    ] {
        let mut input = fits();
        match input.pointer_mut(pointer) {
            Some(slot) => *slot = value,
            None => input["on_timeout"] = value,
        }
        assert!(parse_request(input).is_err(), "{case}");
    }
}

// Covers: the model only sees if_unanswered and assumption while forms
// expire, so it never offers fallbacks the session would ignore.
// Owner: questionnaire tool spec.
#[test]
fn the_spec_offers_fallbacks_only_while_forms_expire() {
    for (expiry, offered) in [
        (crate::config::QuestionnaireExpiry::default(), true),
        (crate::config::QuestionnaireExpiry::Off, false),
    ] {
        let schema = tool_spec(expiry).input_schema;
        pretty_assertions::assert_eq!(
            (
                schema.pointer("/properties/assumption").is_some(),
                schema
                    .pointer("/properties/questions/items/properties/if_unanswered")
                    .is_some(),
            ),
            (offered, offered),
            "{expiry:?}"
        );
    }
}

#[test]
fn parse_request_trims_optional_fields() {
    let request = parse_request(json!({
        "title": "  Edit target  ",
        "reason": "  I need a target  ",
        "questions": [
            {
                "id": " file ",
                "question": "  Which file?  ",
                "header": "  File  ",
                "help": "  Use a repo-relative path  ",
                "type": "choice",
                "choices": ["src/main.rs", "src/lib.rs"],
                "default": "  src/main.rs  "
            }
        ]
    }))
    .unwrap();

    assert_eq!(
        request,
        QuestionnaireRequest {
            assumption: None,
            title: Some("Edit target".into()),
            reason: Some("I need a target".into()),
            questions: vec![QuestionnaireQuestion {
                id: "file".into(),
                question: "Which file?".into(),
                header: Some("File".into()),
                help: Some("Use a repo-relative path".into()),
                default: Some(json!("src/main.rs")),
                default_selection: QuestionnaireDefaultSelection::Selected,
                kind: QuestionnaireQuestionKind::Choice,
                required: true,
                choices: vec!["src/main.rs".into(), "src/lib.rs".into()],
                allow_other: false,
                if_unanswered: None,
            }],
        }
    );
}

#[test]
fn parse_request_accepts_legacy_single_question() {
    let request = parse_request(json!({
        "question": "  Which file?  ",
        "reason": "  I need a target  ",
        "default": "  src/main.rs  "
    }))
    .unwrap();

    assert_eq!(request.questions.len(), 1);
    assert_eq!(request.questions[0].id, "q1");
    assert_eq!(request.questions[0].question, "Which file?");
    assert_eq!(request.questions[0].default, Some(json!("src/main.rs")));
}

#[test]
fn parse_request_normalizes_multi_select_defaults_and_other() {
    let request = parse_request(json!({
        "questions": [
            {
                "id": "suites",
                "question": "Which suites?",
                "type": "multi_select",
                "choices": ["unit", "e2e"],
                "allow_other": true,
                "default": ["Unit", "smoke"]
            }
        ]
    }))
    .unwrap();

    assert_eq!(
        request.questions[0].kind,
        QuestionnaireQuestionKind::MultiSelect
    );
    assert!(request.questions[0].allow_other);
    assert_eq!(request.questions[0].default, Some(json!(["unit", "smoke"])));
}

// Covers: questionnaire requests with invalid shapes are rejected before they
// reach the host
// Owner: questionnaire tool
#[test]
fn parse_request_rejects_invalid_forms() {
    for (case, input) in [
        ("no questions", json!({ "questions": [] })),
        (
            "free-text question in a form",
            json!({ "questions": [{ "id": "freeform", "question": "What should I do?" }] }),
        ),
        (
            "focused default selection without a default",
            json!({
                "questions": [{
                    "id": "prompt",
                    "question": "Prompt mode?",
                    "type": "choice",
                    "choices": ["extend", "replace"],
                    "default_selection": "focused"
                }]
            }),
        ),
    ] {
        assert!(parse_request(input).is_err(), "{case}");
    }
}

#[test]
fn parse_request_normalizes_choice_and_confirm_defaults() {
    let request = parse_request(json!({
        "questions": [
            {
                "id": "style",
                "question": "Style?",
                "type": "choice",
                "choices": ["brief", "detailed"],
                "default": "Detailed"
            },
            {
                "id": "apply",
                "question": "Apply changes?",
                "kind": "confirm",
                "default": true
            }
        ]
    }))
    .unwrap();

    assert_eq!(request.questions[0].kind, QuestionnaireQuestionKind::Choice);
    assert_eq!(request.questions[0].default, Some(json!("detailed")));
    assert_eq!(
        request.questions[1].kind,
        QuestionnaireQuestionKind::Confirm
    );
    assert_eq!(request.questions[1].default, Some(json!("yes")));
}

#[test]
fn parse_request_accepts_focused_default_selection() {
    let request = parse_request(json!({
        "questions": [{
            "id": "prompt",
            "question": "Prompt mode?",
            "type": "choice",
            "choices": [
                { "label": "extend", "description": "Keep the standard prompt" },
                "replace"
            ],
            "default": "extend",
            "default_selection": "focused"
        }]
    }))
    .unwrap();

    assert_eq!(request.questions[0].default, Some(json!("extend")));
    assert_eq!(
        request.questions[0].default_selection,
        QuestionnaireDefaultSelection::Focused
    );
    assert_eq!(
        request.questions[0].choices,
        vec![
            QuestionnaireChoice {
                label: "extend".into(),
                description: Some("Keep the standard prompt".into()),
            },
            QuestionnaireChoice::from("replace"),
        ]
    );
}
