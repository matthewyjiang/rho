use pretty_assertions::assert_eq;
use serde_json::json;

use super::{
    Ask, InputAnswer, InputAsker, InputRequest, InputRequestId, Question, QuestionAsk, Selection,
};
use crate::{PermissionMode, SessionId, SubagentRef};

// Covers: a plan approval's answer without feedback is on the wire as it
// was before answers could carry any, so a client and a daemon on either
// side of that change understand each other; feedback rides beside it.
// Owner: protocol input answers
#[test]
fn plan_answers_keep_their_shape_without_feedback() {
    let cases = [
        (
            InputAnswer::KeepPlanning { feedback: None },
            json!({"kind": "keep_planning"}),
        ),
        (
            InputAnswer::ApprovePlan {
                mode: PermissionMode::Bypass,
                feedback: None,
            },
            json!({"kind": "approve_plan", "mode": "bypass"}),
        ),
        (
            InputAnswer::KeepPlanning {
                feedback: Some("smaller steps".into()),
            },
            json!({"kind": "keep_planning", "feedback": "smaller steps"}),
        ),
    ];
    for (answer, wire) in cases {
        assert_eq!(serde_json::to_value(&answer).unwrap(), wire);
        assert_eq!(serde_json::from_value::<InputAnswer>(wire).unwrap(), answer);
    }
}

fn ask(reason: Option<&str>) -> QuestionAsk {
    QuestionAsk {
        title: "Deploy".into(),
        reason: reason.map(str::to_owned),
        questions: vec![Question {
            id: "target".into(),
            prompt: "Where to?".into(),
            header: None,
            choices: Vec::new(),
            selection: Selection::One,
            allow_other: true,
            help: None,
            default: None,
            required: true,
        }],
    }
}

// Covers: a question's `reason` rides beside its title and reads back as
// written, and a question without one, as every question from a daemon
// that predates the field, leaves it out and reads as having none.
// Owner: protocol input requests
#[test]
fn a_questions_reason_is_optional_on_the_wire() {
    let question = json!({
        "id": "target",
        "prompt": "Where to?",
        "choices": [],
        "selection": "one",
        "allow_other": true,
        "required": true,
    });
    let cases = [
        (
            ask(Some("staging is down")),
            json!({"title": "Deploy", "reason": "staging is down", "questions": [question]}),
        ),
        (
            ask(None),
            json!({"title": "Deploy", "questions": [question]}),
        ),
    ];
    for (ask, wire) in cases {
        assert_eq!(serde_json::to_value(&ask).unwrap(), wire);
        assert_eq!(serde_json::from_value::<QuestionAsk>(wire).unwrap(), ask);
    }
}

// Covers: a subagent's request names the subagent beside its `asker`, and
// reads back as written; a turn's request, as every request from a daemon
// that predates the field, leaves it out and reads as naming none.
// Owner: protocol input requests
#[test]
fn a_requests_subagent_is_optional_on_the_wire() {
    let request = |asker, subagent| InputRequest {
        id: InputRequestId(3),
        ask: Ask::Question(ask(None)),
        tool_call: None,
        timeout: None,
        asker,
        subagent,
        told_starter: false,
    };
    let question = serde_json::to_value(Ask::Question(ask(None))).unwrap();
    let cases = [
        (
            request(
                InputAsker::Subagent,
                Some(SubagentRef::new("run-1", Some(SessionId::new("child-1")))),
            ),
            json!({
                "id": 3,
                "ask": question,
                "asker": "subagent",
                "subagent": {"run": "run-1", "session": "child-1"},
            }),
        ),
        (
            request(InputAsker::Turn, None),
            json!({"id": 3, "ask": question}),
        ),
    ];
    for (request, wire) in cases {
        assert_eq!(serde_json::to_value(&request).unwrap(), wire);
        assert_eq!(
            serde_json::from_value::<InputRequest>(wire).unwrap(),
            request
        );
    }
}

// Covers: a question the daemon gave the starting session says so, and is
// not a person's; one it did not, as every request from a daemon that
// predates the field, leaves it out and is.
// Owner: protocol input requests
#[test]
fn a_question_told_to_its_starter_is_not_a_persons() {
    let question = serde_json::to_value(Ask::Question(ask(None))).unwrap();
    for (told_starter, wire) in [
        (
            true,
            json!({"id": 4, "ask": question, "told_starter": true}),
        ),
        (false, json!({"id": 4, "ask": question})),
    ] {
        let request = InputRequest {
            id: InputRequestId(4),
            ask: Ask::Question(ask(None)),
            tool_call: None,
            timeout: None,
            asker: InputAsker::Turn,
            subagent: None,
            told_starter,
        };
        assert_eq!(serde_json::to_value(&request).unwrap(), wire);
        let read = serde_json::from_value::<InputRequest>(wire).unwrap();
        assert_eq!((read.for_person(), read), (!told_starter, request));
    }
}
