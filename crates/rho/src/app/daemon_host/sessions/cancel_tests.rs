use std::{sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use rho_protocol::{ContentBlock, PromptAuthor, SessionPromptParams};
use rho_sdk::{
    model::{self, Message, ModelIdentity, ModelResponse},
    provider::{ScriptedProvider, ScriptedTurn},
};
use tempfile::TempDir;
use tokio::{
    runtime::Handle,
    time::{timeout, Instant},
};

use super::{
    super::{
        super::jobs::{JobRegistry, JobState, JobStore, TurnEnd},
        start::Entered,
        test_sessions::{load_on, Load},
        LoadedSession, OpenWith, Sessions, TurnTask,
    },
    CancelCause,
};
use crate::{
    app::{
        bot::Asker,
        daemon_host::{sessions::marks::Sender, wire::session_to_wire},
        prompt_content::{Prompt, PromptContext},
        pull_requests::ScriptedForge,
    },
    caller_context::CallerContext,
    daemon::Ending,
};

/// Bounds each wait on the daemon's own tasks; never the way a test syncs.
const TEST_BUDGET: Duration = Duration::from_secs(10);

struct Fixture {
    _dirs: (TempDir, TempDir),
    sessions: Arc<Sessions>,
    session: Arc<LoadedSession>,
    provider: Arc<ScriptedProvider>,
}

impl Fixture {
    async fn new() -> Self {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = Sessions::new(
            Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
            home.path(),
            ScriptedForge::new(),
        );
        let reply = model::ContentBlock::Text("hello".into());
        let reply = ScriptedTurn::completed(ModelResponse::Assistant(vec![reply]));
        let identity = ModelIdentity::new("test", "test", "model");
        let provider = Arc::new(ScriptedProvider::new(identity, [reply]));
        let session = load_on(&sessions, &root, Load::Saved, provider.clone()).await;
        Self {
            _dirs: (root, home),
            sessions,
            session,
            provider,
        }
    }

    fn prompt(&self, content: Vec<ContentBlock>) -> SessionPromptParams {
        SessionPromptParams {
            author: PromptAuthor::Person,
            session: session_to_wire(self.session.id.clone()),
            content,
            timeout_ms: None,
            environment: std::iter::empty::<(String, String)>().collect(),
            idempotency_key: None,
            grant: None,
        }
    }

    fn state(&self) -> Option<JobState> {
        self.sessions
            .jobs
            .get(&self.session.job)
            .map(|record| record.state)
    }
}

// Covers: a turn cancelled while it waits for the session's runtime ends at
// once, though whoever holds the runtime keeps it, and its prompt never
// runs; the next prompt then queues, runs once the runtime is free, and
// carries the context of the one that never ran. A daemon that looks at the
// cancel only once it has the runtime never answers the first prompt; one
// that drops its context sends the second without it.
// Owner: daemon session turn task.
#[tokio::test]
async fn a_turn_cancelled_while_it_waits_for_the_runtime_ends_at_once() {
    let fixture = Fixture::new().await;
    let text = |text: &str| ContentBlock::Text { text: text.into() };
    let context = ContentBlock::Context {
        text: "context".into(),
    };
    let held = fixture.session.engine.lock().await;

    let first = fixture.prompt(vec![text("first"), context]);
    let cancel = async {
        while fixture.session.turn().active.is_none() {
            tokio::task::yield_now().await;
        }
        fixture.session.cancel_turn();
    };
    let both = async { tokio::join!(fixture.sessions.prompt(first), cancel) };
    let (first, ()) = timeout(TEST_BUDGET, both)
        .await
        .expect("the cancelled turn ends while the runtime is held");
    first.expect_err("the turn never begins");
    let ended = fixture.state();

    let release = async {
        while fixture.session.turn().active.is_none() {
            tokio::task::yield_now().await;
        }
        drop(held);
    };
    let second = fixture
        .sessions
        .prompt(fixture.prompt(vec![text("second")]));
    let both = async { tokio::join!(second, release) };
    let (second, ()) = timeout(TEST_BUDGET, both)
        .await
        .expect("the next prompt begins");
    second.unwrap();
    let last = timeout(TEST_BUDGET, fixture.sessions.turn_ended(&fixture.session));
    last.await.expect("the next turn ends");

    let requests = fixture.provider.recorded_requests();
    let sent: Vec<bool> = ["first", "context", "second"]
        .map(|text| {
            requests.iter().any(|request| {
                (request.messages.iter())
                    .filter(|message| matches!(message, Message::User(_)))
                    .any(|message| format!("{message:?}").contains(text))
            })
        })
        .into();
    assert_eq!(
        (ended, requests.len(), sent),
        (
            Some(JobState::Ended(TurnEnd::Cancelled)),
            1,
            vec![false, true, true]
        )
    );
}

// Covers: the daemon's stop, which takes the runtime as a sign that every
// turn's end is recorded, gets it from a turn cancelled while it waited only
// once that end is. A turn that gives up its place first lets the stop pass,
// which records it interrupted, or not at all.
// Owner: daemon session turn task.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_stop_waits_for_the_end_of_a_turn_cancelled_in_line() {
    let fixture = Fixture::new().await;
    let (sessions, session) = (&fixture.sessions, &fixture.session);
    let held = Arc::clone(&session.engine).lock_owned().await;
    let with = OpenWith::of_open(session, CallerContext::ROOT);
    let started = sessions.start_turn(
        session,
        &mut session.turn(),
        &with,
        /*key*/ None,
        /*limit*/ None,
        /*prompted_by*/ None,
    );
    let Ok(Entered::Started(turn)) = started else {
        panic!("the session is free");
    };
    let task = TurnTask {
        session: Arc::clone(session),
        turn,
        stopping: sessions.stopping.clone(),
        pull_requests: sessions.pull_requests.at_turn_end(),
    };
    let prompt = Prompt::parse(&[
        ContentBlock::Text {
            text: "hello".into(),
        },
        ContentBlock::Context {
            text: "context".into(),
        },
    ]);
    let ended = task.spawn(
        prompt.unwrap(),
        PromptAuthor::Person,
        Sender::Person,
        /*written_by*/ None,
        Asker::Other,
    );

    // The turn lock keeps the end from being recorded, on a thread of its own.
    let (waiting, runtime) = (Arc::clone(session), Handle::current());
    let let_go_early = tokio::task::spawn_blocking(move || {
        let slot = waiting.turn();
        waiting.cancel_turn_for(&slot, CancelCause::Stopped);
        // The cancelled turn gives its context back before it waits for the
        // turn lock.
        let given_back = async {
            while *waiting.held_context.lock().unwrap() == PromptContext::default() {
                tokio::task::yield_now().await;
            }
        };
        let ended = runtime.block_on(timeout(TEST_BUDGET, given_back));
        ended.expect("the cancelled turn ends");
        drop(held);
        waiting.engine.try_lock().is_ok()
    });
    let let_go_early = let_go_early.await.unwrap();
    let stopped = timeout(TEST_BUDGET, sessions.stop(Ending::Stop, Instant::now()));
    let drained = stopped.await.expect("the stop gets the runtime");

    assert_eq!(
        (let_go_early, drained, ended.await.unwrap(), fixture.state()),
        (
            false,
            true,
            TurnEnd::Cancelled,
            Some(JobState::Ended(TurnEnd::Cancelled))
        )
    );
}
