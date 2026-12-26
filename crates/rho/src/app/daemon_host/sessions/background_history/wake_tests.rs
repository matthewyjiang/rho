use std::path::Path;

use pretty_assertions::assert_eq;
use rho_protocol::{BackgroundItem, BackgroundStatus, BackgroundWork};
use rho_sdk::SessionId;
use tempfile::TempDir;

use super::{BackgroundHistory, Sighting};
use crate::app::lost_processes::LostKind;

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
    id
}

// Covers: a session a daemon woke for a lost task is not woken again by the
// next one if that daemon crashed, and is again after an orderly stop, even of
// a daemon it never opened in, or once a person prompted it; a daemon that is
// ending wakes none. Otherwise a lost task
// that brings the daemon down, started again by the agent it woke, does so
// without end.
// Owner: daemon ended-work record.
#[test]
fn a_session_is_not_woken_again_after_the_daemon_that_did_crashed() {
    type Then = fn(&BackgroundHistory, &SessionId, &Path);
    // What happens after a daemon woke the session, and whether the last
    // daemon then wakes it.
    let cases: [(&str, Then, bool); 8] = [
        ("still running", |_, _, _| {}, true),
        (
            "crashed after a prompt",
            |daemon, id, _| daemon.prompted(id),
            true,
        ),
        (
            "crashed after the opening failed",
            |daemon, id, _| daemon.wake_failed(id),
            true,
        ),
        (
            "crashed, and an opening failed in the next",
            |_, id, dir| {
                let next = BackgroundHistory::open(dir);
                assert!(!next.try_wake(id));
                next.wake_failed(id);
            },
            false,
        ),
        ("stopped in order", |daemon, _, _| daemon.begin_stop(), true),
        (
            "crashed, then prompted in the next, which crashed",
            |_, id, dir| {
                let next = BackgroundHistory::open(dir);
                assert!(!next.try_wake(id));
                next.prompted(id);
            },
            true,
        ),
        (
            "crashed, and the next stopped in order before it opened",
            |_, _, dir| {
                let next = BackgroundHistory::open(dir);
                next.find_woken();
                next.begin_stop();
            },
            true,
        ),
        (
            "crashed, and the next too",
            |_, id, dir| assert!(!BackgroundHistory::open(dir).try_wake(id)),
            false,
        ),
    ];
    for (name, then, woken) in cases {
        let dir = TempDir::new().unwrap();
        let id = session_with_lost_task(dir.path());
        let first = BackgroundHistory::open(dir.path());
        assert!(first.try_wake(&id), "{name}");
        then(&first, &id, dir.path());
        let last = match name {
            "still running" => first,
            _ => BackgroundHistory::open(dir.path()),
        };
        assert_eq!(last.try_wake(&id), woken, "{name}");
        last.begin_stop();
        assert!(!last.try_wake(&id), "{name}: ending");
    }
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
    assert!(!daemon.try_wake(&id));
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
