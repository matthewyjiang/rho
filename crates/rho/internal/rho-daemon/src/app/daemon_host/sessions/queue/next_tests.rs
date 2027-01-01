use std::sync::Mutex;

use pretty_assertions::assert_eq;
use rho_protocol::{
    self as wire, CommandKind, CompactionStatus, CompactionTrigger, ContentBlock, QueueRemoval,
    SessionCancelParams, SessionCancelQuery, SessionEvent, TurnId, TurnOutcome,
};
use rho_sdk::{
    model::{ContentBlock as ModelBlock, ModelIdentity, ModelResponse},
    provider::{ScriptedProvider, ScriptedTurn},
    CancellationToken,
};
use tempfile::TempDir;

use super::{
    super::{
        tests::{message, texts},
        Asker, CutOff,
    },
    *,
};
use crate::app::daemon_host::{
    jobs::{
        JobId, JobRecord, JobRegistry, JobStore, StarterNotice, TurnEnd, TurnRecord, WordChange,
        WorkLeft,
    },
    sessions::{
        start::StartedTurn,
        test_sessions::{load, load_on, prompts_shown, shown, until, Load},
        turn::{DaemonView, PromptStart},
    },
    wire::session_to_wire,
};
use rho_pull_requests::ScriptedForge;
use rho_sessions::app::{peer_sessions::PeerEvent, triggers::By};
use rho_sessions::{caller_context::CallerContext, session::SessionPersistence};

/// A session loaded in its own daemon, whose turns are answered.
pub(in super::super) async fn answered(
    root: &TempDir,
    home: &TempDir,
) -> (Arc<Sessions>, Arc<LoadedSession>) {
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
    let stopped = sessions.cancel(SessionCancelParams { session }.into());
    stopped.await.unwrap();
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

// Covers: a prompt that waits for a slot is accepted before the disk has its
// turn's record, which says whom to tell of the end. A daemon killed right then
// keeps the message, and its sender never hears of it.
// Owner: daemon session turn.
#[tokio::test]
async fn a_prompt_is_accepted_once_its_turns_record_is_saved() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (sessions, session) = answered(&root, &home).await;
    let sent = message("sent", Owner::Person);
    let Entered::Started(started) = take(&sessions, &session, &sent) else {
        panic!("an idle session starts the turn");
    };
    let answer = started.start.subscribe();
    let mut view = view_of(&session, started, sent);
    let waited = Arc::new(Mutex::new(Vec::new()));
    let (seen, read) = (Arc::clone(&waited), answer.clone());
    let told = move |_: &JobId| seen.lock().unwrap().push(read.borrow().clone());
    sessions.jobs.on_wait(told);

    assert!(view.accept().is_ok());

    assert_eq!(*waited.lock().unwrap(), [PromptStart::Pending]);
    assert_eq!(*answer.borrow(), PromptStart::Began);
    view.end(Some(TurnOutcome::Cancelled), TurnEnd::Cancelled);
}

// Covers: a request hears that its turn ended before it began while the disk
// still says its sender is owed that end. A daemon killed right then has the
// next one tell the sender again.
// Owner: daemon session turn.
#[tokio::test]
async fn a_prompt_is_refused_once_its_turns_end_is_saved() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (sessions, session) = answered(&root, &home).await;
    let sent = message("sent", Owner::Person);
    let Entered::Started(started) = take(&sessions, &session, &sent) else {
        panic!("an idle session starts the turn");
    };
    let answer = started.start.subscribe();
    let view = view_of(&session, started, sent);
    let waited = Arc::new(Mutex::new(Vec::new()));
    let (seen, read) = (Arc::clone(&waited), answer.clone());
    let told = move |_: &JobId| seen.lock().unwrap().push(read.borrow().clone());
    sessions.jobs.on_wait(told);

    view.end(Some(TurnOutcome::Cancelled), TurnEnd::Cancelled);

    assert_eq!(*waited.lock().unwrap(), [PromptStart::Pending]);
    assert_eq!(*answer.borrow(), PromptStart::Ended(TurnOutcome::Cancelled));
}

// Covers: a message is still in the queue as the daemon waits for the disk to
// say that its turn started, before it is saved, and that it began, also
// before a workflow launches. Launched before, a daemon killed right then
// launches it again when it is sent again.
// Owner: daemon session queue.
#[tokio::test]
async fn a_message_leaves_the_queue_once_its_turns_begin_is_saved() {
    let begins: [fn(&mut DaemonView); 2] = [DaemonView::began, |view| view.runs_from_now()];
    for begin in begins {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let (sessions, session) = answered(&root, &home).await;
        let sent = message("sent", Owner::Person);
        let turn = sent.turn.clone();
        let Entered::Started(started) = take(&sessions, &session, &sent) else {
            panic!("an idle session starts the turn");
        };
        let mut view = view_of(&session, started, sent);
        assert!(view.accept().is_ok());
        let waited_with_it = Arc::new(Mutex::new(Vec::new()));
        let (seen, queue, waits_for) = (
            Arc::clone(&waited_with_it),
            Arc::clone(&session.queue),
            turn.clone(),
        );
        let told = move |_: &JobId| seen.lock().unwrap().push(queue.holds(&waits_for));
        sessions.jobs.on_wait(told);

        assert!(view.may_save_prompt());
        begin(&mut view);

        assert_eq!(*waited_with_it.lock().unwrap(), [true, true]);
        assert!(!session.queue.holds(&turn));
        view.end(Some(TurnOutcome::Cancelled), TurnEnd::Cancelled);
    }
}

// Covers: while a change of the queue is on its way to disk, what the job list
// and the daemon's status read of the session answers. Under the change's
// lock, a slow disk would stop both.
// Owner: daemon session queue.
#[tokio::test]
async fn a_queue_being_saved_keeps_no_list_waiting() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (_sessions, session) = answered(&root, &home).await;
    let read = session.change_queue(|queue| {
        queue.edit(|_| (session.feed.live().inputs, session.queue.runs_on()))
    });
    assert_eq!(read, (Vec::new(), false));
}

// Covers: a message whose turn was stopped before it began, and that ran
// under another, reads as started to a client that knew it by either turn,
// also once later turns ran and in a daemon that did not load the session;
// a turn nothing waited as does not.
// Kills: "not found" for a message that ran, which its client then sends a
// second time.
// Owner: daemon session queue.
#[tokio::test]
async fn a_message_that_ran_reads_as_started_under_each_of_its_turns() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (sessions, session) = answered(&root, &home).await;
    let stopped = message("stopped", Owner::Person);
    let first = stopped.turn.clone();
    let Entered::Started(started) = take(&sessions, &session, &stopped) else {
        panic!("an idle session starts the turn");
    };
    let mut view = view_of(&session, started, stopped);
    assert!(view.accept().is_ok());
    stop(&sessions, &session).await;
    // Runs first, and the stopped one after it.
    take(&sessions, &session, &message("next", Owner::Person));
    view.end(Some(TurnOutcome::Cancelled), TurnEnd::Cancelled);
    let waiting = session.queue.listed().messages;
    let put_back = waiting.iter().find(|waits| waits.text == "stopped");
    let second = put_back.unwrap().turn.clone();
    assert_ne!(first, second);
    until(
        || prompts_shown(&session) == 2 && !session.queue.holds_any(),
        "both messages run",
    )
    .await;
    until(|| session.turn().active.is_none(), "the last turn to end").await;
    // One that waited only for a slot, as its turn's message.
    let later = message("later", Owner::Person);
    let Entered::Started(started) = take(&sessions, &session, &later) else {
        panic!("an idle session starts the turn");
    };
    let third = later.turn.clone();
    let mut view = view_of(&session, started, later);
    assert!(view.accept().is_ok());
    view.runs_from_now();

    let next_daemon = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let id = session_to_wire(session.id.clone());
    for daemon in [&sessions, &next_daemon] {
        let mut removals = Vec::new();
        for turn in [&first, &second, &third, &TurnId::new("no")] {
            let removed = daemon.remove_queued(&id, turn, &Asker::Person).await;
            removals.push(removed.unwrap().outcome);
        }
        assert_eq!(
            removals,
            [
                QueueRemoval::Started,
                QueueRemoval::Started,
                QueueRemoval::Started,
                QueueRemoval::NotFound,
            ]
        );
    }
}

// Covers: a person who sends a message again that waits in a held queue, as
// when no answer came to it, sets the queue going with it first; an agent
// that does so with its own does not.
// Kills: answering that it waits while nothing ever runs it.
// Owner: daemon session queue.
#[tokio::test]
async fn a_held_message_sent_again_runs_first() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (sessions, session) = answered(&root, &home).await;
    let agents = message("agent's", Owner::Agent);
    let again = message("again", Owner::Person);
    for waits in [&agents, &message("waits", Owner::Person), &again] {
        session.queue.add(waits).unwrap();
    }
    session.hold_queue();
    let send_again = |message| {
        let entered = take(&sessions, &session, message);
        let answered = matches!(
            entered,
            Entered::Queued {
                sent_again: true,
                ..
            }
        );
        let state = session.queue.lock();
        (answered, texts(&state.messages), state.hold.is_some())
    };

    let listed = |texts: [&str; 3]| texts.map(str::to_owned).to_vec();
    assert_eq!(
        [send_again(&agents), send_again(&again)],
        [
            (true, listed(["agent's", "waits", "again"]), true),
            (true, listed(["again", "agent's", "waits"]), false),
        ]
    );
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

// Covers: a stop after a switch cut the turn short, before the turn goes on,
// ends it for good, whether the session has reopened or is still closed.
// Kills: a turn that goes on on the new runtime though the person stopped it.
// Owner: daemon runtime switch (restart_resume.rs).
#[tokio::test]
async fn a_turn_a_switch_cut_short_does_not_go_on_once_stopped() {
    let mut went_on = Vec::new();
    for (stopped, loaded) in [(false, true), (true, true), (true, false)] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let (sessions, _) = answered(&root, &home).await;
        let session = load(&sessions, &root, Load::Waking).await;
        let cut = message("cut", Owner::Person);
        let Entered::Started(started) = take(&sessions, &session, &cut) else {
            panic!("an idle session starts the turn");
        };
        let mut view = view_of(&session, started, cut);
        assert!(view.accept().is_ok());
        view.end(/*outcome*/ None, TurnEnd::Interrupted);
        sessions.restart_resumes.cut_by_switch(&session.id);

        if stopped && loaded {
            stop(&sessions, &session).await;
        } else if stopped {
            sessions.stop_closed(&session.id);
        }
        sessions.go_on_interrupted(&session);

        went_on.push((
            session.turn().active.is_some(),
            sessions.restart_resumes.waits(&session.id),
        ));
    }
    assert_eq!(went_on, [(true, false), (false, false), (false, false)]);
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
        session.queue.add(&waits).unwrap();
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

// Covers: an agent cannot bypass a person's Stop, even over a planned restart.
// Owner: daemon session queue.
#[tokio::test]
async fn a_prompt_waits_with_a_persons_held_message_across_restart() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (sessions, target) = answered(&root, &home).await;
    let sender = load(&sessions, &root, Load::Waking).await;
    let inbox = sender.peer_wake.links.inbox().unwrap();
    let held = message("later", Owner::Person);
    target.queue.add(&held).unwrap();
    stop(&sessions, &target).await;
    let mut sent = message("follow-up", Owner::Session(sender.address()));
    Arc::get_mut(&mut sent).unwrap().owed = true;
    target.queue_message(&sent).unwrap();
    assert!(!inbox.expecting());
    let notice = inbox.take();
    assert_eq!(notice.notices.len(), 1);
    assert!(notice
        .prompt()
        .contains("until the person writes there again"));
    sessions.queues.leave_running();
    let after = super::super::Queues::open(
        &home.path().join("daemon"),
        &sessions.jobs,
        std::sync::Weak::new(),
    );
    let queue = after.of(&target.id, SessionPersistence::Saved);
    assert!(queue.next().is_none());
    assert_eq!(queue.listed().messages, vec![held.listed(), sent.listed()]);
}

// Covers: only a sender owed a result hears that its message waits, and
// the notice says why when the queue could not run.
// Owner: daemon session queue.
#[tokio::test]
async fn a_sender_hears_why_its_message_is_held() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (sessions, target) = answered(&root, &home).await;
    let sender = load(&sessions, &root, Load::Waking).await;
    let inbox = sender.peer_wake.links.inbox().unwrap();
    let sent = |text| message(text, Owner::Session(sender.address()));
    target.queue.add(&sent("quiet")).unwrap();
    stop(&sessions, &target).await;
    assert!(!inbox.has_notices());

    let mut waits = sent("tell me");
    Arc::get_mut(&mut waits).unwrap().owed = true;
    target.queue_message(&waits).unwrap();
    assert!(target.queue.runs_on());
    assert!(!inbox.has_notices());
    assert!(inbox.expecting(), "the sender waits before a turn starts");
    stop(&sessions, &target).await;
    assert!(!inbox.expecting(), "a held message cannot wake its sender");
    let batch = inbox.take();
    assert_eq!(batch.notices.len(), 1);
    assert_eq!(batch.notices[0].session, target.address());
    assert!(batch
        .prompt()
        .contains("until the person writes there again"));

    stop(&sessions, &target).await;
    assert!(!inbox.has_notices(), "a second stop owes no second notice");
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
    queue.add(&cut_off).unwrap();
    queue.lock().cut_off = Some(cut_off.key.clone());
    assert_eq!(sessions.queues.cut_off(&id), Some(CutOff::RunsOn));

    let heard = || {
        let inbox = sender.peer_wake.links.inbox().unwrap();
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

// Covers: a stop that names the turn a person saw running, and comes once
// that turn completed, leaves the message that runs next alone, and what
// waits behind it running on; one that names the turn under way stops it.
// Kills: a stop pressed as a turn ends stopping what was sent after it.
// Owner: daemon session queue.
#[tokio::test]
async fn a_stop_for_an_ended_turn_spares_the_next_message() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (sessions, session) = answered(&root, &home).await;
    let start = |text: &str| {
        let sent = message(text, Owner::Person);
        let Entered::Started(started) = take(&sessions, &session, &sent) else {
            panic!("an idle session starts the turn");
        };
        let turn = started.id.clone();
        (turn, view_of(&session, started, sent))
    };
    let stop = async |turn: &TurnId| {
        let params = SessionCancelParams {
            session: session_to_wire(session.id.clone()),
        };
        let query = SessionCancelQuery::of_turn(params, turn.clone());
        sessions.cancel(query).await.unwrap();
        let cancelled = session.turn().cancel.is_cancelled();
        (cancelled, session.queue.lock().hold.is_some())
    };
    let (ended, view) = start("ended");
    view.end(/*outcome*/ None, TurnEnd::Completed);
    let (next, _view) = start("next");
    let waits = take(&sessions, &session, &message("waits", Owner::Person));
    assert!(matches!(waits, Entered::Queued { .. }));

    assert_eq!(
        [stop(&ended).await, stop(&next).await],
        [(false, false), (true, true)]
    );
}

// Covers: a command that waited runs as the command, not as a prompt to the
// model, by itself after what came before it, and first in a held queue
// its person set going.
// Kills: a queue that hands its messages to the model past the commands.
// Owner: daemon session queue.
#[tokio::test]
async fn a_command_that_waited_runs_as_a_command() {
    for held in [false, true] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let (sessions, session) = answered(&root, &home).await;
        let command = message("/compact", Owner::Person);
        for waits in [&message("hello", Owner::Person), &command] {
            session.queue.add(waits).unwrap();
        }
        if held {
            session.hold_queue();
            // Sent again, it goes first.
            take(&sessions, &session, &command);
        }
        sessions.run_queue(&session).await;

        let started = || {
            let mut events = session.feed.buffered_for_tests().into_iter();
            events.find_map(|event| match event {
                SessionEvent::Compaction {
                    status: CompactionStatus::Started { trigger },
                    ..
                } => trigger,
                _ => None,
            })
        };
        until(|| started().is_some(), "the command to run").await;
        assert_eq!(started(), Some(CompactionTrigger::Command), "held: {held}");
    }
}

// Covers: while a turn is under way, or the queue is about to start one, a
// command the session lists is refused as busy and leaves nothing behind,
// though its client asked to keep it; a message that only looks like one,
// or mentions a skill, waits.
// Kills: a command that runs long after its person sent it.
// Owner: daemon session queue.
#[tokio::test]
async fn a_listed_command_never_waits() {
    let command = |name: &str, kind| wire::SessionCommand {
        name: name.into(),
        kind,
        description: String::new(),
        input_hint: None,
        audience: wire::CommandAudience::Everyone,
    };
    for turn_runs in [true, false] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let (sessions, session) = answered(&root, &home).await;
        session.feed.update_commands(vec![
            command("compact", CommandKind::Slash),
            command("prompt:review", CommandKind::Slash),
            command("pdf", CommandKind::Skill),
        ]);
        let before = message("before", Owner::Person);
        if turn_runs {
            take(&sessions, &session, &before);
        } else {
            session.queue.add(&before).unwrap();
        }
        let waits = |text: &str| {
            let mut turn = session.enter().unwrap();
            let sent = message(text, Owner::Person);
            let taken = sessions.take_prompt(&session, &mut turn, &sent, /*limit*/ None);
            let busy = |error: RpcError| error.error_code() == Some(ErrorCode::SessionBusy);
            (
                taken.map(drop).map_err(busy),
                session.queue.waits_with(&sent.key).is_some(),
            )
        };

        for text in [
            "/compact",
            "/COMPACT keep the plan",
            "/prompt:review it\nall",
        ] {
            assert_eq!(waits(text), (Err(true), false), "{text:?}, {turn_runs}");
        }
        for text in ["/compacted", "see /compact", "/pdf", "$pdf"] {
            assert_eq!(waits(text), (Ok(()), true), "{text:?}, {turn_runs}");
        }
    }
}

// Covers: a message from the shell of a session a trigger's run reached
// brings that along when its turn starts, though a person wrote to both
// sessions while it waited.
// Kills: a trigger's run adding triggers by way of a message that waits.
// Owner: daemon session queue.
#[tokio::test]
async fn a_message_that_waited_still_goes_back_to_a_triggers_run() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (sessions, session) = answered(&root, &home).await;
    let person = message("person's", Owner::Person);
    session.queue.add(&person).unwrap();
    let from = wire::SessionId::new(uuid::Uuid::new_v4().to_string());
    sessions.triggers.reads_triggered(&from);
    let id = session_to_wire(session.id.clone());
    let shell = [("RHO_SESSION_ID".to_owned(), from.as_str().to_owned())];
    let query = wire::SessionPromptQuery::from(wire::SessionPromptParams {
        session: id.clone(),
        content: vec![ContentBlock::Text {
            text: "shell's".into(),
        }],
        timeout_ms: None,
        environment: shell.into_iter().collect(),
        grant: None,
        idempotency_key: None,
        author: wire::PromptAuthor::Person,
    });

    let answer = sessions.prompt(query.queued()).await.unwrap();
    sessions.triggers.spoke(By::Person, &from);
    until(|| shown(&session).len() == 2, "both to run").await;

    assert_eq!(
        (
            answer.queued,
            shown(&session),
            sessions.triggers.is_triggered(&id)
        ),
        (true, vec!["person's".into(), "shell's".into()], true)
    );
}
