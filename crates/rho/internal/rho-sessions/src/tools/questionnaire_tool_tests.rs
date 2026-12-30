use std::num::NonZeroUsize;

use pretty_assertions::assert_eq;
use rho_protocol::{display::NotificationAnswer, Resolution};
use rho_sdk::{
    tool::{tool_progress_channel, ToolContext, ToolErrorKind, ToolInvocation},
    CancellationToken, HostInputResponse, HostInputSource, ToolCallId,
};
use serde_json::json;

use super::{answer_content, form, form_answers, questionnaire_bundle, SelfAsks};
use crate::{
    app::self_questions::{FormAnswers, SelfQuestions},
    tools::sdk_registry::ToolBundle,
};

// Covers: in a session that reports to its starter, `questionnaire` hands a
// valid form to the session's host and returns at once, with no host input
// to wait on, while a form that does not parse is refused and asks nothing.
// A miss blocks a worker's turn on a person, or opens a form nobody can
// answer.
// Owner: the questionnaire tool's ask without waiting.
#[tokio::test]
async fn a_bound_questionnaire_asks_its_host_and_returns_at_once() {
    let form = json!({"questions": [{"id": "color", "question": "Which color?", "choices": ["Red", "Blue"]}]});
    let cases = [
        (form.clone(), Ok(()), vec![form]),
        (
            json!({"questions": []}),
            Err(ToolErrorKind::InvalidArguments),
            vec![],
        ),
    ];
    for (arguments, expected, expected_asked) in cases {
        let name = arguments.to_string();
        let questions = SelfQuestions::new();
        let mut asked = questions.take_asked().unwrap();
        let asks = SelfAsks::default();
        asks.bind(questions);
        let bundle = questionnaire_bundle(crate::config::QuestionnaireExpiry::default(), asks);
        let tool = &bundle.tools()[0];
        // No host input: a call that waited on one would fail.
        let (progress, _receiver) = tool_progress_channel(NonZeroUsize::MIN);
        let context = ToolContext::new(None, CancellationToken::new(), progress);

        let result = tool
            .call(ToolInvocation::new(ToolCallId::new(), arguments), context)
            .await
            .map(|_| ())
            .map_err(|error| error.kind());
        let mut taken = Vec::new();
        while let Ok(question) = asked.try_recv() {
            taken.push(question.form.arguments);
        }

        assert_eq!((result, taken), (expected, expected_asked), "{name}");
    }
}

// Covers: a client gets a form's answers as each question with its reply in
// the form's own words, in the order asked, read from what the model reads,
// which is all a restart keeps of them: a choice by its label, several as one
// reply, typed text as typed, a question skipped left out, and nothing for a
// form nobody answered; and learns when no person gave them. A miss shows
// another session's answer as the person's.
// Owner: the questionnaire tool's answers.
#[test]
fn a_forms_answers_read_as_each_question_with_its_reply() {
    let request = form(json!({"questions": [
        {"id": "z", "question": "Merge?", "type": "confirm"},
        {"id": "b", "question": "Which stores?", "type": "multi_select", "choices": ["File", "SQL", "S3"]},
        {"id": "c", "question": "Which color?", "choices": ["Red"], "allow_other": true},
        {"id": "a", "question": "Anything else?", "choices": ["No"], "required": false},
    ]}))
    .unwrap()
    .request;
    let answer =
        |question: &str, reply: &str| NotificationAnswer::new(Some(question.into()), reply);
    let all = HostInputResponse::new()
        .answer("z", ["yes"])
        .answer("b", ["File", "S3"])
        .answer("c", ["*teal*,\nor so"]);
    let no = HostInputResponse::new().answer("z", ["no"]);
    let cases = [
        (
            answer_content(&all),
            None,
            vec![
                answer("Merge?", "Yes"),
                answer("Which stores?", "File, S3"),
                answer("Which color?", "*teal*,\nor so"),
            ],
        ),
        (
            answer_content(
                &HostInputResponse::new()
                    .answer("a", [""; 0])
                    .with_source(HostInputSource::Session),
            ),
            None,
            vec![],
        ),
        ("The question was declined.".to_owned(), None, vec![]),
        (
            answer_content(&no.clone().with_source(HostInputSource::Session)),
            Some(Resolution::AnsweredBySession),
            vec![answer("Merge?", "No")],
        ),
        (
            answer_content(&no.clone().with_source(HostInputSource::Agent)),
            Some(Resolution::AnsweredByAgent),
            vec![answer("Merge?", "No")],
        ),
        (
            answer_content(&no.with_source(HostInputSource::TimeoutFallback)),
            Some(Resolution::TimedOut),
            vec![answer("Merge?", "No")],
        ),
    ];
    for (content, resolution, answers) in cases {
        assert_eq!(
            form_answers(&request, &content),
            FormAnswers {
                answers,
                resolution
            },
            "{content}"
        );
    }
}
