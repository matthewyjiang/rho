use std::{sync::Arc, time::Duration};

use tempfile::TempDir;

use crate::{
    app::{
        daemon_host::{
            jobs::{JobRegistry, JobStore},
            sessions::{engine::Engine, test_sessions::agent_session, Sessions},
        },
        pull_requests::ScriptedForge,
    },
    run_artifacts::{test_support::wait_for_writer, RunArtifactSink},
    subagent::RESULT_FILE_NAME,
};

// Covers: idle unload must not let a reopen take over a journal still being saved.
// Owner: the daemon session that reuses the agent's journal across turns.
#[tokio::test]
async fn a_session_stays_loaded_until_its_writer_finishes() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let session = agent_session(&sessions, &root).await;
    let (writer, resume) = {
        let mut engine = session.engine.lock().await;
        let Some(Engine::Acp(turns)) = engine.as_mut() else {
            unreachable!()
        };
        let (writer, resume) =
            RunArtifactSink::paused_finish(turns.artifacts.join(RESULT_FILE_NAME));
        turns.writer = Some(writer.clone());
        (writer, resume)
    };
    let unloaded = async || {
        sessions.sweep(Duration::ZERO).await;
        sessions.sweep(Duration::ZERO).await;
        session.enter().is_none()
    };
    let while_saving = unloaded().await;
    resume.send(()).unwrap();
    wait_for_writer(writer).await;
    pretty_assertions::assert_eq!((while_saving, unloaded().await), (false, true));
}
