use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::{self as wire, ContentBlock, SessionPromptParams, SessionPromptQuery};
use tempfile::TempDir;
use tokio::time::timeout;

use super::super::{
    super::{
        jobs::{JobRegistry, JobStore},
        wire::session_to_wire,
    },
    test_sessions::{load, Load, TEST_BUDGET},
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
