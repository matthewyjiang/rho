use pretty_assertions::assert_eq;
use rho_protocol::{ContentBlock, DaemonId, PromptAuthor, SessionAddress};
use tempfile::TempDir;

use super::*;
use crate::app::daemon_host::{
    jobs::JobStore,
    sessions::test_sessions::{until, TEST_BUDGET},
};
use rho_daemon_link::daemon::Ending;
use rho_pull_requests::ScriptedForge;
use rho_sessions::{
    app::{
        session_address::{here, Addressed},
        unix_ms,
    },
    caller_context::CallerContext,
};

/// A message of `text` that `owner` asked to keep.
pub(in crate::app::daemon_host::sessions) fn message(text: &str, owner: Owner) -> Arc<Message> {
    Arc::new(Message {
        turn: TurnId::new(uuid::Uuid::new_v4().to_string()),
        earlier: Vec::new(),
        key: KeyDigest::random(),
        content: vec![ContentBlock::Text { text: text.into() }],
        author: PromptAuthor::Person,
        owner,
        shell_of: None,
        triggered: false,
        written_by: None,
        grant: CallerContext::ROOT,
        timeout_ms: None,
        answers: false,
        unattended: false,
        kept: true,
        steers: false,
        about: None,
        owed: false,
        sent_ms: unix_ms(),
        brought: None,
        claim: None,
    })
}

pub(super) fn texts(messages: &[Arc<Message>]) -> Vec<String> {
    messages
        .iter()
        .map(|message| message.listed().text)
        .collect()
}

/// A linked machine's daemon.
fn daemon(machine: char) -> DaemonId {
    DaemonId::new(SESSION.replace('1', &machine.to_string())).unwrap()
}

fn there(machine: char) -> Owner {
    Owner::Session(Addressed::There(SessionAddress::new(
        daemon(machine),
        rho_protocol::SessionId::new("s"),
    )))
}

pub(super) fn queues(home: &TempDir) -> Queues {
    let jobs = JobRegistry::open(JobStore::open(home.path()).unwrap());
    Queues::open(home.path(), &jobs, Weak::new())
}

const SESSION: &str = "123e4567-e89b-12d3-a456-426614174000";

pub(super) fn queue(queues: &Queues) -> Arc<Queue> {
    let id = SessionId::from_string(SESSION).unwrap();
    queues.of(&id, SessionPersistence::Saved)
}

// Covers: agents resume an agent-only queue in send order. Only a person
// can release a person's held message and put the new instruction first.
// Owner: the queue's rules.
#[test]
fn who_sets_a_held_queue_going() {
    let mine = || Owner::Session(here("mine"));
    let cases = [
        (vec![mine(), Owner::Person], Owner::Person, Some("new")),
        (vec![mine()], mine(), Some("old")),
        (vec![mine(), Owner::Person], mine(), None),
        (vec![Owner::Person], Owner::Agent, None),
        (vec![mine()], Owner::Session(here("other")), Some("old")),
        (vec![Owner::Agent], Owner::Agent, Some("old")),
        (vec![Owner::Agent], mine(), Some("old")),
    ];
    for (held, sender, first) in cases {
        let queue = Queue::detached();
        for owner in &held {
            queue.add(&message("old", owner.clone())).unwrap();
        }
        queue.hold(/*problem*/ None);
        queue.add(&message("new", sender.clone())).unwrap();
        let next = queue.next().map(|message| message.listed().text);
        assert_eq!(next.as_deref(), first, "{held:?} for {sender:?}");
    }
}

// Covers: only a person's client, and the session or machine that sent a
// message, reads or removes it.
// Owner: the queue's rules.
#[test]
fn who_reaches_a_message() {
    let session = |id: &str| Asker::Session(SessionId::from_string(id).unwrap());
    let machine = |name| Asker::Machine(daemon(name));
    let cases = [
        (Asker::Person, there('a'), true),
        (session("mine"), Owner::Session(here("mine")), true),
        (session("mine"), Owner::Session(here("other")), false),
        (session("mine"), Owner::Person, false),
        (machine('a'), there('a'), true),
        (machine('a'), Owner::Machine(daemon('a')), true),
        (machine('a'), there('b'), false),
        (machine('a'), Owner::Person, false),
        (Asker::Agent, Owner::Agent, false),
    ];
    for (asker, owner, reaches) in cases {
        let queue = Queue::detached();
        let message = message("text", owner);
        queue.add(&message).unwrap();
        assert_eq!(
            (
                queue.read(&message.turn, &asker).is_some(),
                queue.remove(&message.turn, &asker).unwrap(),
            ),
            (reaches, reaches.then_some(QueueRemoval::Removed)),
            "{asker:?} and {:?}",
            message.owner
        );
    }
}

// Covers: a daemon that ends right after any change finds what waits after
// it, runs it by itself only when the last one said so, and only once, and
// drops what the session's rows hold already.
// Owner: the queue's store.
#[test]
fn each_change_outlives_the_daemon() {
    use rho_protocol::{AboutAuthor, MessageId, PromptAbout, SearchLocation};
    let home = TempDir::new().unwrap();
    let mut first = message("first", Owner::Person);
    Arc::make_mut(&mut first).about = Some(Box::new(PromptAbout::reply(
        SearchLocation::Message {
            id: MessageId::new("original"),
        },
        AboutAuthor::Person,
        "which one?",
    )));
    let second = message("second", there('a'));
    let of_next_daemon = || {
        let queue = queue(&queues(&home));
        let state = queue.lock();
        if let Some(reply) = state.messages.iter().find(|m| m.turn == first.turn) {
            assert_eq!(reply.listed().about, first.about);
        }
        let waits = texts(&state.messages);
        drop(state);
        (waits, queue.runs_on())
    };
    let waits = |texts: &[&str]| texts.iter().map(ToString::to_string).collect::<Vec<_>>();

    let queues = queues(&home);
    let queue = queue(&queues);
    queue.add(&first).unwrap();
    queue.add(&second).unwrap();
    assert_eq!(of_next_daemon(), (waits(&["first", "second"]), false));

    queues.leave_running();
    assert_eq!(of_next_daemon(), (waits(&["first", "second"]), true));
    assert_eq!(of_next_daemon(), (waits(&["first", "second"]), false));

    queue.hold(/*problem*/ None);
    queues.leave_running();
    assert_eq!(of_next_daemon(), (waits(&["first", "second"]), false));

    queue.starts(&first);
    queue.left(&first.turn);
    assert_eq!(of_next_daemon(), (waits(&["second"]), false));

    queue.forget_begun(|key| *key == second.key);
    assert_eq!(of_next_daemon(), (waits(&[]), false));
}

// Covers: a message that could not start stays when a person wrote it, or
// when only this machine was in trouble, and holds the rest with the reason;
// any other leaves; and one removed or held meanwhile changes nothing.
// Owner: the queue's rules.
#[test]
fn a_refused_message_leaves_only_for_good() {
    let not_here = || RpcError::new(ErrorCode::NotForLinkedMachines, "unlinked");
    let trouble = || RpcError::new(ErrorCode::InternalError, "no store");
    let as_it_was = |_: &Queue, _: &TurnId| {};
    let removed = |queue: &Queue, turn: &TurnId| {
        queue.remove(turn, &Asker::Person).unwrap();
    };
    let held = |queue: &Queue, _: &TurnId| queue.hold(/*problem*/ None);
    type Meanwhile = fn(&Queue, &TurnId);
    type Left = (bool, &'static [&'static str], bool, Option<&'static str>);
    let cases: [(Owner, RpcError, Meanwhile, Left); 6] = [
        (
            Owner::Person,
            not_here(),
            as_it_was,
            (false, &["a", "b"], true, Some("unlinked")),
        ),
        (
            there('a'),
            not_here(),
            as_it_was,
            (true, &["b"], false, None),
        ),
        (
            Owner::Machine(daemon('a')),
            not_here(),
            as_it_was,
            (true, &["b"], false, None),
        ),
        (
            there('a'),
            trouble(),
            as_it_was,
            (false, &["a", "b"], true, Some("no store")),
        ),
        (
            there('a'),
            not_here(),
            removed,
            (false, &["b"], false, None),
        ),
        (
            there('a'),
            not_here(),
            held,
            (false, &["a", "b"], true, None),
        ),
    ];
    for (owner, error, meanwhile, expected) in cases {
        let queue = Queue::detached();
        let refused = message("a", owner);
        queue.add(&refused).unwrap();
        queue.add(&message("b", Owner::Person)).unwrap();
        meanwhile(&queue, &refused.turn);

        let left = queue.refuse(&refused, &error);

        let listed = queue.listed();
        let waits: Vec<_> = listed
            .messages
            .iter()
            .map(|message| message.text.as_str())
            .collect();
        assert_eq!(
            (left, &*waits, listed.held, listed.problem.as_deref()),
            expected,
            "{:?}, {error:?}",
            refused.owner
        );
    }
}

// Covers: a message put back under another turn is still read and removed
// by the turn a client knew it by, also in a later daemon, by one caller
// only.
// Kills: "not found" for a message that waits, which its client then sends
// a second time.
// Owner: the queue's rules.
#[test]
fn an_earlier_turn_still_names_its_message() {
    let home = TempDir::new().unwrap();
    let known = {
        let queue = queue(&queues(&home));
        let message = message("again", Owner::Person);
        queue.add_starting(&message).unwrap();
        queue.put_back(&message.turn).unwrap();
        message.turn.clone()
    };
    let queue = queue(&queues(&home));
    assert_ne!(queue.listed().messages[0].turn, known);

    let read = queue.read(&known, &Asker::Person).is_some();
    let remove = || queue.remove(&known, &Asker::Person).unwrap().unwrap();
    assert_eq!(
        (read, remove(), remove()),
        (true, QueueRemoval::Removed, QueueRemoval::NotFound)
    );
}

// Covers: a deleted session's queued text stays in no file, also when the
// queue's files were damaged and set aside, the later ones beside the first,
// which no list of queues shows.
// Kills: a second unreadable file replacing the first.
// Owner: the queues' files.
#[test]
fn a_forgotten_session_leaves_no_file() {
    for damaged in [&[][..], &["{ first", "{ second", "{ third"]] {
        let home = TempDir::new().unwrap();
        let id = SessionId::from_string(SESSION).unwrap();
        let dir = home.path().join("queues");
        std::fs::create_dir_all(&dir).unwrap();
        for contents in damaged {
            std::fs::write(dir.join(format!("{SESSION}.json")), contents).unwrap();
            queues(&home);
        }
        let queues = queues(&home);
        let first = message("first", Owner::Person);
        queue(&queues).add(&first).unwrap();
        let files = || std::fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap());
        let mut kept: Vec<_> = files()
            .map(|file| std::fs::read_to_string(file.path()).unwrap())
            .filter(|contents| !contents.contains("messages"))
            .collect();
        kept.sort();
        assert_eq!(
            (kept, files().count()),
            (
                damaged.iter().map(ToString::to_string).collect(),
                damaged.len() + 1
            )
        );

        let told = format!("{SESSION}.unreadable-2.told");
        std::fs::write(dir.join(told), "").unwrap();
        queues.forget(&id).unwrap();

        assert_eq!(files().count(), 0, "{damaged:?}");
    }
}

// Covers: what a daemon killed as it wrote a queue left behind is gone once
// the next one starts, and the queue it was to replace still waits.
// Kills: a deleted session's text staying in a file nothing names.
// Owner: the queues' files.
#[test]
fn a_cut_off_write_leaves_no_file() {
    let home = TempDir::new().unwrap();
    let first = message("first", Owner::Person);
    queue(&queues(&home)).add(&first).unwrap();
    let dir = home.path().join("queues");
    let cut_off = format!(".rho-{}.tmp", uuid::Uuid::new_v4().simple());
    std::fs::write(dir.join(cut_off), "{ the text of").unwrap();

    let queues = queues(&home);

    let files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(
        (files, texts(&queue(&queues).lock().messages)),
        (vec![format!("{SESSION}.json")], vec!["first".into()])
    );
}

// Covers: an unloaded target's queued starts count before its job starts,
// and restart after acknowledgement keeps their order and identities.
// Owner: the queue and the job list used for session admission.
#[tokio::test]
async fn starts_count_while_unloaded_and_run_in_order_after_restart() {
    use crate::app::daemon_host::job_feed;
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (sessions, session) = super::next::tests::answered(&root, &home).await;
    let id = &session.id;
    sessions.loaded().remove(id);
    let messages = [
        message("first", Owner::Agent),
        message("second", Owner::Agent),
    ];
    let queue = sessions.queues.of(id, SessionPersistence::Saved);
    for sent in &messages {
        queue.add(sent).unwrap();
    }
    let jobs = job_feed::list(&sessions.jobs, &sessions);
    assert_eq!(jobs.jobs[0].state, rho_protocol::JobState::Queued);
    sessions.queues.leave_running();
    let restart = || Queues::open(&home.path().join("daemon"), &sessions.jobs, Weak::new());
    let after = restart().of(id, SessionPersistence::Saved);
    for sent in messages {
        let next = after.next().unwrap();
        assert_eq!(next.turn, sent.turn);
        after.starts(&next);
        after.left(&next.turn);
    }
    assert!(restart().of(id, SessionPersistence::Saved).is_empty());
}

// Covers: a restart that waits without a limit for a disk that does not answer,
// or for prompts that wait for it, and what waited lost or out of order after it
// Owner: the daemon's queues.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_waits_for_no_disk_past_its_time() {
    let home = TempDir::new().unwrap();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let ids: Vec<_> = (0..100).map(|_| SessionId::new()).collect();
    let queues: Vec<_> = ids
        .iter()
        .map(|id| sessions.queues.of(id, SessionPersistence::Saved))
        .collect();
    for queue in &queues {
        queue.add(&message("saved", Owner::Agent)).unwrap();
    }
    let (disk, answers) = std::sync::mpsc::channel::<()>();
    let (flushes, is_flushing) = std::sync::mpsc::channel();
    let answers = Mutex::new(answers);
    let writer = sessions.queues.writer.as_ref().unwrap();
    writer.on_flush(move || {
        let _ = flushes.send(());
        let _ = answers.lock().unwrap().recv();
    });
    let add = |queue: &Arc<Queue>| {
        let queue = Arc::clone(queue);
        std::thread::spawn(move || queue.add(&message("saving", Owner::Agent)))
    };
    // The first is being flushed, and the rest wait for that.
    let mut adding = vec![add(&queues[0])];
    is_flushing.recv().unwrap();
    adding.extend(queues[1..].iter().map(add));
    let rest_waits = || {
        let mut rest = ids[1..].iter();
        rest.all(|id| writer.is_queued(&format!("{id}.json")))
    };
    until(rest_waits, "the other queues are not saved").await;

    let long_ago = tokio::time::Instant::now() - std::time::Duration::from_secs(60);
    let stop = tokio::spawn({
        let sessions = Arc::clone(&sessions);
        async move { sessions.stop(Ending::Replace, long_ago).await }
    });
    let stopped = tokio::time::timeout(TEST_BUDGET, stop).await;
    if stopped.is_err() {
        drop(disk);
        panic!("the restart waits for the disk");
    }
    for added in adding {
        added.join().unwrap().unwrap();
    }
    let next = Queues::open(&home.path().join("daemon"), &sessions.jobs, Weak::new());
    drop(disk);
    for id in ids {
        let queue = next.of(&id, SessionPersistence::Saved);
        assert_eq!(texts(&queue.lock().messages), ["saved", "saving"]);
        assert!(queue.runs_on());
    }
}

// Covers: a restart gives up on a disk that takes no write before it marked
// what waits to run on, so accepted messages stay held after it
// Owner: the daemon's queues.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_leaves_no_queue_unmarked() {
    let long_ago = tokio::time::Instant::now() - std::time::Duration::from_secs(60);
    for ending in [Ending::Restart, Ending::Replace] {
        let home = TempDir::new().unwrap();
        let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
        let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
        let id = SessionId::new();
        let queue = sessions.queues.of(&id, SessionPersistence::Saved);
        queue.add(&message("saved", Owner::Agent)).unwrap();
        sessions.queues.writer.as_ref().unwrap().take_no_write();
        sessions.limit_waits(long_ago);

        sessions.stop(ending, long_ago).await;

        let next = Queues::open(&home.path().join("daemon"), &sessions.jobs, Weak::new());
        let queue = next.of(&id, SessionPersistence::Saved);
        assert_eq!(texts(&queue.lock().messages), ["saved"], "{ending:?}");
        assert!(queue.runs_on(), "{ending:?}");
    }
}

// Covers: Stop must not put a message from an unnamed agent into a person's editor.
// Owner: the daemon's queue listing.
#[test]
fn only_a_persons_message_lists_without_a_sender() {
    for owner in [Owner::Person, Owner::Agent, Owner::Bot, there('a')] {
        let listed = message("sent", owner.clone()).listed();
        assert_eq!(listed.from.is_none(), owner == Owner::Person, "{owner:?}");
    }
}
