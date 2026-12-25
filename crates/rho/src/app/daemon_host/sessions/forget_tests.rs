use std::sync::Arc;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::super::{
    pull_request_wake::watch_for_tests,
    queue::{tests::message, Owner},
    test_sessions::{load, Load},
    Sessions,
};
use crate::app::{
    daemon_host::jobs::{JobRegistry, JobStore},
    pull_requests::ScriptedForge,
};

// Covers: the daemon hides the job and forgets the pull requests and queue of
// a session it has not loaded and nothing is saved under, as after another
// process deleted it, shows the job again once the files are back, and keeps
// all of a saved session it unloaded and of a loaded one that has saved
// nothing yet, which a client may just have linked a pull request to.
// Otherwise clients list a deleted session, whose watches are read, for good,
// or a session loses its worktree, pull requests and messages.
// Owner: what the daemon keeps of a session.
#[tokio::test]
async fn a_session_deleted_without_the_daemon_is_forgotten() {
    let home = TempDir::new().unwrap();
    // The home's `sessions` directory, where the daemon finds saved sessions.
    let saved_root = tempfile::Builder::new()
        .prefix("sessions")
        .rand_bytes(0)
        .tempdir_in(home.path())
        .unwrap();
    // Outside the home: the daemon finds nothing saved there, as after a
    // delete.
    let deleted_root = TempDir::new().unwrap();
    let forge = ScriptedForge::new();
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        forge.clone(),
    );
    let saved = load(&sessions, &saved_root, Load::Saved).await;
    let deleted = load(&sessions, &deleted_root, Load::Saved).await;
    let unsaved = load(&sessions, &saved_root, Load::Unsaved).await;
    for session in [&saved, &deleted, &unsaved] {
        let inbox = sessions.pull_requests.inbox(&session.id, saved_root.path());
        watch_for_tests(&forge, &inbox).await;
        let message = message("waits", Owner::Person);
        session.queue_message(&message).unwrap();
    }
    // As the idle unload took them.
    for session in [&saved, &deleted] {
        sessions.loaded().remove(&session.id);
    }

    sessions.forget_deleted().await;

    let service = sessions.pull_requests.service();
    let kept = [&saved, &deleted, &unsaved].map(|session| {
        (
            sessions
                .jobs
                .get(&session.job)
                .is_some_and(|job| job.presence.is_there()),
            service.watches(&session.id),
            sessions.queues.sessions().contains(&session.id),
        )
    });
    let (all, none) = ((true, true, true), (false, false, false));
    assert_eq!(kept, [all, none, all]);

    let back = saved_root
        .path()
        .join("workspace")
        .join(format!("1_{}", deleted.id));
    std::fs::create_dir_all(&back).unwrap();
    std::fs::write(back.join("session.jsonl"), "").unwrap();
    sessions.forget_deleted().await;
    assert!(sessions.jobs.get(&deleted.job).unwrap().presence.is_there());
}

// Covers: a check that found nothing saved under a session waits while
// something else has it, as a reopen that restores its worktrees, and then
// keeps the job and pull requests of one that is open by then.
// Owner: what the daemon keeps of a session.
#[tokio::test]
async fn a_session_opened_while_the_check_waits_is_kept() {
    let home = TempDir::new().unwrap();
    std::fs::create_dir_all(home.path().join("sessions/workspace")).unwrap();
    let root = TempDir::new().unwrap();
    let forge = ScriptedForge::new();
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        forge.clone(),
    );
    let session = load(&sessions, &root, Load::Saved).await;
    let inbox = sessions.pull_requests.inbox(&session.id, root.path());
    watch_for_tests(&forge, &inbox).await;
    sessions.loaded().remove(&session.id);

    let reopening = sessions.reopening.lock(&session.id).await;
    let reopen = async {
        while !sessions.reopening.is_waited_for(&session.id) {
            tokio::task::yield_now().await;
        }
        let presence = sessions.jobs.get(&session.job).unwrap().presence;
        let entry = Arc::clone(&session);
        sessions.loaded().insert(session.id.clone(), entry);
        drop(reopening);
        presence.is_there()
    };
    let ((), untouched) = tokio::join!(sessions.forget_deleted(), reopen);

    let job = sessions.jobs.get(&session.job).unwrap();
    let watched = sessions.pull_requests.service().watches(&session.id);
    assert_eq!(
        (untouched, job.presence.is_there(), watched),
        (true, true, true)
    );
}
