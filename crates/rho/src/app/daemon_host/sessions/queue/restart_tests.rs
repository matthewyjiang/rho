use std::sync::Arc;

use rho_sdk::SessionId;

use super::*;
use crate::{
    app::{
        daemon_host::{
            jobs::{JobRegistry, JobStore, TurnRecord},
            sessions::{
                grant::OpenWith,
                queue::{
                    message::{Message, Owner},
                    tests::message,
                },
                test_sessions::{isolated_delete_home, load, sessions_folder, Load},
            },
        },
        pull_requests::ScriptedForge,
    },
    caller_context::CallerContext,
    session::SessionPersistence,
};

/// Who opens the session whose queue waits.
#[derive(Clone, Copy, Debug)]
enum Opens {
    Prompt,
    Restart,
}

// Covers: a message the daemon said it queued that waits for good, as its
// session was busy for a moment when the daemon opened it; one that is tried
// for ever
// Owner: daemon session queue
#[tokio::test(start_paused = true)]
async fn a_queue_waits_out_what_keeps_its_session_from_opening() {
    let Some(home) = isolated_delete_home() else {
        return;
    };
    // Kept, as the test's parent process looks for it.
    let mut root = sessions_folder(&home);
    root.disable_cleanup(true);
    for opens in [Opens::Prompt, Opens::Restart] {
        let jobs = Arc::new(JobRegistry::open(JobStore::open(&home).unwrap()));
        let sessions = Sessions::new(jobs, &home, ScriptedForge::new());
        let session = load(&sessions, &root, Load::Saved).await;
        let with = OpenWith::of_open(&session, CallerContext::ROOT);
        let id: SessionId = session.id.clone();
        sessions.loaded().remove(&id);
        let turn = TurnRecord::starting(/*key*/ None);
        let jobs = &sessions.jobs;
        jobs.start_turn(&session.job, turn, CallerContext::ROOT)
            .unwrap();
        let sent = message("first", Owner::Agent);
        let queue = sessions.queues.of(&id, SessionPersistence::Saved);
        match opens {
            Opens::Prompt => {
                let target = rho_protocol::SessionId::new(id.as_str());
                let prompt = sessions.save_prompt(&target, with, Message::clone(&sent));
                prompt.await.unwrap();
            }
            Opens::Restart => {
                queue.add(&sent).unwrap();
                let sessions = Arc::clone(&sessions);
                tokio::spawn(async move { sessions.run_saved_queues(Duration::ZERO).await });
            }
        }

        let all: Duration = pauses().flatten().sum();
        tokio::time::sleep(all / 2).await;
        assert!(
            queue.runs_on(),
            "{opens:?}: held after a failure that passes"
        );
        tokio::time::sleep(all).await;
        let (held, problem) = {
            let state = queue.lock();
            (state.held, state.problem.clone())
        };
        assert!(held, "{opens:?}: tried for ever");
        assert!(problem.unwrap().contains("is writing session"));
    }
}
