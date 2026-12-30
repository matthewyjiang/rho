use std::sync::Arc;

use futures_util::FutureExt;
use pretty_assertions::assert_eq;
use rho_protocol::{self as wire, InputRequestId, Resolution};
use rho_sdk::{
    model::ToolSpec,
    tool::{
        PreparedToolInvocation, Tool, ToolContext, ToolError, ToolErrorKind, ToolFuture,
        ToolInvocation, ToolMetadata, ToolOutput, ToolPreparationContext, ToolPrepareFuture,
    },
    ApprovalDecision, HostChoice, HostInputRequest, HostInputResponse, HostQuestion,
    PendingToolHostInput, SelectionMode, ToolCallId, ToolHost, ToolHostCall, ToolHostEvent,
    ToolHostRun,
};
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::oneshot;

use super::{AllowedForSession, TurnAsks};
use crate::app::{
    daemon_host::{
        jobs::{JobRegistry, JobStore},
        sessions::{
            acp_tools::ServedAsk,
            budget::{test_support::Turn, Lending},
            test_sessions::{load, Load},
            Sessions,
        },
    },
    session_runtime::{ApprovalId, TurnControl},
};
use rho_other_agents::acp_runtime::person::{Asked, AskedCall, PersonAnswer, PersonAsk};
use rho_pull_requests::ScriptedForge;

/// Asks the host one question and returns the choice picked. It claims no
/// shared resource, so two calls can wait on the person at once.
struct Asking;

impl Tool for Asking {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "asking".into(),
            description: "ask one question".into(),
            input_schema: json!({"type": "object"}),
        }
    }

    fn prepare<'a>(
        &'a self,
        _invocation: ToolInvocation,
        _context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        fn failed(error: impl std::fmt::Display) -> ToolError {
            ToolError::new(ToolErrorKind::Execution, error.to_string())
        }
        Box::pin(async move {
            Ok(PreparedToolInvocation::resource_aware(
                [],
                [],
                ToolMetadata::new(),
                |context| {
                    Box::pin(async move {
                        let question = HostQuestion::new(
                            "go",
                            "Continue?",
                            vec![HostChoice::new("yes", "Yes")],
                            SelectionMode::One,
                        )
                        .map_err(failed)?;
                        let request = HostInputRequest::questionnaire("Confirm", vec![question])
                            .map_err(failed)?;
                        let response = context.request_host_input(request).await.map_err(failed)?;
                        Ok(ToolOutput::text(response.answers()["go"].join(",")))
                    })
                },
            ))
        })
    }

    fn call<'a>(&'a self, _invocation: ToolInvocation, _context: ToolContext) -> ToolFuture<'a> {
        unreachable!("resource-aware preparation is always used")
    }
}

/// A served call `call` of [`Asking`] on `host`, and the question it asks.
async fn asking(host: &ToolHost, call: &str) -> (ToolHostRun, ToolCallId, PendingToolHostInput) {
    let id = ToolCallId::from_string(call.to_owned()).unwrap();
    let mut run = host
        .start(ToolHostCall::new("asking", json!({})).with_id(id.clone()))
        .unwrap();
    match run.next_event().await {
        Some(ToolHostEvent::HostInputRequested(input)) => (run, id, input),
        other => panic!("expected the call's question, saw {other:?}"),
    }
}

/// What a session's clients saw of its input requests.
#[derive(Debug, PartialEq)]
enum Seen {
    Asked(InputRequestId, Option<wire::ToolCallId>),
    Closed(InputRequestId, Resolution),
}

// Covers: a served call that ends withdraws what it still asks the person,
// and only that: its question closes for the session's clients and the
// tool hears no answer, while another call's question stays open and
// takes the person's answer.
// Owner: daemon sessions on an external runtime (served tools' asks).
#[tokio::test]
async fn a_served_calls_asks_are_withdrawn_when_it_ends() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let session = load(&sessions, &root, Load::Saved).await;
    let host = ToolHost::builder().tool(Asking).build().unwrap();
    let mut asks = TurnAsks::new("claude-cli", Arc::default());

    let (mut ended_run, ended, input) = asking(&host, "toolu_ended").await;
    asks.put_served(
        &session,
        ServedAsk::Question {
            call: ended.clone(),
            input,
        },
    );
    let (mut kept_run, kept, input) = asking(&host, "toolu_kept").await;
    let kept_question = input.request().id().clone();
    asks.put_served(&session, ServedAsk::Question { call: kept, input });
    asks.put_served(&session, ServedAsk::Ended(ended));
    let _no_plan = asks.answered(
        TurnControl::AnswerQuestion {
            id: kept_question,
            answer: Ok(HostInputResponse::new().answer("go", ["yes"])),
        },
        &mut AllowedForSession::default(),
    );
    let seen: Vec<Seen> = session
        .feed
        .buffered_for_tests()
        .into_iter()
        .filter_map(|event| match event {
            wire::SessionEvent::InputRequested { request } => {
                Some(Seen::Asked(request.id, request.tool_call))
            }
            wire::SessionEvent::InputResolved { id, resolution } => {
                Some(Seen::Closed(id, resolution))
            }
            _ => None,
        })
        .collect();

    assert_eq!(
        (
            seen,
            ended_run.outcome().await.is_err(),
            kept_run.outcome().await.unwrap().content().to_owned(),
        ),
        (
            vec![
                Seen::Asked(
                    InputRequestId(0),
                    Some(wire::ToolCallId::new("toolu_ended"))
                ),
                Seen::Asked(InputRequestId(1), Some(wire::ToolCallId::new("toolu_kept"))),
                Seen::Closed(InputRequestId(0), Resolution::Withdrawn),
            ],
            // The withdrawn question failed the tool's ask.
            true,
            "yes".to_owned(),
        )
    );
}

// Covers: a turn that lent its slot while its agent waited for a person's
// approval takes one back before the agent hears the answer, in line behind
// the run that took the lent one, and then keeps it.
// Kills: `hand_back` answering at once (the agent runs on without a slot);
// `hand_back` dropping what the agent waited on only after the retake (the
// turn lends the slot again at once).
// Owner: daemon sessions on an external runtime (the agent's own asks).
#[tokio::test]
async fn an_answer_reaches_the_agent_once_its_turn_holds_a_slot_again() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let session = load(&sessions, &root, Load::Saved).await;
    let (turn, budgeted) = Turn::admitted().await;
    turn.start_child();
    let running = turn.run(budgeted, Lending::WhileAgentBlocked);
    tokio::pin!(running);
    let mut asks = TurnAsks::new("claude-cli", Arc::clone(&turn.model));
    let mut allowed = AllowedForSession::default();
    let (reply, mut heard) = oneshot::channel();
    let ask = PersonAsk::Tool {
        tool_call: "toolu_bash".to_owned(),
        asked: AskedCall {
            title: Some("touch go".to_owned()),
            covers: Some("touch go".to_owned()),
        },
    };
    asks.put(&session, Asked { ask, reply }, &allowed);
    assert!(running.as_mut().now_or_never().is_none());
    let other = turn.take_lent_slot();

    let approve = TurnControl::RespondApproval {
        id: ApprovalId::nth(0),
        decision: ApprovalDecision::AllowOnce,
    };
    let _no_plan = asks.answered(approve, &mut allowed);
    assert!(asks.answer(&session).now_or_never().is_none());
    let while_taken = heard.try_recv().ok();
    drop(other);
    assert!(asks.answer(&session).now_or_never().is_none());
    let once_freed = heard.try_recv().ok();
    assert!(running.as_mut().now_or_never().is_none());

    assert_eq!(
        (while_taken, once_freed, turn.slot_free()),
        (None, Some(PersonAnswer::Allow), false)
    );
}

// Covers: an ask of the agent's own that it stops waiting on, as when it
// aborts the call, closes for the session's clients, and the turn, which
// lent its slot for it, takes one back and keeps it, as the agent works on.
// Kills: `poll_withdrawn` not polled (the approval stays open, and the turn
// runs on without its slot); the retake dropped (the same slot stays lent).
// Owner: daemon sessions on an external runtime (the agent's own asks).
#[tokio::test]
async fn an_ask_the_agent_withdraws_closes_and_takes_the_slot_back() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let session = load(&sessions, &root, Load::Saved).await;
    let (turn, budgeted) = Turn::admitted().await;
    turn.start_child();
    let running = turn.run(budgeted, Lending::WhileAgentBlocked);
    tokio::pin!(running);
    let mut asks = TurnAsks::new("claude-cli", Arc::clone(&turn.model));
    let (reply, heard) = oneshot::channel();
    let ask = PersonAsk::Tool {
        tool_call: "toolu_bash".to_owned(),
        asked: AskedCall {
            title: Some("touch go".to_owned()),
            covers: Some("touch go".to_owned()),
        },
    };
    asks.put(
        &session,
        Asked { ask, reply },
        &AllowedForSession::default(),
    );
    assert!(running.as_mut().now_or_never().is_none());
    let lent = turn.slot_free();

    drop(heard);
    assert!(asks.answer(&session).now_or_never().is_none());
    assert!(running.as_mut().now_or_never().is_none());
    let closed: Vec<Resolution> = session
        .feed
        .buffered_for_tests()
        .into_iter()
        .filter_map(|event| match event {
            wire::SessionEvent::InputResolved { resolution, .. } => Some(resolution),
            _ => None,
        })
        .collect();

    assert_eq!(
        (lent, closed, turn.slot_free()),
        (true, vec![Resolution::Withdrawn], false)
    );
}
