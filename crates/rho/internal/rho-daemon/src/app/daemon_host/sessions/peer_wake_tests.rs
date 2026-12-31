use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::SystemTime,
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    self as wire, ContentBlock, ErrorCode, IdempotencyKey, InputAnswer, InputRequestId,
    SessionPromptParams, SessionSteerParams, SessionSteerQuery, TurnId,
};
use rho_sdk::model::Message;
use tempfile::TempDir;
use tokio::{sync::mpsc, time::timeout};

use super::super::{
    grant::OpenWith,
    inputs::Asker,
    job_record::SessionJobRecord,
    peer_links::PeerLinks,
    peer_wake::PeerWake,
    pull_request_wake::watch_for_tests,
    reopen::FirstTurn,
    test_events::{approval, elicitation, plan, question},
    test_sessions::{
        insert, load, load_started, opened_unadded, opened_waking, prompts_shown, seen, until,
        Load, Seen, TEST_BUDGET,
    },
    LoadedSession, SavedOpening, SessionLimit, Sessions,
};
use crate::app::daemon_host::{
    jobs::{
        JobId, JobRecord, JobRegistry, JobStore, OwedWord, StarterNotice, TurnEnd, TurnRecord,
        Word, WordChange, WorkLeft,
    },
    wire::session_to_wire,
};
use rho_other_agents::grant_limits::Workspaces;
use rho_pull_requests::ScriptedForge;
use rho_sessions::{
    app::{
        peer_sessions::{PeerEvent, PeerInbox, PeerNotice, PeerTurnEnd},
        session_address::Addressed,
        session_runtime::{HangUntilCancel, SessionEvent, TurnControl},
        starter_report::{ReportKind, StarterReport},
    },
    caller_context::CallerContext,
};

/// What every prompt of these tests asks.
const PROMPT: &str = "hello";

fn prompt_params(session: &LoadedSession, key: Option<IdempotencyKey>) -> SessionPromptParams {
    SessionPromptParams {
        author: wire::PromptAuthor::Person,
        session: session_to_wire(session.id.clone()),
        content: vec![ContentBlock::Text {
            text: PROMPT.into(),
        }],
        timeout_ms: None,
        environment: std::iter::empty::<(String, String)>().collect(),
        idempotency_key: key,
        grant: None,
    }
}

/// Prompts `session` under `key`; returns once its turn began. The provider
/// never answers, so the turn runs until it is cancelled.
async fn prompt(
    sessions: &Sessions,
    session: &LoadedSession,
    key: Option<IdempotencyKey>,
) -> Result<TurnId, Option<ErrorCode>> {
    timeout(TEST_BUDGET, sessions.prompt(prompt_params(session, key)))
        .await
        .expect("the daemon answers the prompt")
        .map(|started| started.response.turn)
        .map_err(|error| error.error_code())
}

/// Prompts `session` as the `sessions` tool of the session whose inbox is
/// `caller` does: registered first, the registration gone once the daemon
/// answered.
async fn prompt_from(
    sessions: &Sessions,
    caller: &PeerInbox,
    session: &LoadedSession,
) -> Result<TurnId, Option<ErrorCode>> {
    let registration = caller.register(session.address());
    prompt(sessions, session, Some(registration.key())).await
}

/// Has `query` join its session's running turn, once the turn's run takes
/// input, under `limit` when a linked machine sends it.
async fn join(sessions: &Sessions, query: SessionSteerQuery, limit: Option<&SessionLimit>) {
    let joined = async {
        while let Err(error) = sessions.steer_within(query.clone(), limit).await {
            assert_eq!(error.error_code(), Some(ErrorCode::NotSteerable));
            tokio::task::yield_now().await;
        }
    };
    timeout(TEST_BUDGET, joined)
        .await
        .expect("the turn takes the message");
}

fn steer_query(session: &LoadedSession) -> SessionSteerQuery {
    SessionSteerQuery::from(SessionSteerParams {
        session: session_to_wire(session.id.clone()),
        text: "use tabs".into(),
    })
}

/// Cancels `session`'s turn and returns once its job recorded the end.
async fn cancel(sessions: &Sessions, session: &LoadedSession) {
    session.cancel_turn();
    let ended = || {
        sessions
            .jobs
            .get(&session.job)
            .is_some_and(|job| !job.state.in_progress())
    };
    until(ended, "the cancelled turn ends").await;
}

/// The sessions the notification cards a session's clients were shown
/// refer to, in order.
fn cards(session: &LoadedSession) -> Vec<Option<String>> {
    session
        .feed
        .buffered_for_tests()
        .into_iter()
        .filter_map(|event| match event {
            wire::SessionEvent::Card {
                display: Some(card),
                ..
            } => Some(card.reference),
            _ => None,
        })
        .collect()
}

/// Each input request a session's clients were shown open, and whether it
/// was told to its starter.
fn told_starter(session: &LoadedSession) -> Vec<(u64, bool)> {
    session
        .feed
        .buffered_for_tests()
        .into_iter()
        .filter_map(|event| match event {
            wire::SessionEvent::InputRequested { request } => {
                Some((request.id.0, request.told_starter))
            }
            _ => None,
        })
        .collect()
}

/// Who holds each request open on a session, as `rho/job/list` lists it,
/// and whether it is the person's.
fn listed_holders(session: &LoadedSession) -> Vec<(Option<wire::SessionId>, bool)> {
    session
        .feed
        .live()
        .inputs
        .iter()
        .map(|request| (request.held_by.clone(), request.for_person()))
        .collect()
}

/// A session the fixture's starter started, asking it a question it is
/// told of.
async fn asking_starter(
    fixture: &Fixture,
) -> (Arc<LoadedSession>, mpsc::UnboundedReceiver<TurnControl>) {
    let child = fixture.session().await;
    prompt_from(&fixture.sessions, fixture.inbox(), &child)
        .await
        .expect("the prompt starts a turn");
    let (control, answers) = mpsc::unbounded_channel();
    child.change_inputs(|inputs| {
        inputs.note(Asker::Turn, &control, &question("pick"), SystemTime::now());
    });
    (child, answers)
}

fn ended(session: &LoadedSession) -> PeerNotice {
    PeerNotice {
        session: session.address(),
        from: None,
        // Untitled: named by its first message.
        name: Some(PROMPT.into()),
        event: PeerEvent::TurnEnded(PeerTurnEnd::Cancelled),
    }
}

fn asking(session: &LoadedSession, request: u64) -> PeerNotice {
    PeerNotice {
        session: session.address(),
        from: None,
        // Untitled: named by its first message.
        name: Some(PROMPT.into()),
        event: PeerEvent::WaitingForInput {
            request: InputRequestId(request),
            ask: "ask".into(),
            passed_up: None,
        },
    }
}

/// A daemon with a starter session whose client asked for daemon turns
/// (`idle_wake: turn`), so it has an inbox for the turns it starts.
struct Fixture {
    root: TempDir,
    _home: TempDir,
    sessions: Arc<Sessions>,
    starter: Arc<LoadedSession>,
}

impl Fixture {
    /// The starter, its idle watcher running, as the daemon adds it.
    async fn watched() -> Self {
        let fixture = Self::unwatched().await;
        fixture.sessions.watch_idle_results(&fixture.starter);
        fixture
    }

    /// The starter with no idle watcher, so nothing takes its notices but
    /// the test.
    async fn unwatched() -> Self {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = Sessions::new(
            Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
            home.path(),
            ScriptedForge::new(),
        );
        let starter = load_starter(&sessions, &root).await;
        Self {
            root,
            _home: home,
            sessions,
            starter,
        }
    }

    /// A session the starter started, as session control's `new` opens one.
    async fn session(&self) -> Arc<LoadedSession> {
        load_started(&self.sessions, &self.root, &self.starter).await
    }

    fn inbox(&self) -> &PeerInbox {
        inbox(&self.starter)
    }

    /// Waits until the starter's clients were shown `count` notification
    /// cards, then cancels the starter's turn that showed them.
    async fn shown_then_cancelled(&self, count: usize) {
        until(
            || cards(&self.starter).len() == count,
            "the starter shows the notices",
        )
        .await;
        cancel(&self.sessions, &self.starter).await;
    }
}

/// A session that takes daemon turns, as the daemon adds it. It has history,
/// as a session that started a turn elsewhere does, so the daemon's turn has
/// something to continue.
async fn load_starter(sessions: &Sessions, root: &TempDir) -> Arc<LoadedSession> {
    let starter = load(sessions, root, Load::Waking).await;
    sessions
        .configure(wire::SessionConfigureParams {
            session: session_to_wire(starter.id.clone()),
            change: wire::SessionChange::Context {
                text: "earlier work".into(),
                display: "earlier work".into(),
            },
        })
        .await
        .expect("the starter takes context");
    starter.report_activity();
    starter
}

fn inbox(session: &LoadedSession) -> &PeerInbox {
    session
        .peer_wake
        .links
        .inbox()
        .expect("a session that takes daemon turns has an inbox")
}

// Covers: a turn the starter's call started keeps the starter active while
// it runs; once every such turn ended, the idle starter, which no client
// follows, is woken by exactly one turn that shows each notice, oldest
// first, and leaves nothing outstanding. A miss leaves the starter polling
// `sessions wait`, floods it with a turn per notice, or loops delivery
// turns.
// Owner: daemon wake for started sessions.
#[tokio::test]
async fn one_turn_wakes_an_idle_starter_for_the_turns_it_started() {
    use wire::SessionActivity::{Active, Settled};
    for count in [1, 3] {
        let fixture = Fixture::watched().await;
        let mut children = Vec::new();
        for _ in 0..count {
            let child = fixture.session().await;
            prompt_from(&fixture.sessions, fixture.inbox(), &child)
                .await
                .expect("the prompt starts a turn");
            children.push(child);
        }
        let owed_while_running = fixture.inbox().outstanding();

        // Held, so a delivery turn the first end starts takes nothing until
        // every turn ended.
        let held = fixture.starter.engine.lock().await;
        for child in &children {
            cancel(&fixture.sessions, child).await;
        }
        drop(held);
        fixture.shown_then_cancelled(count).await;

        assert_eq!(
            (
                owed_while_running,
                seen(&fixture.starter),
                cards(&fixture.starter),
                fixture.inbox().outstanding(),
            ),
            (
                true,
                vec![
                    Seen::Activity(Settled),
                    Seen::Activity(Active),
                    Seen::TurnRunning,
                    Seen::TurnEnded,
                    Seen::Activity(Settled),
                ],
                children
                    .iter()
                    .map(|child| Some(child.id.to_string()))
                    .collect::<Vec<_>>(),
                false,
            ),
            "{count} started"
        );
    }
}

// Covers: a starter hears of a turn's end only once the end is on disk, and so
// do the session's clients. Told before, a daemon killed right then has the
// next one tell it again, as an interruption, and the answer is gone from the
// job. With the end shown before, a starter that waits on the session goes on
// without the notice, which then wakes it for a turn of its own.
// Owner: daemon wake for started sessions.
#[tokio::test]
async fn a_starter_hears_of_an_end_once_it_is_saved() {
    let fixture = Fixture::unwatched().await;
    let child = fixture.session().await;
    prompt_from(&fixture.sessions, fixture.inbox(), &child)
        .await
        .expect("the prompt starts a turn");
    let told_as_it_waits = Arc::new(Mutex::new(Vec::new()));
    let (seen, starter) = (Arc::clone(&told_as_it_waits), Arc::clone(&fixture.starter));
    let (jobs, watched) = (Arc::downgrade(&fixture.sessions.jobs), Arc::clone(&child));
    fixture.sessions.jobs.on_wait(move |waits| {
        let job = jobs.upgrade().and_then(|jobs| jobs.get(&watched.job));
        if job.is_some_and(|job| job.id == *waits && !job.state.in_progress()) {
            let shows_the_turn = watched.feed.live().turn_elapsed_ms.is_some();
            let told = inbox(&starter).has_notices();
            seen.lock().unwrap().push((told, shows_the_turn));
        }
    });

    cancel(&fixture.sessions, &child).await;

    assert_eq!(*told_as_it_waits.lock().unwrap(), [(false, true)]);
    assert_eq!(fixture.inbox().take().notices, [ended(&child)]);
}

/// Which key a case's prompt carries.
#[derive(Clone, Copy, Debug)]
enum Key {
    /// One the starter registered.
    Registered,
    /// None, as a person's client or a caller the daemon tells nothing
    /// sends.
    Absent,
    /// The client's own, which nobody registered.
    Unregistered,
    /// One the starter registered for another session.
    ForAnother,
}

// Covers: only the turn a prompt the starter registered starts tells the
// starter; a turn a person, or a caller with no inbox, starts tells nobody,
// and so does one whose prompt names a key nobody registered, or one the
// starter registered for another session. A miss wakes an agent for its
// user's own work.
// Owner: daemon wake for started sessions.
#[tokio::test]
async fn only_the_turn_a_registered_prompt_starts_tells_the_starter() {
    let cases = [
        (Key::Registered, true),
        (Key::Absent, false),
        (Key::Unregistered, false),
        (Key::ForAnother, false),
    ];
    for (key, tells) in cases {
        let fixture = Fixture::unwatched().await;
        let child = fixture.session().await;
        let started = match key {
            Key::Registered => prompt_from(&fixture.sessions, fixture.inbox(), &child).await,
            Key::Absent => prompt(&fixture.sessions, &child, /*key*/ None).await,
            Key::Unregistered => {
                let key = IdempotencyKey::new("the client's own");
                prompt(&fixture.sessions, &child, Some(key)).await
            }
            Key::ForAnother => {
                let elsewhere = fixture.session().await;
                let registration = fixture.inbox().register(elsewhere.address());
                prompt(&fixture.sessions, &child, Some(registration.key())).await
            }
        };
        started.expect("the prompt starts a turn");
        let owed_while_running = fixture.inbox().outstanding();
        cancel(&fixture.sessions, &child).await;
        let expected = if tells {
            vec![ended(&child)]
        } else {
            Vec::new()
        };

        assert_eq!(
            (owed_while_running, fixture.inbox().take().notices),
            (tells, expected),
            "{key:?}"
        );
    }
}

// Covers: of two callers that registered a prompt of one session, a turn
// tells only the one whose prompt started it; a second caller whose prompt
// the busy session refuses owes nothing, and a turn it starts once that one
// ended tells it alone. A miss tells a caller of a turn it never started,
// or keeps the refused caller loaded forever.
// Owner: daemon wake for started sessions.
#[tokio::test]
async fn a_turn_tells_only_the_caller_whose_prompt_started_it() {
    let fixture = Fixture::unwatched().await;
    let other = load_starter(&fixture.sessions, &fixture.root).await;
    let child = fixture.session().await;
    let (first, second) = (fixture.inbox(), inbox(&other));

    // Each turn starts while the other caller holds a registration of the
    // child too, so a claim on the session alone tells the wrong caller of
    // one of the two turns, whichever inbox the daemon looks in first.
    let second_registered = second.register(child.address());
    prompt_from(&fixture.sessions, first, &child)
        .await
        .expect("the prompt starts a turn");
    let refused = prompt(&fixture.sessions, &child, Some(second_registered.key()))
        .await
        .map(|_| ());
    let second_owed_once_refused = second.outstanding();
    cancel(&fixture.sessions, &child).await;
    let told_of_the_first = (first.take().notices, second.take().notices);
    drop(second_registered);
    let _first_registered = first.register(child.address());
    prompt_from(&fixture.sessions, second, &child)
        .await
        .expect("the prompt starts a turn");
    cancel(&fixture.sessions, &child).await;
    let told_of_the_second = (first.take().notices, second.take().notices);

    assert_eq!(
        (
            refused,
            second_owed_once_refused,
            told_of_the_first,
            told_of_the_second
        ),
        (
            Err(Some(ErrorCode::SessionBusy)),
            false,
            (vec![ended(&child)], Vec::new()),
            (Vec::new(), vec![ended(&child)]),
        )
    );
}

// Covers: a prompt whose turn ended before it began was answered with that end,
// so its sender is told nothing more as it loads. A miss tells it again after
// each such prompt, in a turn of its own.
// Owner: daemon wake for started sessions.
#[tokio::test]
async fn a_sender_whose_prompt_was_refused_hears_no_notice_of_it() {
    let fixture = Fixture::unwatched().await;
    let child = fixture.session().await;
    let held = child.engine.try_lock().unwrap();
    let mut refused = Box::pin(prompt_from(&fixture.sessions, fixture.inbox(), &child));
    assert!(futures_util::poll!(refused.as_mut()).is_pending());
    child.cancel_turn();
    drop(held);
    let refused = refused.await;

    fixture.sessions.tell_untold_ends(&fixture.starter);

    assert_eq!(
        (refused, fixture.inbox().take().notices),
        (Err(Some(ErrorCode::TurnEnded)), Vec::new())
    );
}

// Covers: a started turn tells its starter of each question once, as it
// opens, naming the request and what it asks, though it closes before a
// boundary takes the notice, and its close tells nothing; an approval, a
// plan approval or a question for the user alone, as an MCP server's
// elicitation is, tells nothing, since only a person answers it; the turn's
// end follows. A miss leaves the starter waiting on a session that waits
// on a person, or tells it of one question twice.
// Owner: daemon wake for started sessions.
#[tokio::test]
async fn a_started_turn_tells_its_starter_of_each_question_once() {
    let fixture = Fixture::unwatched().await;
    let child = fixture.session().await;
    prompt_from(&fixture.sessions, fixture.inbox(), &child)
        .await
        .expect("the prompt starts a turn");
    let (control, _answers) = mpsc::unbounded_channel();
    let ask = |event: &SessionEvent| {
        child.change_inputs(|inputs| inputs.note(Asker::Turn, &control, event, SystemTime::now()));
    };
    let answer = |request| {
        child
            .change_inputs(|inputs| {
                inputs.answer(
                    InputRequestId(request),
                    InputAnswer::Decline,
                    /*fingerprint*/ None,
                )
            })
            .unwrap();
    };
    let taken = || fixture.inbox().take().notices;

    ask(&approval(0));
    let approval_opened = taken();
    ask(&plan(0));
    let plan_opened = taken();
    ask(&question("pick"));
    answer(2);
    let closed_before_taken = taken();
    ask(&question("again"));
    let opened = taken();
    answer(3);
    let closed_once_taken = taken();
    ask(&elicitation("server"));
    let user_only_opened = taken();
    cancel(&fixture.sessions, &child).await;
    let turn_ended = taken();

    assert_eq!(
        [
            approval_opened,
            plan_opened,
            closed_before_taken,
            opened,
            closed_once_taken,
            user_only_opened,
            turn_ended
        ],
        [
            Vec::new(),
            Vec::new(),
            vec![asking(&child, 2)],
            vec![asking(&child, 3)],
            Vec::new(),
            Vec::new(),
            vec![ended(&child)],
        ]
    );
}

// Covers: a question the starter may answer is told to it and marked
// `told_starter`, so clients show it as asking the starter, not the user;
// a starter that prompted a session it did not start is told of no
// question and none is marked, though it still hears of the turn's end; a
// question for the user alone is never marked. A miss marks a question as
// the starter's that the starter never hears of, so it waits unseen, or
// wakes a starter for a question it would be refused on.
// Owner: daemon wake for started sessions.
#[tokio::test]
async fn only_a_starter_that_may_answer_is_told_of_a_question_and_it_is_marked() {
    for started_by_starter in [true, false] {
        let fixture = Fixture::unwatched().await;
        let child = if started_by_starter {
            fixture.session().await
        } else {
            load(&fixture.sessions, &fixture.root, Load::Saved).await
        };
        prompt_from(&fixture.sessions, fixture.inbox(), &child)
            .await
            .expect("the prompt starts a turn");
        let (control, _answers) = mpsc::unbounded_channel();
        for event in [question("pick"), elicitation("server")] {
            child.change_inputs(|inputs| {
                inputs.note(Asker::Turn, &control, &event, SystemTime::now());
            });
        }
        let asked = fixture.inbox().take().notices;
        cancel(&fixture.sessions, &child).await;
        let turn_ended = fixture.inbox().take().notices;

        let expected = if started_by_starter {
            (vec![(0, true), (1, false)], vec![asking(&child, 0)])
        } else {
            (vec![(0, false), (1, false)], Vec::new())
        };
        assert_eq!(
            (told_starter(&child), asked, turn_ended),
            (expected.0, expected.1, vec![ended(&child)]),
            "started by the starter: {started_by_starter}"
        );
    }
}

// Covers: a person prompts a session and the session that started it joins
// that turn: a question the turn asks stays the person's, and the joiner
// still hears the turn's end, once. A miss hides from the person a question
// of the turn they started.
// Owner: daemon wake for started sessions, who a joined turn owes.
#[tokio::test]
async fn a_starter_that_joins_a_persons_turn_holds_none_of_its_questions() {
    let fixture = Fixture::unwatched().await;
    let child = fixture.session().await;
    prompt(&fixture.sessions, &child, /*key*/ None)
        .await
        .expect("the person's prompt starts a turn");
    let registration = fixture.inbox().register(child.address());
    let mut query = steer_query(&child);
    query.from = Some(session_to_wire(fixture.starter.id.clone()));
    query.idempotency_key = Some(registration.key());
    join(&fixture.sessions, query, /*limit*/ None).await;

    let (control, _answers) = mpsc::unbounded_channel();
    child.change_inputs(|inputs| {
        inputs.note(Asker::Turn, &control, &question("pick"), SystemTime::now());
    });
    let holders = listed_holders(&child);
    cancel(&fixture.sessions, &child).await;

    assert_eq!(
        (holders, fixture.inbox().take().notices),
        (vec![(None, true)], vec![ended(&child)])
    );
}

// Covers: a session here reports to a session of a linked machine, which
// joins its turn after it reported: the session owes another report. A miss
// lets the earlier report settle the follow-up, so its starter never hears
// that the session stopped without answering it. It is on disk before the
// message is answered, or a daemon killed then forgets it.
// Owner: daemon steer, a linked starter's follow-up.
#[tokio::test]
async fn a_linked_starters_message_asks_a_reporting_session_for_more() {
    let fixture = Fixture::unwatched().await;
    let peer = wire::DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap();
    let starter = Addressed::There(wire::SessionAddress::new(
        peer.clone(),
        session_to_wire(rho_sdk::SessionId::new()),
    ));
    let report = StarterReport::to(starter.clone());
    let opened = opened_waking(&fixture.sessions, &fixture.root).await;
    let peer_wake = super::PeerWake::new(
        PeerLinks::new(&opened.id, &opened.job, /*inbox*/ None),
        Some(report.clone()),
    );
    let worker = insert(
        &fixture.sessions,
        LoadedSession {
            peer_wake,
            ..opened
        },
    );
    prompt(&fixture.sessions, &worker, /*key*/ None)
        .await
        .expect("the prompt starts a turn");
    report.mark(ReportKind::Done);
    report.replied("merged");
    let limit = SessionLimit {
        peer,
        machine: "there".into(),
        call: "rho/session/steer",
        max_mode: rho_other_agents::permission::PermissionMode::Bypass,
        workspaces: Workspaces::Any,
        sender: Some(starter.clone()),
    };

    let owed_as_it_waits = Arc::new(Mutex::new(None));
    let seen = Arc::clone(&owed_as_it_waits);
    let jobs = Arc::downgrade(&fixture.sessions.jobs);
    fixture.sessions.jobs.on_wait(move |job| {
        *seen.lock().unwrap() = jobs.upgrade().and_then(|jobs| jobs.word_of(job));
    });

    join(&fixture.sessions, steer_query(&worker), Some(&limit)).await;

    let owes = OwedWord {
        starter,
        word: Word::Working,
    };
    assert_eq!(
        (
            fixture.sessions.jobs.word_of(&worker.job),
            owed_as_it_waits.lock().unwrap().clone(),
            report.before_ask()
        ),
        (Some(owes.clone()), Some(owes), 1)
    );
}

// Covers: a question told to the starter is held by it, and is the person's
// again once a turn of the starter, which reports to no session, ends
// without answering it, as `rho/job/list` lists it. A miss leaves a question
// its starter left unanswered showing as the starter's for good, which
// nobody answers when it has no fallback.
// Owner: daemon wake for started sessions.
#[tokio::test]
async fn a_starter_turn_that_ends_gives_its_unanswered_questions_back_to_the_person() {
    let fixture = Fixture::unwatched().await;
    let (child, _answers) = asking_starter(&fixture).await;
    let starter_id = session_to_wire(fixture.starter.id.clone());
    let told = listed_holders(&child);
    prompt(&fixture.sessions, &fixture.starter, /*key*/ None)
        .await
        .expect("the prompt starts a turn");
    // Once the turn took the question's notice, which it then leaves.
    fixture.shown_then_cancelled(1).await;

    assert_eq!(
        (told, listed_holders(&child)),
        (vec![(Some(starter_id), false)], vec![(None, true)])
    );
}

// Covers: a question a session held comes back to the person when the
// holder's turn ends unanswered, and that starts a waiting spell as a
// question that opened theirs does: nothing while the session held it, and
// a push only once the grace period has passed. Which moves start a spell
// is the feed's (`feed_spells_tests.rs`). A miss leaves the
// person unaware of a question that now waits only on them.
// Owner: daemon question holders -> push.
#[tokio::test]
async fn a_held_question_that_comes_back_to_the_person_pushes_after_the_grace() {
    use std::time::Duration;

    use crate::app::push::Push;

    let fixture = Fixture::unwatched().await;
    let push = Arc::new(Push::default());
    let recording = super::super::test_push::recording();
    push.set(Some(Arc::clone(&recording) as _));
    let grace = Duration::from_millis(300);
    let child = fixture.session().await;
    child.link_push(
        Arc::clone(&push),
        Arc::new(super::super::test_push::OneDevice),
        grace,
    );
    prompt_from(&fixture.sessions, fixture.inbox(), &child)
        .await
        .expect("the prompt starts a turn");
    let (control, _answers) = mpsc::unbounded_channel();
    child.change_inputs(|inputs| {
        inputs.note(Asker::Turn, &control, &question("pick"), SystemTime::now());
    });
    // Held by the starter, which may answer it: no spell, so no push.
    let starter_id = session_to_wire(fixture.starter.id.clone());
    assert_eq!(listed_holders(&child), vec![(Some(starter_id), false)]);
    fixture.inbox().take();
    // From here the grace runs on a stopped clock: the push lands at the
    // grace exactly, whatever the machine's load.
    tokio::time::pause();
    let returned_at = tokio::time::Instant::now();
    fixture
        .starter
        .pass_on_held(/*note*/ None, /*starter*/ None);
    assert_eq!(listed_holders(&child), vec![(None, true)]);

    timeout(TEST_BUDGET, recording.notify.notified())
        .await
        .expect("the returned question is pushed");
    // timing-ok: the clock is paused, so this reads the grace the push waited
    assert!(
        returned_at.elapsed() >= grace,
        "pushed before the grace period"
    );
    // How many a spell sends is the feed's (`feed_spells_tests.rs`); this
    // checks the returned question's push is the question's.
    let sent = recording.sent.lock().unwrap().clone();
    let body = sent.first().expect("the push the notice woke for");
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["aps"]["category"], "rho.question");
}

// Covers: a question whose notice still waits in its holder's inbox, which
// no turn of the holder took, stays with the holder as a turn of it ends;
// once a turn took the notice, the question moves on, here to the person.
// A miss passes a question on, up or to the person, before its holder ever
// saw it, as when the holder's turn ends just as the question opens.
// Owner: daemon question holders.
#[tokio::test]
async fn a_holder_keeps_a_question_until_a_turn_of_it_took_its_notice() {
    let fixture = Fixture::unwatched().await;
    let (child, _answers) = asking_starter(&fixture).await;
    let starter_id = session_to_wire(fixture.starter.id.clone());
    fixture
        .starter
        .pass_on_held(/*note*/ None, /*starter*/ None);
    let untaken = listed_holders(&child);
    fixture.inbox().take();
    fixture
        .starter
        .pass_on_held(/*note*/ None, /*starter*/ None);

    assert_eq!(
        (untaken, listed_holders(&child)),
        (vec![(Some(starter_id), false)], vec![(None, true)])
    );
}

// Covers: a question told to the starter is the person's again once the
// starter is deleted. A miss leaves it showing as asking a session that is
// gone.
// Owner: daemon wake for started sessions.
#[tokio::test]
async fn a_deleted_starter_gives_its_unanswered_questions_back_to_the_person() {
    let Some(_home) = super::super::test_sessions::isolated_delete_home() else {
        return;
    };
    let fixture = Fixture::unwatched().await;
    let (child, _answers) = asking_starter(&fixture).await;
    let starter_id = session_to_wire(fixture.starter.id.clone());
    let told = listed_holders(&child);
    let Fixture {
        sessions, starter, ..
    } = fixture;
    let id = session_to_wire(starter.id.clone());
    drop(starter);
    timeout(
        TEST_BUDGET,
        sessions.delete(wire::SessionDeleteParams {
            session: id,
            unless_attached: false,
            work: wire::DeleteWork::Stop,
        }),
    )
    .await
    .expect("the daemon answers the delete")
    .expect("the starter is deleted");

    assert_eq!(
        (told, listed_holders(&child)),
        (vec![(Some(starter_id), false)], vec![(None, true)])
    );
}

// Covers: a notice that arrives while the starter's own turn is under way
// is taken at that turn's boundary, and the daemon starts no turn for it
// after. A miss tells the starter twice, or starts a turn it never needed.
// Owner: daemon wake for started sessions.
#[tokio::test]
async fn a_busy_starter_takes_the_notice_at_its_boundary_and_no_turn_follows() {
    use wire::SessionActivity::{Active, Settled};
    let fixture = Fixture::watched().await;
    let child = fixture.session().await;
    prompt_from(&fixture.sessions, fixture.inbox(), &child)
        .await
        .expect("the prompt starts a turn");

    // The starter's turn starts, and waits for the runtime held here
    // until the notice waits.
    let held = fixture.starter.engine.lock().await;
    let prompted = fixture
        .sessions
        .prompt(prompt_params(&fixture.starter, /*key*/ None));
    tokio::pin!(prompted);
    let starter_running = || {
        fixture
            .sessions
            .jobs
            .get(&fixture.starter.job)
            .is_some_and(|job| job.state.in_progress())
    };
    tokio::select! {
        _ = prompted.as_mut() => panic!("the prompt answers before its turn could begin"),
        () = until(starter_running, "the starter's turn starts") => {}
    }
    cancel(&fixture.sessions, &child).await;
    let waited_for_the_boundary = fixture.inbox().has_notices();
    drop(held);
    timeout(TEST_BUDGET, prompted)
        .await
        .expect("the daemon answers the prompt")
        .expect("the prompt starts a turn");
    fixture.shown_then_cancelled(1).await;

    assert_eq!(
        (
            waited_for_the_boundary,
            seen(&fixture.starter),
            cards(&fixture.starter),
            prompts_shown(&fixture.starter),
            fixture.inbox().outstanding(),
        ),
        (
            true,
            vec![
                Seen::Activity(Settled),
                Seen::Activity(Active),
                Seen::TurnRunning,
                Seen::TurnEnded,
                Seen::Activity(Settled),
            ],
            vec![Some(child.id.to_string())],
            1,
            false,
        )
    );
}

// Covers: a started turn that ends after the starter's delivery turn took
// its notices, and before that turn ended, wakes the starter again once it
// did. A miss leaves a starter that runs several sessions untold of the
// later ones until something else starts a turn.
// Owner: daemon wake for started sessions.
#[tokio::test]
async fn a_turn_that_ends_during_the_delivery_turn_wakes_the_starter_again() {
    let fixture = Fixture::watched().await;
    let (first, second) = (fixture.session().await, fixture.session().await);
    for child in [&first, &second] {
        prompt_from(&fixture.sessions, fixture.inbox(), child)
            .await
            .expect("the prompt starts a turn");
    }

    cancel(&fixture.sessions, &first).await;
    until(
        || cards(&fixture.starter).len() == 1,
        "the starter shows the first notice",
    )
    .await;
    // The delivery turn is past the boundary that took the first notice.
    cancel(&fixture.sessions, &second).await;
    let left_behind = fixture.inbox().has_notices();
    // Not awaited to its end: the next delivery turn may be under way by
    // the time this task looks.
    fixture.starter.cancel_turn();
    fixture.shown_then_cancelled(2).await;

    assert_eq!(
        (
            left_behind,
            cards(&fixture.starter),
            fixture.inbox().outstanding(),
        ),
        (
            true,
            vec![Some(first.id.to_string()), Some(second.id.to_string())],
            false,
        )
    );
}

// Covers: a turn that owes its end to a starter not loaded as it started,
// as one that continues a turn a restart interrupted does when its own
// client attached first, still runs as the starter loads. From that load
// the turn owes the starter in memory, so its end tells the starter once,
// as it ends; a later load tells nothing more once a starter's turn took
// that notice, and tells it again if none did, as when the daemon ended
// first. A miss leaves an idle starter that stays loaded unwoken, tells it
// twice, or loses an end the daemon's end kept from it.
// Owner: daemon wake for started sessions.
#[tokio::test]
async fn a_starter_loaded_while_its_owed_turn_runs_hears_its_end_until_delivered() {
    #[derive(Debug)]
    enum Notice {
        Delivered,
        Undelivered,
    }
    for notice in [Notice::Delivered, Notice::Undelivered] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = Sessions::new(
            Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
            home.path(),
            ScriptedForge::new(),
        );
        let worker = load(&sessions, &root, Load::Saved).await;
        let turn = prompt(&sessions, &worker, /*key*/ None)
            .await
            .expect("the prompt starts a turn");
        let starter = opened_waking(&sessions, &root).await;
        // As `carry_owed` records it while the starter is not loaded.
        sessions
            .jobs
            .owe_starter(&worker.job, &turn, &starter.address());

        let starter = insert(&sessions, starter);
        // As the daemon's `add` does once it added the starter.
        sessions.tell_untold_ends(&starter);
        let told_while_running = inbox(&starter).take().notices;
        cancel(&sessions, &worker).await;
        let mut at_end = inbox(&starter).take();
        let told_at_end = at_end.notices.clone();
        match notice {
            Notice::Delivered => inbox(&starter).commit(&mut at_end),
            Notice::Undelivered => {}
        }
        sessions.tell_untold_ends(&starter);
        let told_at_next_load = inbox(&starter).take().notices;

        let again = match notice {
            Notice::Delivered => Vec::new(),
            Notice::Undelivered => vec![ended(&worker)],
        };
        assert_eq!(
            (told_while_running, told_at_end, told_at_next_load),
            (Vec::new(), vec![ended(&worker)], again),
            "{notice:?}"
        );
    }
}

/// `starter` as it loads again, with links of its own.
async fn loaded_again(fixture: &Fixture) -> LoadedSession {
    let (id, job) = (&fixture.starter.id, &fixture.starter.job);
    let links = PeerLinks::new(id, job, Some(PeerInbox::default()));
    LoadedSession {
        id: id.clone(),
        job: job.clone(),
        peer_wake: PeerWake::new(links, /*report*/ None),
        ..opened_waking(&fixture.sessions, &fixture.root).await
    }
}

// Covers: a session whose turn starts, asks and ends while a switch has its
// starter unloaded tells the starter's next load, which holds the question.
// Kills: a question that goes to the person, and an end nobody is told, as
// the starter is not loaded at that moment.
// Owner: daemon runtime switch (peer_links.rs).
#[tokio::test]
async fn a_starter_a_switch_loads_again_hears_what_came_in_between() {
    let mut fixture = Fixture::unwatched().await;
    let child = fixture.session().await;
    let (id, inbox_before) = (fixture.starter.id.clone(), fixture.inbox().clone());
    let mut again = loaded_again(&fixture).await;
    let sessions = Arc::clone(&fixture.sessions);
    let moving = sessions.moving.begin(&fixture.starter.peer_wake.links);
    sessions.loaded().remove(&id);

    prompt_from(&sessions, &inbox_before, &child)
        .await
        .expect("the prompt starts a turn");
    let (control, _answers) = mpsc::unbounded_channel();
    child.change_inputs(|inputs| {
        inputs.note(Asker::Turn, &control, &question("pick"), SystemTime::now());
    });
    let moved = sessions.moving.take_over(&id, &mut again.peer_wake);
    fixture.starter = insert(&sessions, again);
    drop(moving);
    let asked = fixture.inbox().take().notices;
    let held_by = child.feed.holder_of(InputRequestId(0));
    cancel(&sessions, &child).await;
    let at_end = fixture.inbox().take().notices;

    assert_eq!(
        (moved, asked, held_by, at_end),
        (
            true,
            vec![asking(&child, 0)],
            Some(session_to_wire(id)),
            vec![ended(&child)],
        )
    );
}

// Covers: a starter that a switch could not open again hears, once a client
// opens it, the end of a turn that ran all along.
// Kills: an end told to the load the switch ended.
// Owner: daemon wake for started sessions, across a failed switch.
#[tokio::test]
async fn a_starter_opened_after_a_failed_switch_hears_of_the_turns_it_started() {
    let mut fixture = Fixture::unwatched().await;
    let child = fixture.session().await;
    prompt_from(&fixture.sessions, fixture.inbox(), &child)
        .await
        .expect("the prompt starts a turn");
    let again = loaded_again(&fixture).await;

    fixture.starter = insert(&fixture.sessions, again);
    fixture.sessions.tell_untold_ends(&fixture.starter);
    cancel(&fixture.sessions, &child).await;

    assert_eq!(fixture.inbox().take().notices, vec![ended(&child)]);
}

// Covers: a starter that loads, as a lead does after a restart, is told
// once that a session that reports to it and is not loaded stopped without
// the report it owes, quoting its last answer, and hears nothing of it
// again once that notice was delivered, though it watches a pull request;
// but nothing of one the idle unload took, which waits on its pull request
// alone and may still report, or of one a switch is loading again, which
// goes on owing it. A miss leaves a lead
// waiting on a stopped workstream for good, tells it twice, or tells it a
// session that watches its pull request stopped.
// Owner: daemon wake for started sessions, across a restart.
#[tokio::test]
async fn a_loading_starter_hears_once_of_an_unloaded_session_that_stopped_owing_it() {
    #[derive(Debug)]
    enum Child {
        Unloaded,
        KeptForNews,
        /// A daemon's end unloaded it, with what else it waited for; the
        /// daemon opens it should its pull request have news.
        UnloadedWatching,
        /// A switch to another runtime is loading it again.
        Moving,
    }
    for child in [
        Child::Unloaded,
        Child::KeptForNews,
        Child::UnloadedWatching,
        Child::Moving,
    ] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let forge = ScriptedForge::new();
        let sessions = Sessions::new(
            Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
            home.path(),
            forge.clone(),
        );
        let starter = load(&sessions, &root, Load::Waking).await;
        let session = rho_sdk::SessionId::new();
        let job =
            JobRecord::new_session(JobId::generate(), PathBuf::from("/work"), session.clone());
        let id = job.id.clone();
        sessions.jobs.register(job).unwrap();
        sessions.jobs.owe_word(&id, &starter.address());
        sessions
            .jobs
            .start_turn(&id, TurnRecord::starting(/*key*/ None), CallerContext::ROOT)
            .unwrap();
        let answer = WordChange::Answered {
            answer: "pushed".into(),
        };
        let notice = StarterNotice::Nothing;
        sessions
            .jobs
            .end_turn(
                &id,
                TurnEnd::Completed,
                None,
                notice,
                answer,
                WorkLeft::Nothing,
            )
            .unwrap();
        let links = PeerLinks::new(&session, &id, /*inbox*/ None);
        let _moving = matches!(child, Child::Moving).then(|| sessions.moving.begin(&links));
        match child {
            Child::Unloaded | Child::Moving => {}
            Child::KeptForNews => {
                let opening = OpenWith::of_open(&starter, CallerContext::ROOT);
                sessions
                    .pull_requests
                    .keep_opening_for_tests(&session, opening);
            }
            Child::UnloadedWatching => {
                let opening = SavedOpening::of(&starter);
                sessions.jobs.set_opening(&id, opening);
                let watching = sessions.pull_requests.inbox(&session, root.path());
                watch_for_tests(&forge, &watching).await;
            }
        }

        sessions.tell_untold_ends(&starter);
        let mut first = inbox(&starter).take();
        let told = first.notices.clone();
        inbox(&starter).commit(&mut first);
        sessions.tell_untold_ends(&starter);
        let again = inbox(&starter).take().notices;

        let stopped = PeerNotice {
            session: Addressed::Here(session.clone()),
            from: None,
            name: None,
            event: PeerEvent::Unreported {
                answer: "pushed".into(),
            },
        };
        let expected = match child {
            Child::Unloaded | Child::UnloadedWatching => vec![stopped],
            Child::KeptForNews | Child::Moving => Vec::new(),
        };
        assert_eq!((told, again), (expected, Vec::new()), "{child:?}");
        // It tells the starter itself, once it is loaded.
        assert_eq!(links.owes_word(), matches!(child, Child::Moving));
    }
}

// Covers: a session a prompt reopens, with notices waiting for it, as an
// orchestrator a lead re-prompts after a restart has of its workers, gives
// that prompt the turn: the daemon starts no turn of its own to deliver
// them first, which would refuse the prompt as busy. One the daemon opens
// for itself delivers them at once, the race the hold closes. A miss
// refuses the lead's re-prompt with `SessionBusy` after a restart.
// Owner: daemon session open (the reopening prompt's turn).
#[tokio::test]
async fn a_reopening_prompt_starts_its_turn_before_the_daemons_delivery() {
    for (first, expected) in [
        (FirstTurn::Daemon, Err(Some(ErrorCode::SessionBusy))),
        (FirstTurn::Prompt, Ok(())),
    ] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = Sessions::new(
            Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
            home.path(),
            ScriptedForge::new(),
        );
        let provider = Arc::new(HangUntilCancel);
        let (record, mut opened) = opened_unadded(
            &sessions,
            &root,
            Load::Waking,
            provider,
            /*parent*/ None,
        )
        .await;
        // History, as a session that started a turn elsewhere has, so the
        // daemon's delivery turn continues it and waits on the model until
        // cancelled. Without it that turn fails at once, and a prompt sent
        // once it failed starts its own turn instead of being refused.
        opened
            .engine
            .as_rho_mut()
            .unwrap()
            .append_context(
                "earlier work".into(),
                Message::user_text("earlier work"),
                /*display_key*/ None,
                [],
            )
            .unwrap();
        // A session it started, whose end it has yet to hear, as after a
        // restart.
        let child = JobRecord::new_session(
            JobId::generate(),
            PathBuf::from("/work"),
            rho_sdk::SessionId::new(),
        );
        let child_job = child.id.clone();
        sessions.jobs.register(child).unwrap();
        let turn = TurnRecord::starting(/*key*/ None);
        let turn_id = turn.id.clone();
        sessions
            .jobs
            .start_turn(&child_job, turn, CallerContext::ROOT)
            .unwrap();
        let starter = Addressed::Here(record.subject.session().unwrap().clone());
        sessions.jobs.owe_starter(&child_job, &turn_id, &starter);
        let notice = StarterNotice::Owed;
        sessions
            .jobs
            .end_turn(
                &child_job,
                TurnEnd::Interrupted,
                None,
                notice,
                WordChange::Keep,
                WorkLeft::Nothing,
            )
            .unwrap();

        let session = sessions
            .add(SessionJobRecord::Register(record), opened, first)
            .await
            .unwrap();
        // On this one-thread runtime, the idle watcher the add spawned
        // runs to its first wait here, as on a busy daemon it may before
        // the prompt's turn starts.
        tokio::task::yield_now().await;
        let prompted = prompt(&sessions, &session, /*key*/ None).await.map(|_| ());
        cancel(&sessions, &session).await;

        assert_eq!(prompted, expected, "{first:?}");
    }
}

/// A report as the starter reads it: its kind, text, and why the model
/// stopped there.
type Said = (ReportKind, &'static str, wire::AnswerStop);

/// What happens in a turn of a session, ahead of its end.
#[derive(Clone, Copy)]
enum Does {
    Marks(ReportKind),
    /// The model ends on this message; the turn may go on.
    Replies(&'static str),
    /// A message of the starter joins the turn.
    AskedMore,
}

/// How a turn's answer ends.
fn answers(text: &str, stop: wire::AnswerStop) -> (TurnEnd, Option<wire::TurnOutcome>) {
    let text = text.to_owned();
    let answered = wire::TurnOutcome::Answered { text, stop };
    (TurnEnd::Completed, Some(answered))
}

// Covers: what each turn tells the session that started its session, and
// what it does to the word the session owes it on its job. A turn of a
// session that reports to its starter tells each report it made, in order,
// with the message the model wrote as that report, though the turn went on
// and ended with another, or failed; a report delivers what the session
// owes. An answer without one tells nothing, and leaves it owing with that
// answer for the safety net, unless it reported since it was last prompted.
// A report marked but never written tells nothing. Any end but an answer
// tells as it is, and stops what it owes. A session that does not report
// tells every end and owes no word. A report made, or being written, before
// the starter's message joined the turn does not answer that message: the
// session still owes a report. A miss tells the starter a later
// message as the report, wakes it for progress, never for a failure, or
// warns it of a session that already reported.
// Owner: daemon wake for started sessions (the reporting-turn rule).
#[test]
fn a_turn_tells_its_starter_its_reports_or_any_end_but_a_silent_answer() {
    use wire::AnswerStop::{EndTurn, MaxTokens, Refusal};
    use Does::{AskedMore, Marks, Replies};
    use ReportKind::{Blocked, Done, NeedsDecision};
    let failed = || (TurnEnd::Failed("provider down".into()), None);
    let failure = || {
        Some(PeerTurnEnd::Failed {
            error: "provider down".into(),
        })
    };
    let ended = |end| (end, None);
    let unreported = || WordChange::Answered {
        answer: "merged".into(),
    };
    // Whether the session reports, and owes its starter word; what its turn
    // does and how it ends; then the reports and the end it tells, and what
    // it does to the word.
    type Case = (
        &'static str,
        (bool, bool),
        &'static [Does],
        (TurnEnd, Option<wire::TurnOutcome>),
        (&'static [Said], Option<PeerTurnEnd>, WordChange),
    );
    let (owes, owes_nothing, no_reports) = ((true, true), (true, false), (false, false));
    let cases: Vec<Case> = vec![
        (
            "a report",
            owes,
            &[Marks(Done)],
            answers("merged", EndTurn),
            (&[(Done, "merged", EndTurn)], None, WordChange::Reported),
        ),
        (
            "a report cut off, its text taken before the run said so",
            owes,
            &[Marks(Blocked), Replies("no acc")],
            answers("no acc", MaxTokens),
            (
                &[(Blocked, "no acc", MaxTokens)],
                None,
                WordChange::Reported,
            ),
        ),
        (
            "a report, then the turn went on",
            owes,
            &[Marks(NeedsDecision), Replies("which?")],
            answers("merged", EndTurn),
            (
                &[(NeedsDecision, "which?", EndTurn)],
                None,
                WordChange::Reported,
            ),
        ),
        (
            "two reports in one turn",
            owes,
            &[Marks(NeedsDecision), Replies("which?"), Marks(Done)],
            answers("merged", EndTurn),
            (
                &[
                    (NeedsDecision, "which?", EndTurn),
                    (Done, "merged", EndTurn),
                ],
                None,
                WordChange::Reported,
            ),
        ),
        (
            "a report, then a failure",
            owes,
            &[Marks(Done), Replies("merged")],
            failed(),
            (
                &[(Done, "merged", EndTurn)],
                failure(),
                WordChange::Reported,
            ),
        ),
        (
            "a report, then its starter asked for more",
            owes,
            &[Marks(Done), Replies("merged"), AskedMore],
            answers("on it", EndTurn),
            (
                &[(Done, "merged", EndTurn)],
                None,
                WordChange::Answered {
                    answer: "on it".into(),
                },
            ),
        ),
        (
            "a report being written as its starter asked for more, then another",
            owes,
            &[Marks(Blocked), AskedMore, Replies("no access"), Marks(Done)],
            answers("merged", EndTurn),
            (
                &[(Blocked, "no access", EndTurn), (Done, "merged", EndTurn)],
                None,
                WordChange::Reported,
            ),
        ),
        (
            "a report marked, then marked again once its starter asked for more",
            owes,
            &[Marks(Blocked), AskedMore, Marks(Done)],
            answers("merged", EndTurn),
            (&[(Done, "merged", EndTurn)], None, WordChange::Reported),
        ),
        (
            "a report never written",
            owes,
            &[Marks(Done), Replies(" ")],
            ended(TurnEnd::Cancelled),
            (&[], Some(PeerTurnEnd::Cancelled), WordChange::Told),
        ),
        (
            "a report, then one left blank",
            owes,
            &[Marks(NeedsDecision), Replies("which?"), Marks(Done)],
            answers(" ", EndTurn),
            (
                &[(NeedsDecision, "which?", EndTurn), (Done, " ", EndTurn)],
                None,
                WordChange::Reported,
            ),
        ),
        (
            "an answer without one",
            owes,
            &[Replies("merging")],
            answers("merged", EndTurn),
            (&[], None, unreported()),
        ),
        (
            "an answer a content filter stopped",
            owes,
            &[],
            answers("par", Refusal),
            (
                &[],
                Some(PeerTurnEnd::Answered {
                    answer: "par".into(),
                    stop: Refusal,
                    report: None,
                }),
                WordChange::Told,
            ),
        ),
        (
            "an answer after it reported",
            owes_nothing,
            &[],
            answers("merged", EndTurn),
            (&[], None, WordChange::Keep),
        ),
        (
            "a failure",
            owes,
            &[],
            failed(),
            (&[], failure(), WordChange::Told),
        ),
        (
            "a daemon's end",
            owes,
            &[],
            ended(TurnEnd::Interrupted),
            (&[], Some(PeerTurnEnd::Interrupted), WordChange::Told),
        ),
        (
            "a session that does not report",
            no_reports,
            &[],
            answers("merged", EndTurn),
            (
                &[],
                Some(PeerTurnEnd::Answered {
                    answer: "merged".into(),
                    stop: EndTurn,
                    report: None,
                }),
                WordChange::Keep,
            ),
        ),
    ];

    for (name, (reporting, owing), does, (end, outcome), expected) in cases {
        let starter_id = Addressed::Here(rho_sdk::SessionId::new());
        let report = reporting.then(|| StarterReport::to(starter_id.clone()));
        let wake = super::PeerWake::new(
            PeerLinks::new(
                &rho_sdk::SessionId::new(),
                &JobId::generate(),
                /*inbox*/ None,
            ),
            report.clone(),
        );
        let word = owing.then(|| OwedWord {
            starter: starter_id.clone(),
            word: Word::Working,
        });
        // Left by a turn that ended without its text, which no later turn's
        // answer is.
        if let Some(report) = &report {
            report.mark(Blocked);
            wake.ended(&TurnEnd::Cancelled, /*outcome*/ None, word.as_ref());
        }
        for does in does {
            match (&report, does) {
                (Some(report), Marks(kind)) => report.mark(*kind),
                (Some(report), Replies(text)) => report.replied(text),
                (Some(report), AskedMore) => report.asked_more(),
                (None, _) => {}
            }
        }

        let told = wake.ended(&end, outcome.as_ref(), word.as_ref());

        let said: Vec<_> = told
            .reports
            .iter()
            .map(|report| (report.kind, report.text.as_str(), report.stop))
            .collect();
        assert_eq!((&said[..], told.end, told.word), expected, "{name}");
    }
}
