use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::{
    self as wire, AnswerStop, ContentBlock, SessionChange, SessionConfigureParams, TurnOutcome,
};
use rho_sdk::model::Message;
use tempfile::TempDir;

use super::{
    engine::Engine,
    grant::OpenWith,
    opening::{command_menu, opening_feed},
    reopen::FirstTurn,
    test_sessions::{isolated_delete_home, load, Load},
    Sessions,
};
use crate::{
    app::{
        daemon_host::{
            jobs::{JobRegistry, JobState, JobStore, TurnEnd, TurnRecord},
            wire::session_to_wire,
        },
        pull_requests::ScriptedForge,
    },
    caller_context::CallerContext,
    config::Config,
    session::{SavedAgent, Session, SessionOrigin, SessionProvenance},
};
use rho_other_agents::agent_runtime::AgentRuntime;

/// What a reopened session's replay shows of its conversation.
#[derive(Debug, PartialEq)]
enum Replayed {
    User(String),
    Answer(String),
}

/// What a client attaching to a reopened session is shown.
#[derive(Debug, PartialEq)]
struct Reopened {
    replayed: Vec<Replayed>,
    state: wire::JobState,
    turn: Option<wire::TurnId>,
}

// Covers: a session whose conversation moved back to an earlier node of its
// tree after a turn answered, then reopened from its job's record as after
// an unload, replays the restored conversation alone and attaches idle, as
// its live stream said at the restore. The record's last answer is of a
// turn the conversation no longer holds, and a TUI appends a replayed
// answer the rows before it did not show (#1818); a `rho attach` told the
// job completed that turn waits for its replayed end and reports it
// missing.
// Owner: daemon session reopening.
#[tokio::test]
async fn a_reopened_session_attaches_to_the_conversation_its_restore_left() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let session = load(&sessions, &root, Load::Saved).await;
    let first = {
        let mut runtime = session.engine.lock().await;
        let runtime = runtime.as_mut().unwrap().as_rho_mut().unwrap();
        for text in ["first", "second"] {
            runtime
                .append_context(
                    text.into(),
                    Message::user_text(text),
                    /*display_key*/ None,
                    [],
                )
                .unwrap();
        }
        super::turn::save_transcript(&session, runtime);
        let rows = runtime.saved_history().unwrap().display_rows().unwrap();
        rows[0].origin.as_ref().unwrap().node.clone()
    };
    let turn = TurnRecord::starting(/*key*/ None);
    let id = turn.id.clone();
    sessions
        .jobs
        .start_turn(&session.job, turn, CallerContext::ROOT)
        .unwrap();
    let answered = TurnOutcome::Answered {
        text: "answer to second".into(),
        stop: AnswerStop::EndTurn,
    };
    session.end_turn(id, Some(answered), TurnEnd::Completed);
    let (told, waited) = std::sync::mpsc::channel();
    let jobs = Arc::downgrade(&sessions.jobs);
    sessions.jobs.on_wait(move |id| {
        let job = jobs.upgrade().and_then(|jobs| jobs.get(id));
        let _ = told.send(job.map(|job| job.state));
    });

    sessions
        .configure(SessionConfigureParams {
            session: session_to_wire(session.id.clone()),
            change: SessionChange::SelectNode {
                node: first.as_str().to_owned(),
            },
        })
        .await
        .unwrap();
    assert!(
        waited.try_iter().any(|state| state == Some(JobState::Idle)),
        "answered before the disk has the move"
    );
    let runtime = session.engine.lock().await;
    let runtime = runtime.as_ref().unwrap().as_rho().unwrap();
    let (reopened, _, _) = opening_feed(
        &sessions.jobs.get(&session.job).unwrap(),
        runtime,
        &Config::default(),
        /*auths*/ &[],
        &command_menu(runtime, &Config::default()),
    );

    let attached = reopened.attach(crate::app::daemon_host::sessions::feed::ResumeFrom::default());
    let replayed = reopened
        .reset_replay_for_tests()
        .into_iter()
        .filter_map(|event| match event {
            wire::SessionEvent::UserMessage { content, .. } => match content.as_slice() {
                [ContentBlock::Text { text }] => Some(Replayed::User(text.clone())),
                _ => None,
            },
            wire::SessionEvent::TurnEnded {
                outcome: TurnOutcome::Answered { text, .. },
                ..
            } => Some(Replayed::Answer(text)),
            _ => None,
        })
        .collect();
    assert_eq!(
        Reopened {
            replayed,
            state: attached.job,
            turn: attached.turn,
        },
        Reopened {
            replayed: vec![Replayed::User("first".into())],
            state: wire::JobState::Idle,
            turn: None,
        }
    );
}

// Covers: a saved session another runtime's agent runs, which no job of this
// daemon records, keeps its conversation when its reopen is refused at
// admission, here as it cannot keep its starter's choice, and a retry opens
// it. A miss deletes the conversation as if the session were new.
// Kills: a refused add that tells a new session by its new job.
// Owner: daemon session reopening.
#[tokio::test]
async fn a_refused_reopen_keeps_the_agents_conversation_for_a_retry() {
    let Some(home) = isolated_delete_home() else {
        return;
    };
    let (root, workspace) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let jobs = Arc::new(JobRegistry::open(JobStore::open(&home).unwrap()));
    let sessions = Sessions::new(jobs, &home, ScriptedForge::new());
    let lead = load(&sessions, &root, Load::Saved).await;
    sessions
        .configure(SessionConfigureParams {
            session: session_to_wire(lead.id.clone()),
            change: SessionChange::StartedSessionPermissionMode {
                mode: Some(wire::PermissionMode::Plan),
            },
        })
        .await
        .unwrap();
    let id = rho_sdk::SessionId::new();
    let runtime = AgentRuntime::ClaudeCli;
    let (saved, folder) = Session::create_on_agent(
        workspace.path(),
        id.as_str(),
        SavedAgent::named(runtime.session_agent().unwrap(), "any"),
        runtime,
        SessionProvenance {
            started_by: Some(lead.id.to_string()),
            ..SessionOrigin::Daemon.into()
        },
        wire::PermissionMode::Plan,
    )
    .unwrap();
    let model = rho_sdk::model::ModelIdentity::new("claude-code", "claude-code", "opus");
    saved.save_engine_prompt("remember this", model).unwrap();
    let file = saved.path().to_owned();
    drop(saved);
    // A folder where the copy's mark goes: it reads as no copy, and the
    // starter's choice cannot be saved over it.
    let blocked = folder.join("follows_starter.json");
    std::fs::create_dir_all(&blocked).unwrap();
    let with = OpenWith::of_open(&lead, CallerContext::ROOT);
    let wire_id = session_to_wire(id.clone());
    let open = || sessions.session(&wire_id, &with, FirstTurn::Daemon);

    let before = std::fs::read(&file).unwrap();
    let refused = open().await.map(drop).map_err(|error| error.error_code());
    let after = std::fs::read(&file).ok();
    std::fs::remove_dir(&blocked).unwrap();
    let reopened = open().await.unwrap();
    let engine = reopened.engine.lock().await;
    let Some(Engine::Acp(turns)) = engine.as_ref() else {
        panic!("the session reopens on its agent");
    };
    let conversation: Vec<Message> = turns
        .file()
        .active_display_history()
        .unwrap()
        .into_iter()
        .map(|row| row.message)
        .collect();

    assert_eq!(
        (refused, after, conversation),
        (
            Err(Some(wire::ErrorCode::SessionOpenFailed)),
            Some(before),
            vec![Message::user_text("remember this")],
        )
    );
}
