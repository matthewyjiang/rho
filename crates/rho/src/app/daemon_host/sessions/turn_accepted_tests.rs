use std::{num::NonZeroUsize, path::Path, sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use rho_protocol::{
    ContentBlock, ErrorCode, IdempotencyKey, PromptAuthor, SessionPromptParams, SessionPromptQuery,
};
use rho_sdk::{provider::ScriptedProvider, CancellationToken};
use tempfile::TempDir;

use crate::app::{
    agent_binding::CapacityClass,
    daemon_host::{
        jobs::{JobRegistry, JobState, JobStore, TurnEnd},
        sessions::{
            handoff_test_support::{answered_session, model, native_answer, run_on},
            held_context::UnsentContext,
            test_sessions::{
                agent_session, isolated_delete_home, load_budgeted, load_budgeted_as,
                prompts_shown, saved, Load, TEST_BUDGET,
            },
            LoadedSession, Sessions,
        },
        wire::session_to_wire,
    },
    prompt_content::PromptContext,
    session_runtime::HangUntilCancel,
};
use rho_pull_requests::ScriptedForge;

const TIMEOUT_MS: u64 = 3_600_000;

fn daemon(home: &Path) -> Arc<Sessions> {
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home).unwrap()));
    Sessions::new(jobs, home, ScriptedForge::new())
}

/// A prompt that says `said`, under the one key these tests use.
fn prompt(session: &LoadedSession, said: &str, timeout_ms: Option<u64>) -> SessionPromptParams {
    SessionPromptParams {
        author: PromptAuthor::Person,
        session: session_to_wire(session.id.clone()),
        content: vec![
            ContentBlock::Text { text: said.into() },
            ContentBlock::Context {
                text: "context".into(),
            },
        ],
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

#[derive(Clone, Copy, Debug)]
enum EndedBy {
    Cancel,
    TimeLimit,
}

// Covers: a prompt accepted while its turn waits for a slot or a handoff is
// saved and shown once, though a cancel or its time limit ends the wait;
// sent again with its key it answers as that turn and starts none. One that
// starts with a command is kept if a model would have read it, but not
// `/agent:<name>`, which could not be sent again. The context
// sent with it waits for the next prompt. No model or agent runs.
// Owner: daemon session turn task.
#[tokio::test]
async fn an_accepted_prompt_is_kept_though_its_wait_is_cut_short() {
    let Some(_home) = isolated_delete_home() else {
        return;
    };
    let cases = [
        (WaitsFor::Slot, EndedBy::Cancel, "go on", 1),
        (WaitsFor::Slot, EndedBy::TimeLimit, "go on", 1),
        (WaitsFor::Slot, EndedBy::Cancel, "/agent:reviewer go on", 0),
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
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = daemon(home.path());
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
        // An agent's session keeps it in its folder.
        if !matches!(waits_for, WaitsFor::AgentSlot) {
            let unsent = UnsentContext::take(&session, PromptContext::default());
            assert_eq!(unsent.held(), PromptContext::of("context"), "{waits_for:?}");
        }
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

// Covers: a new session's first prompt is refused, not accepted to wait for
// a slot, when the session's file can't be made: a later daemon could not
// open the session. Sent again once it can be, it is accepted.
// Owner: daemon session queue.
#[tokio::test]
async fn a_prompt_is_not_accepted_into_a_session_that_cannot_be_saved() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = daemon(home.path());
    let budget = sessions.subagents.concurrency();
    budget.set_total(Some(NonZeroUsize::MIN));
    let never = CancellationToken::new();
    let _only_slot = budget.join(CapacityClass::Rho).acquire(&never).await;
    let session = load_budgeted_as(&sessions, &root, Load::Unsaved).await;
    // A file where the session's folder goes.
    std::fs::remove_dir_all(root.path()).unwrap();
    std::fs::write(root.path(), "").unwrap();

    let refused = send(&sessions, prompt(&session, "go on", None)).await;
    turn_ended(&session).await;
    let waits = !sessions.queues.sessions().is_empty();
    std::fs::remove_file(root.path()).unwrap();
    std::fs::create_dir(root.path()).unwrap();
    let accepted = send(&sessions, prompt(&session, "go on", None)).await;

    assert_eq!(
        (refused, waits, accepted),
        (Err(Some(ErrorCode::TurnEnded)), false, Ok(()))
    );
    session.cancel_turn();
    turn_ended(&session).await;
}

// Covers: a message its client asked to keep, whose accepted turn is
// cancelled before it began, waits in the queue again and is not also saved
// or shown as one that ran.
// Owner: daemon session turn task.
#[tokio::test]
async fn an_accepted_prompt_that_waits_again_is_not_in_the_conversation() {
    let Some(_home) = isolated_delete_home() else {
        return;
    };
    let mut found = Vec::new();
    let mut expected = Vec::new();
    for waits_for in [WaitsFor::Slot, WaitsFor::AgentSlot, WaitsFor::Handoff] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = daemon(home.path());
        let budget = sessions.subagents.concurrency();
        budget.set_total(Some(NonZeroUsize::MIN));
        let never = CancellationToken::new();
        let _only_slot = budget.join(CapacityClass::Rho).acquire(&never).await;
        let session = waiting(&sessions, &root, waits_for).await;
        let shown_before = prompts_shown(&session);

        let sent = SessionPromptQuery::from(prompt(&session, "go on", /*timeout_ms*/ None));
        let answer = tokio::time::timeout(TEST_BUDGET, sessions.prompt(sent.queued()))
            .await
            .expect("the daemon answers the prompt");
        session.cancel_turn();
        turn_ended(&session).await;

        found.push((
            format!("{waits_for:?}"),
            answer.is_ok(),
            saved(&session, "go on").await,
            prompts_shown(&session) - shown_before,
            session.queue.listed().messages.len(),
        ));
        expected.push((format!("{waits_for:?}"), true, 0, 0, 1));
    }
    assert_eq!(found, expected);
}
