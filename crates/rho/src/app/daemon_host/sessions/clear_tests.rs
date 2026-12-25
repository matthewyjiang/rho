use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_sdk::SessionId;

use super::{
    super::{
        test_sessions::{isolated_delete_home, load, Load},
        Sessions,
    },
    Progress,
};
use crate::{
    app::{
        daemon_host::jobs::{JobId, JobRecord, JobRegistry, JobStore, Presence},
        pull_requests::ScriptedForge,
    },
    caller_context::CallerContext,
    session::Session as StoredSession,
};

// Covers: a session deleted without the daemon loses its job, though the
// daemon already hid it as one whose files are away; and the job of one an
// older Rho left behind so loses its text at the upgrade, but not its limit.
// Owner: what the daemon keeps of a session.
#[tokio::test]
async fn a_session_deleted_elsewhere_leaves_no_text_in_its_job() {
    let Some(home) = isolated_delete_home() else {
        return;
    };
    let root = tempfile::Builder::new()
        .prefix("sessions")
        .rand_bytes(0)
        .tempdir_in(&home)
        .unwrap();
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(&home).unwrap())),
        &home,
        ScriptedForge::new(),
    );
    let deleted = load(&sessions, &root, Load::Saved).await;
    let id = deleted.id.clone();
    let job = deleted.job.clone();
    sessions.loaded().remove(&id);
    drop(deleted);
    StoredSession::delete_exact(id.as_str()).unwrap();
    sessions.forget_deleted().await;
    assert!(sessions.jobs.get(&job).is_some());
    let gone = sessions
        .on_store(crate::session::clearing::pending)
        .await
        .unwrap()
        .gone;
    sessions.clear_texts(gone).await.unwrap();
    assert!(sessions.jobs.get(&job).is_none());

    let kept = JobRecord {
        grant_limit: Some(CallerContext::ROOT),
        presence: Presence::Away,
        ..JobRecord::new_session(JobId::generate(), home.clone(), SessionId::new())
    };
    let left = JobRecord {
        title: Some("needle".into()),
        ..kept.clone()
    };
    sessions.jobs.register(left).unwrap();
    sessions.clear_leftovers().await.unwrap();
    assert_eq!(sessions.jobs.get(&kept.id), Some(kept));
    // The test's parent process looks for it.
    let _ = root.keep();
}

// Covers: the jobs of all sessions lose their last outcome and reports because
// the whole sessions folder is away at the first start, as on a drive that
// isn't mounted, or because a session is saved in its place meanwhile; or a
// start makes an index where nothing was saved.
// Owner: what the daemon keeps of a session.
#[tokio::test]
async fn nothing_is_cleared_while_the_sessions_folder_is_away() {
    let home = tempfile::TempDir::new().unwrap();
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let away = JobRecord {
        title: Some("kept".into()),
        presence: Presence::Away,
        ..JobRecord::new_session(JobId::generate(), home.path().into(), SessionId::new())
    };
    sessions.jobs.register(away.clone()).unwrap();
    let start = || Progress {
        logs_hold_text: true,
        skips_leftovers: false,
    };
    sessions.clear_deleted(&mut start()).await.unwrap();
    assert_eq!(sessions.jobs.get(&away.id), Some(away.clone()));
    assert!(!home.path().join("sessions").exists());

    let root = tempfile::Builder::new()
        .prefix("sessions")
        .rand_bytes(0)
        .tempdir_in(&home)
        .unwrap();
    load(&sessions, &root, Load::Saved).await;
    sessions.clear_deleted(&mut start()).await.unwrap();
    assert_eq!(sessions.jobs.get(&away.id), Some(away));
}
