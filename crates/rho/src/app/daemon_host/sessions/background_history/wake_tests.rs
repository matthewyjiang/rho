use std::path::Path;

use pretty_assertions::assert_eq;
use rho_protocol::{BackgroundItem, BackgroundStatus, BackgroundWork};
use rho_sdk::SessionId;
use tempfile::TempDir;

use super::{BackgroundHistory, Sighting};
use crate::app::lost_processes::LostKind;

// Covers: even the first startup after a crash must wait for a prompt.
// Owner: daemon ended-work record.
#[test]
fn a_crash_leaves_the_parent_asleep_with_both_subagents_waiting() {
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
        assert!(inbox.take().is_empty());
        let _load = next.load(&id);
        next.begin_stop();
        next.hand_off();
    }
    // New work in the same session can wake it, without releasing the old results.
    let restarted = BackgroundHistory::open(dir.path());
    let current = restarted.load(&id);
    current.observe(&[child("123abc", BackgroundStatus::Running)]);
    restarted.begin_stop();
    restarted.hand_off();
    drop(current);
    let next = BackgroundHistory::open(dir.path());
    let inbox = next.lost(&id);
    assert!(inbox.has_waking());
    let mut fresh = inbox.take();
    assert_eq!(fresh.subagents().len(), 1);
    assert_eq!(fresh.subagents()[0].run, "123abc");
    inbox.commit(&mut fresh);
    next.prompted(&id);
    let mut batch = inbox.take();
    assert_eq!(batch.subagents().len(), 2);
    inbox.commit(&mut batch);
    assert!(inbox.take().is_empty());
}

/// A session that lost a task with an earlier daemon.
fn session_with_lost_task(dir: &Path) -> SessionId {
    session_that_lost(dir, BackgroundItem::Process { id: "p1".into() })
}

fn session_that_lost(dir: &Path, item: BackgroundItem) -> SessionId {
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
    daemon.hand_off();
    id
}

// Covers: a crash after claiming the handoff cannot give the next daemon
// another wake, even if no session opened before that crash.
// Owner: daemon ended-work record.
#[test]
fn restart_hands_off_once() {
    let dir = TempDir::new().unwrap();
    let id = session_with_lost_task(dir.path());
    let first = BackgroundHistory::open(dir.path());
    assert_eq!(first.sessions_with_lost_tasks(), std::slice::from_ref(&id));
    let next = BackgroundHistory::open(dir.path());
    assert!(next.sessions_with_lost_tasks().is_empty());
    let inbox = next.lost(&id);
    assert!(!inbox.has_waking());
    next.prompted(&id);
    assert_eq!(inbox.take().processes().len(), 1);
}

// Covers: a session deleted, or whose lost task a turn took, while the daemon
// was about to wake it is not woken, and no file is written for it again.
// Owner: daemon ended-work record.
#[test]
fn a_session_with_no_lost_task_left_is_not_woken() {
    let dir = TempDir::new().unwrap();
    let id = session_with_lost_task(dir.path());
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
#[test]
fn a_subagents_unsaved_session_is_not_named() {
    let dir = TempDir::new().unwrap();
    let session = rho_protocol::SessionId::new(SessionId::new().as_str());
    let item = BackgroundItem::Subagent {
        run: "a1b2c3".into(),
        session: Some(session),
    };
    let id = session_that_lost(dir.path(), item);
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
