use std::sync::Arc;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use crate::{
    app::{
        daemon_host::{
            jobs::{
                JobRegistry, JobStore, Left, StarterNotice, TurnEnd, TurnRecord, WordChange,
                WorkLeft,
            },
            sessions::{
                pull_request_wake::TEST_PULL_REQUEST,
                test_sessions::{load, Load},
                Sessions,
            },
        },
        unix_ms,
    },
    caller_context::CallerContext,
};
use rho_pull_requests::{LinkOrigin, ScriptedForge};

// Covers: a lost task leaves asleep a session whose last turn the person
// cancelled, and wakes one whose turn the daemon's own end cut off, which is
// the agent that was at work as the daemon restarted. One that reported its
// work done sleeps too, unless a turn since told nothing, whose work the task
// may be; one whose pull request merged is woken.
// Owner: daemon wake for lost background tasks.
#[tokio::test]
async fn only_a_cancelled_turn_or_a_done_report_leaves_the_session_asleep() {
    const LINKED_AT: u64 = 1_700_000_000_000;
    let cases = [
        (TurnEnd::Completed, vec![], false),
        (TurnEnd::Completed, vec![Left::Done], true),
        (TurnEnd::Completed, vec![Left::Done, Left::AsItWas], false),
        (
            TurnEnd::Completed,
            vec![Left::Done, Left::AsItWas, Left::Done],
            true,
        ),
        (TurnEnd::Failed("no answer".into()), vec![], false),
        (TurnEnd::Interrupted, vec![], false),
        (TurnEnd::Cancelled, vec![], true),
    ];
    for (end, lefts, asleep) in cases {
        let home = TempDir::new().unwrap();
        // Where the daemon looks for a session's mark.
        let root = tempfile::Builder::new()
            .prefix("sessions")
            .rand_bytes(0)
            .tempdir_in(home.path())
            .unwrap();
        let forge = ScriptedForge::new();
        let sessions = Sessions::new(
            Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
            home.path(),
            forge.clone(),
        );
        let session = load(&sessions, &root, Load::Saved).await;
        let named = format!("{end:?}, {lefts:?}");
        let completed = end == TurnEnd::Completed;
        let jobs = &sessions.jobs;
        let turn = |left: Option<Left>| {
            let turn = TurnRecord::starting(/*key*/ None);
            jobs.start_turn(&session.job, turn, CallerContext::ROOT)
                .unwrap();
            if let Some(left) = left {
                let ended = jobs.work_left(&session.job, left).unwrap();
                jobs.branches_read(&session.job, ended);
            }
            jobs.end_turn(
                &session.job,
                end.clone(),
                /*outcome*/ None,
                StarterNotice::Nothing,
                WordChange::Keep,
                WorkLeft::Nothing,
            )
            .unwrap();
        };
        if lefts.is_empty() {
            turn(None);
        }
        for left in lefts {
            turn(Some(left));
        }

        assert_eq!(
            sessions.is_through_with(&session.id).await,
            asleep,
            "{named}"
        );
        if completed {
            forge.set_open(TEST_PULL_REQUEST, &[], &[]);
            let inbox = sessions.pull_requests.inbox(&session.id, root.path());
            let linked = inbox.link(TEST_PULL_REQUEST, LinkOrigin::Agent, LINKED_AT);
            linked.await.unwrap();
            let service = sessions.pull_requests.service();
            service.tick(LINKED_AT + 60_000).await;
            forge.set_merged(TEST_PULL_REQUEST);
            service.tick(unix_ms()).await;
            assert!(sessions.finished_at(&session.id).is_some(), "{named}");
            let through = sessions.is_through_with(&session.id).await;
            assert_eq!(through, asleep, "{named}, merged");
        }
    }
}
