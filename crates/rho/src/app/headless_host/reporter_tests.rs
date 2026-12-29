use pretty_assertions::assert_eq;

use super::RunReporter;
use crate::{
    run_artifacts::{AttachmentEvent, AttachmentReader, RunArtifactIdentity},
    subagent::RunState,
};

fn reporter(root: &std::path::Path) -> RunReporter {
    RunReporter::new(
        root.join("result.json"),
        RunArtifactIdentity {
            agent_id: "reviewer".into(),
            agent_fingerprint: "fingerprint".into(),
            provider: "test".into(),
            model: Some("test".into()),
            runtime: crate::agent_runtime::AgentRuntime::Rho,
            reasoning: None,
        },
        root.to_path_buf(),
        "review",
        /* stream_output */ false,
    )
    .unwrap()
}

// Covers: a failed attempt's partial text leaves the status, which says which
// retry the run waits for, and how long, through the reset that follows.
// Owner: headless run status
#[test]
fn reporter_discards_partial_text_when_provider_attempt_resets() {
    let root = tempfile::tempdir().unwrap();
    let mut reporter = reporter(root.path());

    reporter.on_event(&rho_sdk::RunEvent::AssistantTextDelta {
        text: "stale partial response".into(),
    });
    reporter.on_event(&rho_sdk::RunEvent::ProviderRetryScheduled {
        retry: 9,
        max_retries: 9,
        wait: std::time::Duration::from_secs(256),
    });
    reporter.on_event(&rho_sdk::RunEvent::ProviderStreamReset {
        reason: rho_sdk::ProviderStreamResetReason::RetryableFailure {
            kind: rho_sdk::ProviderErrorKind::Unavailable,
            retry_after: None,
        },
        detail: "retrying".into(),
    });

    assert_eq!(reporter.status().last_text, None);
    assert_eq!(
        reporter.status().last_activity.as_deref(),
        Some("provider request failed; retry 9 of 9 in 4m 16s")
    );
}

// Covers: while a call's question is open its card says so whatever progress
// it reports, and keeps that progress once answered; and the status names a
// question still open, not one already answered.
// Owner: headless run status and journal
#[test]
fn a_call_says_it_waits_exactly_while_its_question_is_open() {
    use rho_protocol::display::{ToolCard, ToolFact};
    use rho_sdk::{tool::ToolProgress, HostInputRequest, RunEvent, ToolCallId};

    let root = tempfile::tempdir().unwrap();
    let mut reporter = reporter(root.path());
    let request = |title: &str| {
        let question = rho_sdk::HostQuestion::new(
            "color",
            "Choose one color",
            vec![rho_sdk::HostChoice::new("red", "red")],
            rho_sdk::SelectionMode::One,
        )
        .unwrap();
        HostInputRequest::questionnaire(title, vec![question]).unwrap()
    };
    let (first, second) = (request("First"), request("Second"));
    let (first_id, second_id) = (first.id().clone(), second.id().clone());
    let asks = |call: &str, request| RunEvent::ToolHostInputRequested {
        call_id: ToolCallId::from_string(call).unwrap(),
        request,
    };
    let progress = |message: &str| RunEvent::ToolUpdated {
        call_id: ToolCallId::from_string("one").unwrap(),
        progress: ToolProgress::new(message),
    };
    let activity = |reporter: &RunReporter| reporter.status().last_activity.clone().unwrap();

    reporter.on_event(&progress("step 1"));
    reporter.on_event(&asks("one", first));
    reporter.on_event(&asks("two", second));
    reporter.question_closed(&second_id);
    let one_open = activity(&reporter);
    reporter.on_event(&progress("step 2"));
    reporter.question_closed(&first_id);
    let none_open = activity(&reporter);
    // Ends the journal, which a thread of its own writes.
    reporter.finish_stopped();

    assert_eq!(
        (one_open.as_str(), none_open.as_str()),
        ("waiting for questionnaire: First", "running")
    );
    let cards: Vec<ToolCard> =
        AttachmentReader::new(root.path().join(crate::subagent::ATTACHMENT_FILE_NAME))
            .read_new()
            .unwrap()
            .into_iter()
            .filter_map(|event| match event {
                AttachmentEvent::ToolUpdated { key, card } if key.as_deref() == Some("one") => {
                    Some(card)
                }
                _ => None,
            })
            .collect();
    let [step_1, step_1_open, step_2_open, step_2] = &cards[..] else {
        panic!("unexpected cards: {cards:?}");
    };
    let waiting = |card: &ToolCard| {
        let mut card = card.clone();
        card.facts.insert(
            0,
            ToolFact::Text {
                text: "waiting for an answer in the parent".into(),
            },
        );
        card
    };
    assert_ne!(step_1, step_2);
    assert_eq!(
        (step_1_open, step_2_open),
        (&waiting(step_1), &waiting(step_2))
    );
}

// Covers: a run a content filter stopped ends as failed, one cut off at the
// output limit as ok with its answer untouched, and each says why, so a parent
// agent hears it
// Owner: headless run status
#[tokio::test]
async fn an_answer_stopped_early_says_why() {
    use rho_sdk::{
        model::{ContentBlock, ModelEvent, ModelIdentity, ModelResponse, ModelStopReason},
        provider::{ScriptedProvider, ScriptedTurn},
    };

    let cases = [
        (
            ModelStopReason::Refusal,
            RunState::Error,
            crate::usage::CONTENT_FILTERED,
        ),
        (
            ModelStopReason::MaxTokens,
            RunState::Ok,
            crate::app::automation::CUT_OFF,
        ),
    ];
    for (stop, state, why) in cases {
        let turn = ScriptedTurn::streaming(
            vec![
                ModelEvent::OutputDelta("partial".into()),
                ModelEvent::Stopped(stop),
            ],
            ModelResponse::Assistant(vec![ContentBlock::Text("partial".into())]),
        );
        let runtime = rho_sdk::Rho::builder()
            .provider(ScriptedProvider::new(
                ModelIdentity::new("test", "test", "early-stop"),
                [turn],
            ))
            .build()
            .unwrap();
        let session = runtime.session(Default::default()).await.unwrap();
        let mut run = session.start(rho_sdk::UserInput::text("go")).await.unwrap();
        let root = tempfile::tempdir().unwrap();
        let mut reporter = reporter(root.path());
        // An earlier step's text is no part of the answer.
        reporter.on_event(&rho_sdk::RunEvent::AssistantTextDelta {
            text: "looking".into(),
        });
        while let Some(event) = run.next_event().await {
            reporter.on_event(&event);
        }

        reporter.finish_ok(&run.outcome().await.unwrap());

        let status = reporter.status();
        assert_eq!(
            (
                status.state,
                status.result.as_deref(),
                status.error.as_deref()
            ),
            (state, Some("partial"), Some(why))
        );
    }
}
