use std::sync::mpsc;

use tempfile::TempDir;

use super::*;
use crate::{
    app::{
        daemon_host::{
            job_feed,
            jobs::{JobRegistry, JobStore},
            sessions::{
                queue::tests::{message, texts},
                test_sessions::{
                    isolated_delete_home, load, sessions_folder, until, Load, TEST_BUDGET,
                },
            },
        },
        pull_requests::ScriptedForge,
    },
    caller_context::CallerContext,
};

/// A saved session that is not loaded, and what a prompt opens it with. A
/// person's message is held in its queue, so a prompt only waits there.
async fn asleep(sessions: &Sessions, root: &TempDir) -> (Arc<Queue>, SessionId, OpenWith) {
    let session = load(sessions, root, Load::Saved).await;
    let with = OpenWith::of_open(&session, CallerContext::ROOT);
    let id = session.id.clone();
    sessions.loaded().remove(&id);
    let queue = sessions.queues.of(&id, SessionPersistence::Saved);
    queue.add(&message("held", Owner::Person)).unwrap();
    queue.edit(|state| state.hold(/*problem*/ None));
    (queue, id, with)
}

/// Holds the saves of `queue` back, as a disk that does not answer does,
/// until [`Stall::end`] or a failed test drops it.
struct Stall {
    disk: mpsc::Sender<()>,
    held: std::thread::JoinHandle<()>,
}

impl Stall {
    fn of(queue: &Arc<Queue>) -> Self {
        let (disk, answers) = mpsc::channel::<()>();
        let (stalled, is_stalled) = mpsc::channel();
        let queue = Arc::clone(queue);
        let held = std::thread::spawn(move || {
            let _saving = queue.saving();
            stalled.send(()).unwrap();
            let _ = answers.recv();
        });
        is_stalled.recv().unwrap();
        Self { disk, held }
    }

    fn end(self) {
        drop(self.disk);
        self.held.join().unwrap();
    }
}

fn send(
    sessions: &Arc<Sessions>,
    id: &SessionId,
    with: OpenWith,
    message: &Arc<Message>,
) -> tokio::task::JoinHandle<Result<SessionPromptAnswer, RpcError>> {
    let (sessions, message) = (Arc::clone(sessions), Message::clone(message));
    let target = rho_protocol::SessionId::new(id.as_str());
    tokio::spawn(async move { sessions.save_prompt(&target, with, message).await })
}

// Covers: a slow save of one session's prompt that holds up the job list and
// every other session; a stop that goes on without it; the same prompt sent
// again meanwhile and queued twice
// Owner: daemon prompt admission
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_prompt_being_saved_holds_up_no_other_session() {
    let Some(home) = isolated_delete_home() else {
        return;
    };
    // Kept, as the test's parent process looks for it.
    let mut root = sessions_folder(&home);
    root.disable_cleanup(true);
    let jobs = Arc::new(JobRegistry::open(JobStore::open(&home).unwrap()));
    let sessions = Sessions::new(Arc::clone(&jobs), &home, ScriptedForge::new());
    let (slow, slow_id, slow_with) = asleep(&sessions, &root).await;
    let (quick, quick_id, quick_with) = asleep(&sessions, &root).await;
    let stall = Stall::of(&slow);
    let first = message("first", Owner::Agent);
    let again = OpenWith::of_open(
        &*load(&sessions, &root, Load::Saved).await,
        CallerContext::ROOT,
    );
    let saving = send(&sessions, &slow_id, slow_with, &first);
    until(
        || sessions.queued_starts().contains(&slow_id),
        "the prompt being saved does not count as queued",
    )
    .await;

    let others = async {
        let (listed, jobs) = (Arc::clone(&sessions), Arc::clone(&jobs));
        tokio::task::spawn_blocking(move || job_feed::list(&jobs, &listed))
            .await
            .unwrap();
        send(
            &sessions,
            &quick_id,
            quick_with,
            &message("other", Owner::Agent),
        )
        .await
    };
    tokio::time::timeout(TEST_BUDGET, others)
        .await
        .expect("the save of one session's prompt held up the others")
        .unwrap()
        .unwrap();
    assert_eq!(texts(&quick.lock().messages), ["held", "other"]);
    assert!(sessions.unloading.try_write().is_err());

    let sent_again = send(&sessions, &slow_id, again, &first);
    stall.end();
    let saved = saving.await.unwrap().unwrap();
    let sent_again = sent_again.await.unwrap().unwrap();
    assert_eq!(saved.response.turn, first.turn);
    assert_eq!(sent_again.response.turn, first.turn);
    assert_eq!(texts(&slow.lock().messages), ["held", "first"]);
}

// Covers: a prompt kept on disk for a session deleted while it was saved
// Owner: daemon prompt admission
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_deleted_during_the_save_keeps_no_prompt() {
    let Some(home) = isolated_delete_home() else {
        return;
    };
    let mut root = sessions_folder(&home);
    root.disable_cleanup(true);
    let jobs = Arc::new(JobRegistry::open(JobStore::open(&home).unwrap()));
    let sessions = Sessions::new(jobs, &home, ScriptedForge::new());
    let (queue, id, with) = asleep(&sessions, &root).await;

    let stall = Stall::of(&queue);
    let saving = send(&sessions, &id, with, &message("late", Owner::Agent));
    until(
        || sessions.queued_starts().contains(&id),
        "nothing is saved",
    )
    .await;
    // As the delete does before it clears the queue.
    sessions.queues.lock().remove(&id);
    stall.end();

    assert!(saving.await.unwrap().is_err());
    assert!(queue.is_empty());
    assert!(!home
        .join("daemon/queues")
        .join(format!("{id}.json"))
        .exists());
}

// Covers: a queue held, as after a session failed to open, that waits for the
// disk and holds up every other session
// Owner: daemon prompt admission
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_queue_being_changed_holds_up_no_other_session() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let (queue, id, _) = asleep(&sessions, &root).await;

    let (disk, answers) = mpsc::channel::<()>();
    let (changes, is_changing) = mpsc::channel();
    let changing = std::thread::spawn({
        let sessions = Arc::clone(&sessions);
        move || {
            sessions.change_queue_of(&id, &queue, |_| {
                changes.send(()).unwrap();
                let _ = answers.recv();
            });
        }
    });
    is_changing.recv().unwrap();
    let others = tokio::task::spawn_blocking(move || sessions.loaded().len());
    let others = tokio::time::timeout(TEST_BUDGET, others).await;
    drop(disk);
    changing.join().unwrap();
    others
        .expect("the change of one session's queue held up the others")
        .unwrap();
}
