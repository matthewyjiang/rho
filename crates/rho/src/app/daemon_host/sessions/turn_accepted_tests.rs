use std::{num::NonZeroUsize, path::Path, sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use rho_protocol::{ContentBlock, ErrorCode, IdempotencyKey, PromptAuthor, SessionPromptParams};
use rho_sdk::{provider::ScriptedProvider, CancellationToken};
use tempfile::TempDir;

use crate::app::{
    agent_binding::CapacityClass,
    daemon_host::{
        jobs::{JobRegistry, JobState, JobStore, StoreGate, TurnEnd},
        sessions::{
            handoff_test_support::{answered_session, model, native_answer, run_on},
            test_sessions::{
                agent_session, isolated_delete_home, load, load_budgeted, prompts_shown, saved,
                Load, TEST_BUDGET,
            },
            LoadedSession, Sessions,
        },
        wire::session_to_wire,
    },
    pull_requests::ScriptedForge,
    session_runtime::HangUntilCancel,
};

const TIMEOUT_MS: u64 = 3_600_000;

fn gated(home: &Path) -> (Arc<StoreGate>, Arc<Sessions>) {
    let (gate, store) = StoreGate::before(JobStore::open(home).unwrap());
    let jobs = Arc::new(JobRegistry::open(store));
    (gate, Sessions::new(jobs, home, ScriptedForge::new()))
}

/// A prompt that says `said`, under the one key these tests use.
fn prompt(session: &LoadedSession, said: &str, timeout_ms: Option<u64>) -> SessionPromptParams {
    SessionPromptParams {
        author: PromptAuthor::Person,
        session: session_to_wire(session.id.clone()),
        content: vec![ContentBlock::Text { text: said.into() }],
        timeout_ms,
        environment: std::iter::empty::<(String, String)>().collect(),
        idempotency_key: Some(IdempotencyKey::new("key")),
        grant: None,
    }
}

/// Sends `params`: whether it was accepted, or the code it was refused with.
async fn send(sessions: &Sessions, params: SessionPromptParams) -> Result<(), Option<ErrorCode>> {
    tokio::time::timeout(TEST_BUDGET, sessions.prompt(params))
        .await
        .expect("the daemon answers the prompt")
        .map(drop)
        .map_err(|error| error.error_code())
}

/// Returns once `session`'s turn recorded its end and let go of the runtime.
async fn turn_ended(session: &LoadedSession) {
    let _ended = tokio::time::timeout(TEST_BUDGET, session.engine.lock())
        .await
        .expect("the turn ends");
}

/// What a turn waits for before it saves its prompt.
#[derive(Clone, Copy, Debug)]
enum WaitsFor {
    Nothing,
    Slot,
    /// A slot, for another runtime's agent.
    AgentSlot,
    /// The handoff of a history its model can't read.
    Handoff,
}

/// A session whose turns wait so, while something else holds `sessions`'
/// only slot. No turn on it ends by itself: its model hangs, and its agent,
/// if it has one, can't start.
async fn waiting(sessions: &Sessions, root: &TempDir, waits_for: WaitsFor) -> Arc<LoadedSession> {
    match waits_for {
        WaitsFor::Nothing => load(sessions, root, Load::Saved).await,
        WaitsFor::Slot => load_budgeted(sessions, root).await,
        WaitsFor::AgentSlot => agent_session(sessions, root).await,
        WaitsFor::Handoff => {
            let writer = ScriptedProvider::new(model("writer"), vec![native_answer("done")]);
            let session = answered_session(sessions, root, writer).await;
            run_on(&session, HangUntilCancel).await;
            session
        }
    }
}

/// Where a turn is when a cancel stops it, its prompt not yet accepted.
#[derive(Clone, Copy, Debug)]
enum Before {
    StartSaved,
    RuntimeFree,
}

// Covers: a prompt whose turn is cancelled before it was accepted, while the
// turn's start is on its way to disk or right before the wait that would
// accept it, is refused, and leaves no message saved or shown; sent again
// with its key it starts a turn.
// Owner: daemon session turn task.
#[tokio::test]
async fn a_prompt_stopped_before_it_is_accepted_is_refused() {
    let Some(_home) = isolated_delete_home() else {
        return;
    };
    let mut found = Vec::new();
    let mut expected = Vec::new();
    for waits_for in [
        WaitsFor::Nothing,
        WaitsFor::Slot,
        WaitsFor::AgentSlot,
        WaitsFor::Handoff,
    ] {
        for before in [Before::StartSaved, Before::RuntimeFree] {
            let (root, daemon) = (TempDir::new().unwrap(), TempDir::new().unwrap());
            let (gate, sessions) = gated(daemon.path());
            let budget = sessions.subagents.concurrency();
            budget.set_total(Some(NonZeroUsize::MIN));
            let never = CancellationToken::new();
            let _only_slot = budget.join(CapacityClass::Rho).acquire(&never).await;
            let session = waiting(&sessions, &root, waits_for).await;
            sessions.jobs.saved(&session.job).await;
            let (shown_before, turns_before) = (prompts_shown(&session), session.turn().prompts);

            let held = match before {
                Before::StartSaved => None,
                Before::RuntimeFree => Some(session.engine.lock().await),
            };
            let hanging = gate.hang(Some(&session.job));
            let stop = async {
                gate.reached_by(&session.job).await;
                if let Before::StartSaved = before {
                    session.cancel_turn();
                }
                drop(hanging);
                sessions.jobs.saved(&session.job).await;
                session.cancel_turn();
                drop(held);
            };
            let sent = send(&sessions, prompt(&session, "go on", /*timeout_ms*/ None));
            let (answer, ()) = tokio::join!(sent, stop);
            turn_ended(&session).await;
            let left = (
                saved(&session, "go on").await,
                prompts_shown(&session) - shown_before,
            );
            let again = send(&sessions, prompt(&session, "go on", /*timeout_ms*/ None)).await;

            let case = (waits_for, before);
            found.push((
                format!("{case:?}"),
                answer,
                left,
                again,
                session.turn().prompts - turns_before,
            ));
            expected.push((
                format!("{case:?}"),
                Err(Some(ErrorCode::TurnEnded)),
                (0, 0),
                Ok(()),
                2,
            ));
            session.cancel_turn();
            turn_ended(&session).await;
        }
    }
    assert_eq!(found, expected);
}

#[derive(Clone, Copy, Debug)]
enum EndedBy {
    Cancel,
    TimeLimit,
}

// Covers: a prompt accepted while its turn waits for a slot or a handoff is
// saved and shown once, though a cancel or its time limit ends the wait;
// sent again with its key it answers as that turn and starts none. One that
// starts with a command is kept if a model would have read it. No model or
// agent runs.
// Owner: daemon session turn task.
#[tokio::test]
async fn an_accepted_prompt_is_kept_though_its_wait_is_cut_short() {
    let Some(_home) = isolated_delete_home() else {
        return;
    };
    let cases = [
        (WaitsFor::Slot, EndedBy::Cancel, "go on", 1),
        (WaitsFor::Slot, EndedBy::TimeLimit, "go on", 1),
        (WaitsFor::Slot, EndedBy::Cancel, "/agent:reviewer go on", 1),
        (WaitsFor::Slot, EndedBy::Cancel, "/etc/hosts is wrong", 1),
        (WaitsFor::Slot, EndedBy::Cancel, "/compact", 0),
        (WaitsFor::Slot, EndedBy::Cancel, "/workflow:release", 0),
        (WaitsFor::AgentSlot, EndedBy::Cancel, "go on", 1),
        (WaitsFor::AgentSlot, EndedBy::TimeLimit, "go on", 1),
        (WaitsFor::Handoff, EndedBy::Cancel, "go on", 1),
        (WaitsFor::Handoff, EndedBy::TimeLimit, "go on", 1),
    ];
    let mut found = Vec::new();
    let mut expected = Vec::new();
    for (waits_for, ended_by, said, kept) in cases {
        let (root, daemon) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let (_gate, sessions) = gated(daemon.path());
        let budget = sessions.subagents.concurrency();
        budget.set_total(Some(NonZeroUsize::MIN));
        let never = CancellationToken::new();
        let _only_slot = budget.join(CapacityClass::Rho).acquire(&never).await;
        let session = waiting(&sessions, &root, waits_for).await;
        let (shown_before, turns_before) = (prompts_shown(&session), session.turn().prompts);
        let timeout_ms = match ended_by {
            EndedBy::Cancel => None,
            EndedBy::TimeLimit => Some(TIMEOUT_MS),
        };

        // Answered while its turn waits: nothing else lets it go on.
        let answer = send(&sessions, prompt(&session, said, timeout_ms)).await;
        let end = match ended_by {
            EndedBy::Cancel => {
                session.cancel_turn();
                TurnEnd::Cancelled
            }
            EndedBy::TimeLimit => {
                tokio::time::pause();
                tokio::time::advance(Duration::from_millis(TIMEOUT_MS)).await;
                tokio::time::resume();
                TurnEnd::TimedOut {
                    timeout_ms: TIMEOUT_MS,
                }
            }
        };
        turn_ended(&session).await;
        let again = send(&sessions, prompt(&session, said, timeout_ms)).await;

        let case = format!("{:?}", (waits_for, ended_by, said));
        found.push((
            case.clone(),
            [answer, again],
            saved(&session, said).await,
            prompts_shown(&session) - shown_before,
            session.turn().prompts - turns_before,
            sessions.jobs.get(&session.job).unwrap().state,
        ));
        expected.push((case, [Ok(()), Ok(())], kept, kept, 1, JobState::Ended(end)));
    }
    assert_eq!(found, expected);
}
