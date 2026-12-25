use pretty_assertions::assert_eq;
use rho_protocol::{ChildThreads, Trigger, TriggerHold, TriggerRunAnswer, TriggerTarget};
use tempfile::TempDir;

use super::*;
use crate::{
    app::{
        daemon_host::{
            jobs::JobStore,
            sessions::test_sessions::{load, Load},
            wire::session_to_wire,
        },
        pull_requests::ScriptedForge,
        triggers::By,
    },
    permission::PermissionMode,
    workspace::ProjectTrusts,
};

// Covers: a run opening its closed session before the clients are back, which
// takes the session from the one that had it; one never opened after that; and
// one that can't be opened lost without a word.
// Owner: daemon trigger loop.
#[tokio::test]
async fn a_run_opens_its_closed_session_once_clients_had_time_to_come_back() {
    const RECONNECT: Duration = Duration::from_secs(60);
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let session = load(&sessions, &root, Load::Waking).await;
    let id = session_to_wire(session.id.clone());
    let target = TriggerTarget::Session {
        session: id.clone(),
    };
    let triggers = sessions.triggers().clone();
    let trigger = Trigger::new("ci", "Look at it.", target);
    triggers.save(trigger, By::Person).await.unwrap();
    // Closed, and last opened by a client that takes no daemon turns, so
    // opening it fails at once.
    let setup = SessionSetup {
        child_threads: ChildThreads::Host,
        ..SessionSetup::default()
    };
    let opening =
        SavedOpening::of_setup(&setup, ProjectTrusts::UNTRUSTED, PermissionMode::Supervised);
    sessions.jobs.set_opening(&session.job, opening);
    sessions.loaded().remove(&session.id);

    tokio::time::pause();
    let just_before = Instant::now() + RECONNECT - Duration::from_secs(1);
    let daemon = tokio::spawn({
        let sessions = Arc::clone(&sessions);
        async move { sessions.run_triggers(RECONNECT).await }
    });
    let waiting = TriggerRunAnswer::Waiting { session: Some(id) };
    assert_eq!(triggers.run("ci", None, By::Person).await, Ok(waiting));
    let not_opened = async {
        loop {
            let changed = triggers.changed();
            let held = triggers.list().triggers.remove(0).held;
            if let Some(TriggerHold::NotOpened { message }) = held {
                return message;
            }
            changed.await;
        }
    };
    tokio::pin!(not_opened);
    let early = tokio::time::timeout_at(just_before, &mut not_opened).await;
    assert!(early.is_err(), "tried too early: {early:?}");
    let message = not_opened.await;
    assert_eq!(message, NotUnattended::TakesNoTurns.to_string());
    daemon.abort();
}
