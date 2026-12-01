use std::collections::BTreeMap;

use pretty_assertions::{assert_eq, assert_ne};
use rho_protocol::{
    ApprovalAsk, ApprovalSource, InputAsker, Operation, PlanApprovalAsk, Question, Selection,
};

use super::*;

/// A questionnaire with the default title and one question, `q1`, asking
/// `prompt`.
fn ask(prompt: &str) -> QuestionAsk {
    QuestionAsk {
        title: "questionnaire".into(),
        reason: None,
        questions: vec![Question {
            id: "q1".into(),
            prompt: prompt.into(),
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

// Covers: an answer's approval text names each question's prompt, so an
// approval of `q1: Yes` to one question does not cover the same answer to
// another, as one a reloaded session asks under the same request id and
// the default title; a decline names the prompts it declines; two values
// read apart from one value that holds a comma, so an approval of one does
// not cover the other.
// Owner: session-control check, where the approval text is built.
#[test]
fn an_answers_approval_text_names_the_questions_prompts() {
    let params = AnswerParams {
        session: SessionId::new("s"),
        request: InputRequestId(0),
        answers: None,
        decline: false,
    };
    let answers = [
        QuestionAnswer::Answers {
            answers: BTreeMap::from([("q1".to_owned(), vec!["Yes".to_owned()])]),
        },
        QuestionAnswer::Decline,
    ];
    for answer in answers {
        assert_ne!(
            answer_text(&params, &ask("Deploy to staging?"), &answer),
            answer_text(&params, &ask("Delete the branch?"), &answer),
            "{answer:?}"
        );
    }
    let [two, one] = [vec!["A", "B"], vec!["A, B"]].map(|values| {
        let values = values.into_iter().map(str::to_owned).collect();
        let answer = QuestionAnswer::Answers {
            answers: BTreeMap::from([("q1".to_owned(), values)]),
        };
        answer_text(&params, &ask("Which?"), &answer)
    });
    assert_ne!(two, one);
}

// Covers: the check refuses, before anyone is asked to approve it, an
// answer to a request that is not open and to an approval or a plan
// approval, as the daemon would; it finds an open question otherwise.
// Owner: session-control check.
#[test]
fn only_an_open_question_takes_an_answer() {
    let request = |id, asked| InputRequest {
        id: InputRequestId(id),
        ask: asked,
        tool_call: None,
        timeout: None,
        asker: InputAsker::Turn,
        subagent: None,
    };
    let open = vec![
        request(1, Ask::Question(ask("Deploy to staging?"))),
        request(
            2,
            Ask::Approval(ApprovalAsk {
                source: ApprovalSource::Rho,
                operation: Operation::Network { url: None },
                reason: "network access".into(),
            }),
        ),
        request(
            3,
            Ask::PlanApproval(PlanApprovalAsk {
                plan: "plan".into(),
                modes: Vec::new(),
            }),
        ),
    ];
    let cases = [
        ("an open question", 1, Ok(ask("Deploy to staging?"))),
        ("an approval", 2, Err(Unanswerable::NotQuestion)),
        ("a plan approval", 3, Err(Unanswerable::NotQuestion)),
        ("a request not open", 4, Err(Unanswerable::NotOpen)),
    ];

    let found: Vec<_> = cases
        .iter()
        .map(|(case, id, _)| (*case, find_question(open.clone(), InputRequestId(*id))))
        .collect();
    let expected: Vec<_> = cases
        .into_iter()
        .map(|(case, _, expected)| (case, expected))
        .collect();
    assert_eq!(found, expected);
}

// Covers: an answer may name a choice by its label as well as its value,
// and is sent by value, as the daemon matches choices, so a yes/no
// question's "Yes" is not taken for text of its own where the question
// takes some; text of its own passes only where the question takes it; a
// question the ask lacks is refused; a decline passes as it is.
// Owner: session-control check, which fits answers before the daemon.
#[test]
fn an_answer_names_a_choice_by_label_or_value() {
    let question = |id: &str, allow_other| Question {
        id: id.into(),
        prompt: "Deploy?".into(),
        header: None,
        choices: vec![
            rho_protocol::Choice {
                value: "yes".into(),
                label: "Yes".into(),
                description: None,
            },
            rho_protocol::Choice {
                value: "no".into(),
                label: "No".into(),
                description: None,
            },
        ],
        selection: Selection::One,
        allow_other,
        help: None,
        default: None,
        required: true,
    };
    let asked = QuestionAsk {
        title: "questionnaire".into(),
        reason: None,
        questions: vec![question("closed", false), question("open", true)],
    };
    let answers = |id: &str, value: &str| QuestionAnswer::Answers {
        answers: BTreeMap::from([(id.to_owned(), vec![value.to_owned()])]),
    };
    let rows = [
        (
            "a label",
            answers("closed", "Yes"),
            Ok(answers("closed", "yes")),
        ),
        (
            "a value",
            answers("closed", "no"),
            Ok(answers("closed", "no")),
        ),
        (
            "a label where text is taken too",
            answers("open", "Yes"),
            Ok(answers("open", "yes")),
        ),
        (
            "text where taken",
            answers("open", "Later"),
            Ok(answers("open", "Later")),
        ),
        ("text where not taken", answers("closed", "Later"), Err(())),
        ("an unknown question", answers("other", "yes"), Err(())),
        (
            "a decline",
            QuestionAnswer::Decline,
            Ok(QuestionAnswer::Decline),
        ),
    ];

    let fitted: Vec<_> = rows
        .iter()
        .map(|(case, answer, _)| (*case, fit_answer(answer.clone(), &asked).map_err(drop)))
        .collect();
    let expected: Vec<_> = rows
        .into_iter()
        .map(|(case, _, expected)| (case, expected))
        .collect();
    assert_eq!(fitted, expected);
}

// Covers: a calling session answers as itself, which the daemon holds to
// the sessions it started; a caller outside any session answers as an
// outside agent; a caller inside a rho session the front end does not
// know, as one calling `rho mcp serve` from a session, is refused rather
// than answering as an outsider past the starter rule.
// Owner: session-control check.
#[test]
fn who_answers_follows_the_calling_session() {
    use crate::caller_context::{Access, CallerContext, Scope};

    let caller = |session: Option<&str>, depth| {
        let context = CallerContext {
            depth,
            scope: Scope::FULL,
        };
        Caller {
            session: session.map(SessionId::new),
            ..Caller::new(
                super::super::Grant::local(Access::Write),
                &context,
                Default::default(),
            )
        }
    };
    let rows = [
        (
            "a session",
            caller(Some("s"), 1),
            Ok(Answerer::Session(SessionId::new("s"))),
        ),
        ("an outside agent", caller(None, 0), Ok(Answerer::Outside)),
        ("an agent in a session", caller(None, 1), Err(())),
    ];

    let found: Vec<_> = rows
        .iter()
        .map(|(case, caller, _)| (*case, Answerer::of(caller).map_err(drop)))
        .collect();
    let expected: Vec<_> = rows
        .into_iter()
        .map(|(case, _, expected)| (case, expected))
        .collect();
    assert_eq!(found, expected);
}
