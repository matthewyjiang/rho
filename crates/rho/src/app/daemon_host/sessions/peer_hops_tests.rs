use std::{sync::Arc, time::SystemTime};

use pretty_assertions::assert_eq;
use rho_protocol::{
    self as wire, ContentBlock, ErrorCode, SessionPromptParams, SessionPromptQuery,
    SessionSteerParams, SessionSteerQuery,
};
use tempfile::TempDir;
use tokio::{sync::mpsc, time::timeout};

use super::super::{
    super::{
        jobs::{JobRegistry, JobStore},
        wire::session_to_wire,
    },
    inputs::Asker,
    test_events::question,
    test_sessions::{load, load_started, Load, TEST_BUDGET},
    LoadedSession, Sessions,
};
use crate::{
    app::pull_requests::ScriptedForge,
    caller_context::{Access, CallerContext, Scope, Workspaces},
};

/// Prompts `to` as session `from`'s `sessions` tool does: under a grant one
/// level down, naming `from`. Returns once the turn began; the provider
/// never answers, so it runs on.
async fn prompt_from(sessions: &Sessions, from: &LoadedSession, to: &LoadedSession) {
    let grant = CallerContext {
        depth: 1,
        scope: Scope {
            access: Access::Write,
            workspaces: Workspaces::Any,
            origin: None,
            max_mode: None,
        },
    };
    let mut query = SessionPromptQuery::from(SessionPromptParams {
        author: wire::PromptAuthor::Person,
        session: session_to_wire(to.id.clone()),
        content: vec![ContentBlock::Text {
            text: "hello".into(),
        }],
        timeout_ms: None,
        environment: std::iter::empty::<(String, String)>().collect(),
        idempotency_key: None,
        grant: Some(grant.into()),
    });
    query.from = Some(session_to_wire(from.id.clone()));
    timeout(TEST_BUDGET, sessions.prompt(query))
        .await
        .expect("the daemon answers the prompt")
        .expect("the prompt starts a turn");
}

// Covers: a session whose turn another session's prompt started replies to
// it with a prompt of its own: that is a hop of their conversation, as a
// reply to its notice is, while its prompt to a third session it never
// heard from is not. A miss lets two sessions that answer each other with
// prompts, rather than by ending their turns, talk past the budget.
// Owner: daemon peer conversation budget, whom a turn heard from.
#[tokio::test]
async fn a_reply_to_the_prompt_that_started_the_turn_is_a_hop() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let [a, b, c] = [
        load(&sessions, &root, Load::Saved).await,
        load(&sessions, &root, Load::Saved).await,
        load(&sessions, &root, Load::Saved).await,
    ];

    prompt_from(&sessions, &a, &b).await;
    prompt_from(&sessions, &b, &a).await;
    prompt_from(&sessions, &b, &c).await;
    let hops = |from: &LoadedSession, to: &LoadedSession| {
        sessions
            .jobs
            .hops_between((&from.job, &from.address()), (&to.job, &to.address()))
    };

    assert_eq!([hops(&b, &a), hops(&b, &c)], [1, 0]);
}

/// Steers `to`'s running turn as session `from`'s `sessions` tool does,
/// once the turn's run takes input.
async fn steer_from(sessions: &Sessions, from: &LoadedSession, to: &LoadedSession) {
    let steered = async {
        loop {
            let mut query = SessionSteerQuery::from(SessionSteerParams {
                session: session_to_wire(to.id.clone()),
                text: "hello".into(),
            });
            query.from = Some(session_to_wire(from.id.clone()));
            match sessions.steer(query).await {
                Ok(_) => return,
                Err(error) => assert_eq!(error.error_code(), Some(ErrorCode::NotSteerable)),
            }
            tokio::task::yield_now().await;
        }
    };
    timeout(TEST_BUDGET, steered)
        .await
        .expect("the turn takes the steer");
}

/// How the lead writes to the session it started.
#[derive(Clone, Copy, Debug)]
enum Writes {
    Prompt,
    Steer,
    Answer,
}

// Covers: a session's starter that writes to it, by a prompt, a message that
// joins its turn or an answer to its question, starts its conversation with
// a peer over, while a steer of another peer leaves it. A miss refuses two
// workers their lead just directed, or never refuses two that talk while a
// third writes to them.
// Owner: daemon peer conversation budget, the starter's messages.
#[tokio::test]
async fn a_starters_message_starts_the_count_over() {
    for writes in [Writes::Prompt, Writes::Steer, Writes::Answer] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = Sessions::new(
            Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
            home.path(),
            ScriptedForge::new(),
        );
        let lead = load(&sessions, &root, Load::Saved).await;
        let worker = load_started(&sessions, &root, &lead).await;
        let peer = load(&sessions, &root, Load::Saved).await;
        let other = load(&sessions, &root, Load::Saved).await;
        let hops = || {
            sessions.jobs.hops_between(
                (&worker.job, &worker.address()),
                (&peer.job, &peer.address()),
            )
        };
        sessions.jobs.count_hop(&worker.job, &peer.address());
        sessions.jobs.count_hop(&peer.job, &worker.address());

        let (control, _answers) = mpsc::unbounded_channel();
        let before = match writes {
            Writes::Prompt => {
                let before = hops();
                prompt_from(&sessions, &lead, &worker).await;
                before
            }
            Writes::Steer => {
                prompt_from(&sessions, &other, &worker).await;
                steer_from(&sessions, &other, &worker).await;
                let before = hops();
                steer_from(&sessions, &lead, &worker).await;
                before
            }
            Writes::Answer => {
                prompt_from(&sessions, &other, &worker).await;
                worker.change_inputs(|inputs| {
                    inputs.note(Asker::Turn, &control, &question("q"), SystemTime::now());
                });
                let before = hops();
                sessions
                    .answer_question(wire::SessionAnswerQuestionParams {
                        session: session_to_wire(worker.id.clone()),
                        request: wire::InputRequestId(0),
                        answer: wire::QuestionAnswer::Decline,
                        by: session_to_wire(lead.id.clone()),
                    })
                    .await
                    .expect("its starter may answer");
                before
            }
        };

        assert_eq!((before, hops()), (2, 0), "{writes:?}");
    }
}
