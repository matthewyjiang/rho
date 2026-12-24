use pretty_assertions::assert_eq;
use rho_protocol::{ContentBlock, SessionCancelParams, SessionEvent, TurnOutcome};
use rho_sdk::{
    model::{ContentBlock as ModelBlock, ModelIdentity, ModelResponse},
    provider::{ScriptedProvider, ScriptedTurn},
    CancellationToken,
};
use tempfile::TempDir;

use super::{
    super::{tests::message, CutOff, Place},
    *,
};
use crate::app::{
    daemon_host::{
        jobs::{
            JobId, JobRecord, JobRegistry, JobStore, StarterNotice, TurnEnd, TurnRecord,
            WordChange, WorkLeft,
        },
        sessions::{
            start::StartedTurn,
            test_sessions::{load, load_on, prompts_shown, until, Load},
            turn::{DaemonView, PromptStart},
        },
        wire::session_to_wire,
    },
    peer_sessions::PeerEvent,
    pull_requests::ScriptedForge,
};
use crate::{caller_context::CallerContext, session::SessionPersistence};

/// A session loaded in its own daemon, whose turns are answered.
async fn answered(root: &TempDir, home: &TempDir) -> (Arc<Sessions>, Arc<LoadedSession>) {
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let hello = || {
        let hello = vec![ModelBlock::Text("hello".into())];
        ScriptedTurn::completed(ModelResponse::Assistant(hello))
    };
    let model = ModelIdentity::new("test", "test", "model");
    let provider = ScriptedProvider::new(model, [hello(), hello()]);
    let session = load_on(&sessions, root, Load::Saved, Arc::new(provider)).await;
    (sessions, session)
}

fn take(sessions: &Sessions, session: &LoadedSession, message: &Arc<Message>) -> Entered {
    let mut turn = session.enter().unwrap();
    sessions
        .take_prompt(session, &mut turn, message, /*limit*/ None)
        .unwrap()
}

/// The view of `started`'s turn, which only the test drives.
fn view_of(
    session: &Arc<LoadedSession>,
    started: StartedTurn,
    message: Arc<Message>,
) -> DaemonView {
    let mut view = DaemonView::new(
        Arc::clone(session),
        started.id,
        started.start,
        started.message,
        CancellationToken::new(),
    );
    view.runs(message);
    view
}

async fn stop(sessions: &Sessions, session: &LoadedSession) {
    let session = session_to_wire(session.id.clone());
    let stopped = sessions.cancel(SessionCancelParams { session });
    stopped.await.unwrap();
}

/// The prompts clients of `session` were shown, in order.
fn shown(session: &LoadedSession) -> Vec<String> {
    let events = session.feed.buffered_for_tests().into_iter();
    events
        .filter_map(|event| match event {
            SessionEvent::UserMessage { content, .. } => content.into_iter().next(),
            _ => None,
        })
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text),
            _ => None,
        })
        .collect()
}

// Covers: a message whose turn was accepted, as while it waits for a slot,
// and stopped before it began waits again; one a person sends after the stop,
// before that turn ended, runs first and sets the rest going, so the stopped
// one runs after it, once.
// Kills: holding what was sent after the stop as the stopped turn ends, and
// taking the message put back for one that ran.
// Owner: daemon session queue.
#[tokio::test]
async fn a_message_sent_after_a_stop_runs_before_the_stopped_one() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (sessions, session) = answered(&root, &home).await;
    let stopped = message("stopped", Owner::Person);
    let Entered::Started(started) = take(&sessions, &session, &stopped) else {
        panic!("an idle session starts the turn");
    };
    let mut view = view_of(&session, started, stopped);
    assert!(view.accept().is_ok());

    stop(&sessions, &session).await;
    let sent_after = message("sent after", Owner::Person);
    let entered = take(&sessions, &session, &sent_after);
    assert!(matches!(entered, Entered::Queued { .. }));
    view.end(Some(TurnOutcome::Cancelled), TurnEnd::Cancelled);

    until(
        || prompts_shown(&session) == 2 && !session.queue.holds_any(),
        "both messages run",
    )
    .await;
    assert_eq!(shown(&session), ["sent after", "stopped"]);
}

// Covers: a stop that comes before the turn accepts its message, as while it
// prepares a handoff, refuses it: its request hears the turn's end, and
// nothing of it waits or runs.
// Kills: a message that joins the queue after the stop held it, and runs.
// Owner: daemon session queue.
#[tokio::test]
async fn a_turn_stopped_before_it_accepts_leaves_no_message() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (sessions, session) = answered(&root, &home).await;
    let stopped = message("stopped", Owner::Person);
    let Entered::Started(started) = take(&sessions, &session, &stopped) else {
        panic!("an idle session starts the turn");
    };
    let mut start = started.start.subscribe();
    let mut view = view_of(&session, started, stopped);

    stop(&sessions, &session).await;
    let accepted = view.accept().is_ok();
    view.end(Some(TurnOutcome::Cancelled), TurnEnd::Cancelled);

    let told = start.borrow_and_update().clone();
    assert_eq!(
        (accepted, session.queue.holds_any(), told),
        (false, false, PromptStart::Ended(TurnOutcome::Cancelled))
    );
}

// Covers: a prompt goes behind the messages that are about to run, but not
// behind those that wait for the turn a restart interrupted, which waits for
// its client: it takes that turn's place, and they keep no upgrade waiting.
// Owner: daemon session queue.
#[tokio::test]
async fn a_prompt_does_not_wait_for_an_interrupted_turn() {
    for interrupted in [false, true] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let (sessions, session) = answered(&root, &home).await;
        let waits = message("waits", Owner::Person);
        session.queue.add(&waits, Place::Last).unwrap();
        if interrupted {
            sessions.resume_after_restart(vec![session.id.clone()]);
        }

        let blockers = sessions.upgrade_blockers();
        let entered = take(&sessions, &session, &message("now", Owner::Person));

        assert_eq!(
            (blockers, matches!(entered, Entered::Started(_))),
            (usize::from(!interrupted), interrupted),
        );
    }
}

// Covers: a session whose call sent a message that was to run on after a
// restart hears nothing of the turn the restart cut off, until a stop, or a
// session that does not open, holds the message: then it hears that once.
// Owner: daemon session queue, across a restart.
#[tokio::test]
async fn a_sender_hears_that_its_message_does_not_run_on() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let sender = load(&sessions, &root, Load::Waking).await;
    let id = SessionId::new();
    let job = JobRecord::new_session(JobId::generate(), root.path().into(), id.clone());
    let job_id = job.id.clone();
    sessions.jobs.register(job).unwrap();
    let cut_off = message("cut off", Owner::Session(sender.address()));
    let turn = TurnRecord::of_prompt(cut_off.turn.clone(), cut_off.key.clone());
    let jobs = &sessions.jobs;
    jobs.start_turn(&job_id, turn, CallerContext::ROOT).unwrap();
    jobs.owe_starter(&job_id, &cut_off.turn, &sender.address());
    jobs.end_turn(
        &job_id,
        TurnEnd::Interrupted,
        /*outcome*/ None,
        StarterNotice::Owed,
        WordChange::Keep,
        WorkLeft::Nothing,
    )
    .unwrap();
    let queue = sessions.queues.of(&id, SessionPersistence::Saved);
    queue.add(&cut_off, Place::Last).unwrap();
    queue.lock().cut_off = Some(cut_off.key.clone());
    assert_eq!(sessions.queues.cut_off(&id), Some(CutOff::RunsOn));

    let heard = || {
        let inbox = sender.peer_wake.inbox().unwrap();
        let mut taken = inbox.take();
        let heard: Vec<_> = taken
            .notices
            .iter()
            .map(|told| told.event.clone())
            .collect();
        inbox.commit(&mut taken);
        heard
    };
    sessions.tell_untold_ends(&sender);
    let before = heard();
    for _ in 0..2 {
        sessions.hold_queue_of(&id, /*problem*/ None);
    }

    assert_eq!((before, heard()), (vec![], vec![PeerEvent::Held]));
}
