use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::{
    self as wire, AnswerStop, ContentBlock, SessionChange, SessionConfigureParams, TurnOutcome,
};
use rho_sdk::model::Message;
use tempfile::TempDir;

use super::{
    opening::{command_menu, opening_feed},
    test_sessions::{load, Load},
    Sessions,
};
use crate::{
    app::{
        daemon_host::{
            jobs::{JobRegistry, JobStore, TurnEnd, TurnRecord},
            wire::session_to_wire,
        },
        pull_requests::ScriptedForge,
    },
    caller_context::CallerContext,
    config::Config,
};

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

    sessions
        .configure(SessionConfigureParams {
            session: session_to_wire(session.id.clone()),
            change: SessionChange::SelectNode {
                node: first.as_str().to_owned(),
            },
        })
        .await
        .unwrap();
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
