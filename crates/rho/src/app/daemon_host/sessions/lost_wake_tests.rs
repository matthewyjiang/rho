use std::sync::Arc;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use crate::{
    app::{
        daemon_host::{
            jobs::{
                JobRegistry, JobStore, StarterNotice, TurnEnd, TurnRecord, WordChange, WorkLeft,
            },
            sessions::{
                test_sessions::{load, Load},
                Sessions,
            },
        },
        pull_requests::ScriptedForge,
    },
    caller_context::CallerContext,
};

// Covers: a lost task leaves asleep a session whose last turn the person
// cancelled, and wakes one whose turn the daemon's own end cut off, which is
// the agent that was at work as the daemon restarted.
// Owner: daemon wake for lost background tasks.
#[tokio::test]
async fn only_a_cancelled_turn_leaves_the_session_asleep() {
    let cases = [
        (TurnEnd::Completed, false),
        (TurnEnd::Failed("no answer".into()), false),
        (TurnEnd::Interrupted, false),
        (TurnEnd::Cancelled, true),
    ];
    for (end, asleep) in cases {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = Sessions::new(
            Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
            home.path(),
            ScriptedForge::new(),
        );
        let session = load(&sessions, &root, Load::Saved).await;
        let turn = TurnRecord::starting(/*key*/ None);
        let named = format!("{end:?}");
        let jobs = &sessions.jobs;
        jobs.start_turn(&session.job, turn, CallerContext::ROOT)
            .unwrap();
        jobs.end_turn(
            &session.job,
            end,
            /*outcome*/ None,
            StarterNotice::Nothing,
            WordChange::Keep,
            WorkLeft::Nothing,
        )
        .unwrap();

        assert_eq!(
            sessions.is_through_with(&session.id).await,
            asleep,
            "{named}"
        );
    }
}
