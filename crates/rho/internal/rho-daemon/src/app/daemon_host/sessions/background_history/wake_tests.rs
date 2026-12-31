use std::{
    path::Path,
    sync::mpsc::{self, RecvTimeoutError, Sender},
    thread::JoinHandle,
};

use pretty_assertions::assert_eq;
use rho_protocol::{BackgroundItem, BackgroundStatus, BackgroundWork};
use rho_sdk::SessionId;
use tempfile::TempDir;

use super::{BackgroundHistory, Sighting};
use crate::app::daemon_host::sessions::test_sessions::TEST_BUDGET;
use rho_sessions::app::lost_processes::LostKind;

// Covers: work a crash took wakes nobody, in the first daemon after it or a
// later one, and goes with the turn that newer work a clean restart took
// starts.
// Owner: daemon ended-work record.
#[tokio::test]
async fn a_crash_leaves_the_parent_asleep_with_both_subagents_waiting() {
    let dir = TempDir::new().unwrap();
    let id = SessionId::new();
    let daemon = BackgroundHistory::open(dir.path());
    let load = daemon.load(&id);
    let child = |run: &str, status| {
        let work = BackgroundWork {
            item: BackgroundItem::Subagent {
                run: run.into(),
                session: None,
            },
            title: "build".into(),
            status,
            exit_code: None,
        };
        Sighting::new(work, std::time::Instant::now()).untold(LostKind::Task)
    };
    load.observe(&[
        child("a1b2c3", BackgroundStatus::Running),
        child("d4e5f6", BackgroundStatus::Completed),
    ]);
    // Read the on-disk image without running the old load's destructor.
    for _ in 0..2 {
        let next = BackgroundHistory::open(dir.path());
        let inbox = next.lost(&id);
        assert!(!inbox.has_waking());
        assert_eq!(inbox.subagents().len(), 2);
        let _load = next.load(&id);
        next.begin_stop();
        next.hand_off().await;
    }
    let restarted = BackgroundHistory::open(dir.path());
    let current = restarted.load(&id);
    current.observe(&[child("123abc", BackgroundStatus::Running)]);
    restarted.begin_stop();
    restarted.hand_off().await;
    drop(current);
    let next = BackgroundHistory::open(dir.path());
    let inbox = next.lost(&id);
    assert!(inbox.has_waking());
    assert_eq!(inbox.take().subagents().len(), 3);
}

/// A save of loaded `session`'s record that hangs until the sender drops, or
/// for [`TEST_BUDGET`]; the thread says whether nobody waited that long.
pub(in crate::app::daemon_host::sessions) fn hang_save(
    daemon: &BackgroundHistory,
    session: &SessionId,
) -> (Sender<()>, JoinHandle<bool>) {
    let daemon = daemon.clone();
    let session = session.clone();
    let (release, released) = mpsc::channel::<()>();
    let (hangs, hung) = mpsc::channel();
    let save = std::thread::spawn(move || {
        let mut released_in_time = false;
        daemon.0.update_logged(&session, |_| {
            hangs.send(()).unwrap();
            released_in_time =
                released.recv_timeout(TEST_BUDGET) == Err(RecvTimeoutError::Disconnected);
            false
        });
        released_in_time
    });
    hung.recv().unwrap();
    (release, save)
}

fn parent_with_child(daemon: &BackgroundHistory, id: &SessionId) -> super::LoadHistory {
    let load = daemon.load(id);
    let child = BackgroundWork {
        item: BackgroundItem::Subagent {
            run: "a1b2c3".into(),
            session: None,
        },
        title: "build".into(),
        status: BackgroundStatus::Running,
        exit_code: None,
    };
    load.observe(&[Sighting::new(child, std::time::Instant::now()).untold(LostKind::Task)]);
    load
}

#[tokio::test]
async fn a_save_that_finishes_during_handoff_still_wakes_the_parent() {
    let dir = TempDir::new().unwrap();
    let daemon = BackgroundHistory::open(dir.path());
    let id = SessionId::new();
    let load = parent_with_child(&daemon, &id);
    daemon.begin_stop();
    let (release, save) = hang_save(&daemon, &id);

    // Hold the lock through the first attempt, not for a guessed duration.
    let handoff = daemon.hand_off();
    tokio::pin!(handoff);
    let waiting = futures_util::poll!(&mut handoff).is_pending();
    drop(release);
    assert!(save.join().unwrap());
    if waiting {
        handoff.await;
    }
    drop(load);
    let next = BackgroundHistory::open(dir.path());
    assert_eq!(next.sessions_with_lost_tasks(), vec![id]);
}

// Covers: one session whose record hangs on the disk as the daemon ends keeps
// the next daemon from waking every other session for the task it lost.
// Owner: daemon ended-work record.
#[tokio::test]
async fn a_save_that_hangs_costs_no_other_session_its_hand_off() {
    let dir = TempDir::new().unwrap();
    let daemon = BackgroundHistory::open(dir.path());
    let ids = [SessionId::new(), SessionId::new()];
    let loads = ids.each_ref().map(|id| parent_with_child(&daemon, id));
    daemon.begin_stop();
    let (release, save) = hang_save(&daemon, &ids[0]);

    tokio::time::timeout(super::super::stop::LAST_WRITES_TIMEOUT, daemon.hand_off())
        .await
        .expect("the ready parent must be handed off within the stop budget");
    drop(release);
    let waited_for_none = save.join().unwrap();
    drop(loads);

    let next = BackgroundHistory::open(dir.path());
    assert_eq!(
        (waited_for_none, next.sessions_with_lost_tasks()),
        (true, vec![ids[1].clone()])
    );
}

/// A session that lost a task with an earlier daemon.
pub(in crate::app::daemon_host::sessions) async fn session_with_lost_task(dir: &Path) -> SessionId {
    session_that_lost(dir, BackgroundItem::Process { id: "p1".into() }).await
}

async fn session_that_lost(dir: &Path, item: BackgroundItem) -> SessionId {
    let id = SessionId::new();
    let daemon = BackgroundHistory::open(dir);
    let task = BackgroundWork {
        item,
        title: "build".into(),
        status: BackgroundStatus::Running,
        exit_code: None,
    };
    let task = Sighting::new(task, std::time::Instant::now()).untold(LostKind::Task);
    let load = daemon.load(&id);
    load.observe(&[task]);
    daemon.begin_stop();
    daemon.hand_off().await;
    id
}

// Covers: a crash after claiming the handoff cannot give the next daemon
// another wake, even if no session opened before that crash.
// Owner: daemon ended-work record.
#[tokio::test]
async fn restart_hands_off_once() {
    let dir = TempDir::new().unwrap();
    let id = session_with_lost_task(dir.path()).await;
    let first = BackgroundHistory::open(dir.path());
    assert_eq!(first.sessions_with_lost_tasks(), std::slice::from_ref(&id));
    let next = BackgroundHistory::open(dir.path());
    assert!(next.sessions_with_lost_tasks().is_empty());
    let inbox = next.lost(&id);
    assert!(!inbox.has_waking());
    assert_eq!(inbox.take().processes().len(), 1);
}

// Covers: a session deleted, or whose lost task a turn took, while the daemon
// was about to wake it is not woken, and no file is written for it again.
// Owner: daemon ended-work record.
#[tokio::test]
async fn a_session_with_no_lost_task_left_is_not_woken() {
    let dir = TempDir::new().unwrap();
    let id = session_with_lost_task(dir.path()).await;
    let daemon = BackgroundHistory::open(dir.path());
    assert!(daemon.lost(&id).has_waking());
    daemon.forget(&id);
    assert!(!daemon.lost(&id).has_waking());
    let files = std::fs::read_dir(dir.path().join("daemon/background")).unwrap();
    assert_eq!(files.count(), 0);
}

// Covers: a subagent the daemon's end cut off before its session was first
// saved, as one still queued, is told without that session, which its parent
// could neither read nor continue.
// Owner: daemon ended-work record.
#[tokio::test]
async fn a_subagents_unsaved_session_is_not_named() {
    let dir = TempDir::new().unwrap();
    let session = rho_protocol::SessionId::new(SessionId::new().as_str());
    let item = BackgroundItem::Subagent {
        run: "a1b2c3".into(),
        session: Some(session),
    };
    let id = session_that_lost(dir.path(), item).await;
    let daemon = BackgroundHistory::open(dir.path());
    daemon.read_lost_runs(&id);
    let batch = daemon.lost(&id).take();
    let told = batch.subagents();
    let named: Vec<_> = told
        .iter()
        .map(|lost| (&*lost.run, &lost.session))
        .collect();
    assert_eq!(named, [("a1b2c3", &None)]);
}

// Covers: a client's hold on a session's results ends with the daemon, so the
// next one wakes the session for a command that ended.
// Owner: daemon ended-work record.
#[test]
fn a_hold_outlives_the_daemon_until_a_turn_ends_it() {
    let dir = TempDir::new().unwrap();
    let session = SessionId::new();
    for held in [true, false] {
        BackgroundHistory::open(dir.path())
            .load(&session)
            .set_held(held);
        let next = BackgroundHistory::open(dir.path());
        assert_eq!(next.holds(&session), held);
    }
}
