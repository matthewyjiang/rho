use std::{num::NonZeroUsize, time::Duration};

use pretty_assertions::assert_eq;

use crate::{
    boundary_input_channel,
    model::{ContentBlock, Message, ModelIdentity, ModelResponse},
    provider::{ScriptedProvider, ScriptedTurn},
    Error, InputBoundary, Rho, RunEvent, SessionOptions, SteeringRetraction, UserInput,
};

/// Bounds each wait on an explicit signal; never the way a test syncs.
const TEST_BUDGET: Duration = Duration::from_secs(5);

// Covers: input pending at the final checkpoint must cause another provider step,
// with identity distinct from human steering, even under event backpressure.
// Consecutive injections must not suppress compaction or lose verbatim input.
// Owner: SDK orchestration. PTY covers CLI collection after a real process exits.
#[tokio::test]
async fn completion_checkpoint_incorporates_input_before_committing() {
    let provider = ScriptedProvider::new(
        ModelIdentity::new("scripted", "test", "model"),
        ["candidate", "candidate", "incorporated"].map(|text| {
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
                text.into(),
            )]))
        }),
    );
    let summary = Message::user_text("summary");
    // The prefix alone is below the threshold; fresh input must still count
    // toward the live request size when deciding whether to compact.
    let threshold = crate::model::context::estimate_context_tokens(
        &[
            Message::user_text("work"),
            Message::assistant_text("candidate"),
        ],
        &[],
    ) + 1;
    let runtime = Rho::builder()
        .provider(provider.clone())
        .compactor(crate::ScriptedCompactor::new((0..2).map(|_| {
            crate::CompactionOutput::new(vec![summary.clone()]).unwrap()
        })))
        .compaction_policy(crate::CompactionPolicy::at_context_tokens(
            std::num::NonZeroU64::new(threshold).unwrap(),
        ))
        .event_capacity(NonZeroUsize::new(1).unwrap())
        .build()
        .unwrap();
    let session = runtime.session(SessionOptions::default()).await.unwrap();
    let (source, mut requests) = boundary_input_channel();
    session.set_boundary_inputs(Some(source)).unwrap();
    let mut run = session.start(UserInput::text("work")).await.unwrap();
    let inputs = ["internal failure", "another internal failure"];
    let mut pending = inputs.into_iter().map(UserInput::text);
    let mut boundaries = Vec::new();
    let mut applied = Vec::new();
    let mut completed = Vec::new();
    let mut compacted = Vec::new();
    loop {
        tokio::select! {
            Some(request) = requests.recv() => {
                assert_eq!((request.session_id(), request.run_id()), (session.id(), run.id()));
                let boundary = request.boundary();
                boundaries.push(boundary);
                let input = if boundary == InputBoundary::BeforeCompletion { pending.next() } else { None };
                assert!(request.respond(input).await);
            }
            event = run.next_event() => match event {
                Some(RunEvent::BoundaryInputApplied { session_id, run_id, input }) => applied.push((session_id, run_id, input)),
                Some(RunEvent::Completed { outcome }) => completed.push(outcome.text().to_owned()),
                Some(RunEvent::CompactionCompleted { outcome, .. }) => {
                    compacted.push(outcome.committed_snapshot().unwrap().history().to_vec());
                }
                Some(_) => {}
                None => break,
            }
        }
    }
    assert_eq!(
        boundaries,
        vec![
            InputBoundary::BeforeProvider,
            InputBoundary::BeforeCompletion,
            InputBoundary::BeforeProvider,
            InputBoundary::BeforeCompletion,
            InputBoundary::BeforeProvider,
            InputBoundary::BeforeCompletion
        ]
    );
    assert_eq!(
        applied,
        inputs
            .map(|text| (
                session.id().clone(),
                run.id().clone(),
                UserInput::text(text)
            ))
            .to_vec()
    );
    assert_eq!(completed, vec!["incorporated"]);
    assert_eq!(run.outcome().await.unwrap().text(), "incorporated");
    let expected = inputs.map(|text| {
        vec![
            summary.clone(),
            Message::BoundaryInput(vec![ContentBlock::Text(text.into())].into()),
        ]
    });
    assert_eq!(compacted, expected);
    let requests_seen = provider.recorded_requests();
    assert_eq!(requests_seen.len(), 3);
    assert_eq!(requests_seen[1].messages, expected[0]);
    assert_eq!(requests_seen[2].messages, expected[1]);
    // Empty final acknowledgement closes the checkpoint stream for this run.
    assert!(requests.try_recv().is_err());
}

// Covers: a steer sent while the host holds the completion checkpoint open, as
// the daemon does while a background task the turn waits for still runs, must
// reach the model without the host's answer. The answer that comes too late is
// refused, so its input is not lost, and the host is asked again before the run
// completes. A steer that comes with the host's last answer still applies. The steer can't be withdrawn into a step with nothing new.
// Owner: SDK orchestration.
#[tokio::test]
async fn a_steer_takes_the_run_off_a_held_completion_checkpoint() {
    let answers = ["candidate", "steered", "incorporated", "steered last"];
    let provider = ScriptedProvider::new(
        ModelIdentity::new("scripted", "test", "model"),
        answers.map(|text| {
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
                text.into(),
            )]))
        }),
    );
    let runtime = Rho::builder().provider(provider.clone()).build().unwrap();
    let session = runtime.session(SessionOptions::default()).await.unwrap();
    let (source, mut requests) = boundary_input_channel();
    session.set_boundary_inputs(Some(source)).unwrap();
    let mut run = session.start(UserInput::text("work")).await.unwrap();
    let finding = || UserInput::text("finding");
    // The provider requests made before each completion checkpoint.
    let mut held = Vec::new();
    let (mut steered, mut applied) = (Vec::new(), Vec::new());
    loop {
        tokio::select! {
            Some(request) = requests.recv() => {
                if request.boundary() == InputBoundary::BeforeProvider {
                    assert!(request.respond(None).await);
                    continue;
                }
                held.push(provider.recorded_requests().len());
                let (input, taken) = match held.len() {
                    1 => {
                        let withdrawn = tokio::time::timeout(TEST_BUDGET, async {
                            let steer = UserInput::text("change course");
                            let id = run.steer_retractable(steer).await.unwrap();
                            steered.push(id.clone());
                            run.retract_steering(id).await.unwrap()
                        })
                        .await
                        .expect("the run answers while the checkpoint waits");
                        assert_eq!(withdrawn, SteeringRetraction::AlreadyApplied);
                        (Some(finding()), false)
                    }
                    2 => (Some(finding()), true),
                    _ => (None, true),
                };
                // Queued with the answer, which the run sees first.
                let with_answer = (held.len() == 3).then(|| {
                    run.request_steer_retractable(UserInput::text("one more"))
                        .unwrap()
                });
                assert_eq!(request.respond(input).await, taken);
                if let Some(steer) = with_answer {
                    steered.push(steer.await.unwrap());
                }
            }
            event = run.next_event() => match event {
                Some(RunEvent::SteeringApplied { ids }) => applied.extend(ids),
                Some(_) => {}
                None => break,
            },
        }
    }
    assert_eq!(applied, steered);
    let request_tails = provider
        .recorded_requests()
        .into_iter()
        .filter_map(|request| request.messages.last().cloned())
        .collect::<Vec<_>>();
    assert_eq!(
        (held, run.outcome().await.unwrap().text(), request_tails),
        (
            vec![1, 2, 3, 4],
            "steered last",
            vec![
                Message::user_text("work"),
                Message::user_text("change course"),
                Message::BoundaryInput(finding().blocks().into()),
                Message::user_text("one more"),
            ]
        )
    );
}

// Covers: the final step must leave completion notices queued with the host.
// Owner: SDK orchestration step budget.
#[tokio::test]
async fn last_step_does_not_accept_completion_input() {
    let provider = ScriptedProvider::new(
        ModelIdentity::new("scripted", "test", "model"),
        [ScriptedTurn::completed(ModelResponse::Assistant(vec![
            ContentBlock::Text("done".into()),
        ]))],
    );
    let runtime = Rho::builder()
        .provider(provider.clone())
        .max_steps(NonZeroUsize::new(1).unwrap())
        .build()
        .unwrap();
    let session = runtime.session(SessionOptions::default()).await.unwrap();
    let (source, mut requests) = boundary_input_channel();
    session.set_boundary_inputs(Some(source)).unwrap();
    let mut run = session.start(UserInput::text("work")).await.unwrap();
    let mut boundaries = Vec::new();
    loop {
        tokio::select! {
            Some(request) = requests.recv() => {
                boundaries.push(request.boundary());
                let input = (request.boundary() == InputBoundary::BeforeCompletion)
                    .then(|| UserInput::text("must stay queued"));
                request.respond(input).await;
            }
            event = run.next_event() => if event.is_none() { break; },
        }
    }
    assert_eq!(boundaries, vec![InputBoundary::BeforeProvider]);
    let outcome = run.outcome().await.unwrap();
    assert_eq!(outcome.text(), "done");
    assert_eq!(outcome.stop_reason(), crate::StopReason::EndTurn);
    assert_eq!(provider.recorded_requests().len(), 1);
}

// Covers: cancellation/host disappearance cannot leave the SDK parked forever,
// and a cancelled reservation must not be reported accepted.
// Owner: SDK checkpoint protocol.
#[tokio::test]
async fn abandoned_checkpoint_fails_without_accepting_input() {
    for cancel in [true, false] {
        let runtime = Rho::builder()
            .provider(ScriptedProvider::new(
                ModelIdentity::new("scripted", "test", "model"),
                [],
            ))
            .build()
            .unwrap();
        let session = runtime.session(SessionOptions::default()).await.unwrap();
        let (source, mut requests) = boundary_input_channel();
        session.set_boundary_inputs(Some(source)).unwrap();
        let mut run = session.start(UserInput::text("work")).await.unwrap();
        let request = requests.recv().await.unwrap();
        if cancel {
            run.cancel();
            while run.next_event().await.is_some() {}
            assert!(!request.respond(Some(UserInput::text("restore me"))).await);
            assert!(matches!(run.outcome().await, Err(Error::Cancelled)));
        } else {
            drop(request);
            drop(requests);
            while run.next_event().await.is_some() {}
            assert!(matches!(
                run.outcome().await,
                Err(Error::Interrupted { .. })
            ));
        }
        assert!(!session.is_running());
    }
}

// Covers: the event consumer disappearing after acceptance must not discard an
// unseen failure that the host has already removed from its notification queue.
// Owner: SDK checkpoint durability, exercising the uncommitted Interrupted path.
#[tokio::test]
async fn accepted_input_survives_event_consumer_loss() {
    use crate::{
        session::{RunStart, SessionCore},
        CancellationToken, Revision, RunId,
    };
    use std::sync::Arc;

    let mut runtime = Rho::builder()
        .provider(ScriptedProvider::new(
            ModelIdentity::new("scripted", "test", "model"),
            [],
        ))
        .build()
        .unwrap();
    let (source, mut requests) = boundary_input_channel();
    runtime.boundary_inputs = Some(source);
    let core = SessionCore::new(
        crate::SessionId::new(),
        Vec::new(),
        Revision::INITIAL,
        Default::default(),
        Default::default(),
        None,
        runtime.clone(),
    );
    // Started fills the event buffer, forcing BoundaryInputApplied to wait
    // after accepting the reply. No scheduling delay is needed to hit the gap.
    let (events, receiver) = tokio::sync::mpsc::channel(1);
    let (_commands, command_receiver) = tokio::sync::mpsc::channel(1);
    let worker = tokio::spawn(crate::orchestration::execute_run(
        Arc::clone(&core),
        core.runtime(),
        RunId::new(),
        RunStart::User(UserInput::text("work")),
        CancellationToken::new(),
        events,
        command_receiver,
    ));
    let request = requests.recv().await.unwrap();
    assert!(
        request
            .respond(Some(UserInput::text("unseen failure")))
            .await
    );
    let expected = vec![
        Message::user_text("work"),
        Message::BoundaryInput(vec![ContentBlock::Text("unseen failure".into())].into()),
    ];
    assert_eq!(core.committed_history(), expected);
    assert_eq!(core.revision(), Revision::INITIAL.checked_next().unwrap());
    drop(receiver);
    assert!(matches!(
        worker.await.unwrap(),
        Err(Error::Interrupted { .. })
    ));
    assert_eq!(core.persistence_snapshot().history(), expected);
}

// Covers: the host can suppress a redundant step, but cannot hide other
// assistant content, consume a steer, or finish on a stale call id.
// Owner: SDK orchestration.
#[tokio::test]
async fn finish_after_tool_requires_an_idle_matching_model_turn() {
    use crate::{
        model::{ToolCall, ToolSpec},
        tool::{ScriptedTool, ScriptedToolOutcome, ToolOutput},
        StopReason,
    };
    let call = |id: &str| {
        ContentBlock::ToolCall(ToolCall::new(
            id.into(),
            "work".into(),
            serde_json::json!({}),
        ))
    };
    struct RewriteStep;
    impl crate::Compactor for RewriteStep {
        fn compact<'a>(&'a self, request: crate::CompactionRequest) -> crate::CompactionFuture<'a> {
            let mut messages = request.messages().to_vec();
            if let [.., Message::EnrichedAssistant(reply), Message::ToolResult(result)] =
                messages.as_mut_slice()
            {
                if result.id == "removed" {
                    messages.truncate(messages.len() - 2);
                } else if result.id == "last" {
                    std::sync::Arc::make_mut(reply)
                        .content
                        .retain(|block| matches!(block, ContentBlock::ToolCall(_)));
                }
            }
            Box::pin(async move { crate::CompactionOutput::new(messages) })
        }
    }
    let prose = ContentBlock::Text("earlier progress".into());
    for (blocks, requested, steer_after, expected) in [
        (vec![call("last")], "last", None, ""),
        (vec![call("last")], "first", None, "continued"),
        (vec![call("removed")], "removed", None, "continued"),
        (vec![call("last")], "last", Some(1), "continued"),
        (vec![call("last")], "last", Some(2), "continued"),
        (vec![prose.clone(), call("last")], "last", None, "continued"),
        (vec![call("other"), call("last")], "last", None, "continued"),
    ] {
        let provider = ScriptedProvider::new(
            ModelIdentity::new("scripted", "test", "model"),
            [
                vec![prose.clone(), call("first")],
                blocks,
                vec![ContentBlock::Text("continued".into())],
            ]
            .map(|content| ScriptedTurn::completed(ModelResponse::Assistant(content))),
        );
        let runtime = Rho::builder()
            .provider(provider.clone())
            .compactor(RewriteStep)
            .compaction_policy(crate::CompactionPolicy::at_context_tokens(
                std::num::NonZeroU64::MIN,
            ))
            .tool(ScriptedTool::new(
                ToolSpec {
                    name: "work".into(),
                    description: "work".into(),
                    input_schema: serde_json::json!({"type":"object"}),
                },
                ScriptedToolOutcome::Success(ToolOutput::text("ok")),
            ))
            .build()
            .unwrap();
        let session = runtime.session(SessionOptions::default()).await.unwrap();
        let (source, mut requests) = boundary_input_channel();
        session.set_boundary_inputs(Some(source)).unwrap();
        let mut run = session.start(UserInput::text("work")).await.unwrap();
        let mut completed = Vec::new();
        loop {
            tokio::select! {
                Some(request) = requests.recv() => {
                    let calls = provider.recorded_requests().len();
                    if request.boundary() == InputBoundary::BeforeProvider && steer_after == Some(calls) {
                        run.request_steer_retractable(UserInput::text("more")).unwrap().await.unwrap();
                    }
                    if request.boundary() == InputBoundary::BeforeProvider && calls == 2 {
                        request.finish_after_tool(requested.into());
                    } else {
                        assert!(request.respond(None).await);
                    }
                }
                event = run.next_event() => match event {
                    Some(RunEvent::Completed { outcome }) => completed.push(outcome),
                    Some(_) => {}
                    None => break,
                }
            }
        }
        let outcome = run.outcome().await.unwrap();
        assert_eq!(outcome.stop_reason(), StopReason::EndTurn);
        assert_eq!(outcome.text(), expected);
        if expected.is_empty() {
            assert!(outcome.content().is_empty());
            assert_eq!(provider.recorded_requests().len(), 2);
            let history = session.history();
            assert_eq!(history[1].completed_assistant_content().unwrap()[0], prose);
            assert!(
                matches!(history.last(), Some(Message::ToolResult(result)) if result.id == "last" && result.content == "ok")
            );
        }
        assert_eq!(completed, vec![outcome]);
    }
}

// Covers: a run that did its work retried because the model had no more to
// say; and one that ends on an answer cut short, on another failure, without
// the host's leave, or before the input that waits at its end
// Owner: SDK orchestration.
#[tokio::test(start_paused = true)]
async fn an_empty_answer_ends_a_run_only_where_the_host_lets_it() {
    use crate::{
        model::{ModelEvent, ModelStopReason, ToolCall, ToolSpec},
        tool::{ScriptedTool, ScriptedToolOutcome, ToolOutput},
        ProviderError, ProviderErrorKind, Retryability, StopReason,
    };
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Host {
        Lets,
        LetsWithInputAtTheEnd,
        DoesNot,
    }
    let empty = || ProviderError::empty_response("nothing");
    let cut_short = vec![ModelEvent::Stopped(ModelStopReason::MaxTokens)];
    let broken = ProviderError::new(
        ProviderErrorKind::InvalidResponse,
        "broken",
        Retryability::Retryable,
    );
    let nothing = || ScriptedTurn::completed(ModelResponse::Assistant(Vec::new()));
    for (host, turn, expected) in [
        (Host::Lets, ScriptedTurn::failed(empty()), ""),
        (Host::Lets, nothing(), ""),
        (Host::LetsWithInputAtTheEnd, nothing(), "more"),
        (Host::DoesNot, ScriptedTurn::failed(empty()), "more"),
        (Host::Lets, ScriptedTurn::failed(broken), "more"),
        (
            Host::Lets,
            ScriptedTurn::streaming_failed(cut_short, empty()),
            "more",
        ),
    ] {
        let case = format!("{host:?}, {turn:?}");
        let call = ToolCall::new("call".into(), "work".into(), serde_json::json!({}));
        let provider = ScriptedProvider::new(
            ModelIdentity::new("scripted", "test", "model"),
            [
                ScriptedTurn::completed(ModelResponse::Assistant(vec![
                    ContentBlock::Text("on it".into()),
                    ContentBlock::ToolCall(call),
                ])),
                turn,
                ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
                    "more".into(),
                )])),
            ],
        );
        let runtime = Rho::builder()
            .provider(provider.clone())
            .tool(ScriptedTool::new(
                ToolSpec {
                    name: "work".into(),
                    description: "work".into(),
                    input_schema: serde_json::json!({"type":"object"}),
                },
                ScriptedToolOutcome::Success(ToolOutput::text("ok")),
            ))
            .build()
            .unwrap();
        let session = runtime.session(SessionOptions::default()).await.unwrap();
        let (source, mut requests) = boundary_input_channel();
        session.set_boundary_inputs(Some(source)).unwrap();
        let mut run = session.start(UserInput::text("work")).await.unwrap();
        let mut at_the_end = (host == Host::LetsWithInputAtTheEnd).then(|| UserInput::text("news"));
        loop {
            tokio::select! {
                Some(request) = requests.recv() => match request.boundary() {
                    InputBoundary::BeforeProvider if host != Host::DoesNot => request.respond_or_end(),
                    InputBoundary::BeforeProvider => assert!(request.respond(None).await),
                    InputBoundary::BeforeCompletion => assert!(request.respond(at_the_end.take()).await),
                },
                event = run.next_event() => if event.is_none() { break },
            }
        }
        let outcome = run.outcome().await.unwrap();
        assert_eq!(outcome.stop_reason(), StopReason::EndTurn, "{case}");
        assert_eq!(outcome.text(), expected, "{case}");
        let requests = 2 + usize::from(expected == "more");
        assert_eq!(provider.recorded_requests().len(), requests, "{case}");
        let history = session.history();
        let mut answers = history
            .iter()
            .filter_map(Message::completed_assistant_content);
        assert!(answers.all(|answer| !answer.is_empty()), "{case}");
    }
}
