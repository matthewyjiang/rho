use std::{sync::Arc, time::Duration};

use futures_util::poll;
use pretty_assertions::assert_eq;
use rho_protocol::{ClientEnvironment, SessionAttachParams, SessionAttachQuery, SessionSetup};
use tempfile::TempDir;
use tokio::{sync::watch, time::timeout};

use super::SessionJobRecord;
use crate::app::{
    daemon_host::{
        job_feed,
        jobs::{JobRegistry, JobState, JobStore, StoreGate, TurnEnd},
        sessions::{
            prompt_keys::{PromptMessage, SentBefore},
            test_sessions::{load, opened_unadded, Load},
            FirstTurn, PromptStart, Sessions,
        },
        wire::session_to_wire,
    },
    pull_requests::ScriptedForge,
    session_runtime::HangUntilCancel,
};
use crate::daemon::Ending;

/// Bounds a wait that fails the test; never the way a test syncs.
const TEST_BUDGET: Duration = Duration::from_secs(10);

// Covers: while the disk hangs on the records of a session being added and
// of a loaded session's change, `rho/job/list`, which takes the loaded
// sessions and their feeds, still answers, without the job nobody recorded;
// the session is added once the disk takes its record.
// Owner: daemon session add.
#[tokio::test(flavor = "multi_thread")]
async fn a_stuck_disk_holds_up_no_job_list() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (gate, store) = StoreGate::before(JobStore::open(home.path()).unwrap());
    let jobs = Arc::new(JobRegistry::open(store));
    let forge = ScriptedForge::new();
    let sessions = Arc::new(Sessions::new(Arc::clone(&jobs), home.path(), forge));
    let loaded = load(&sessions, &root, Load::Busy).await;
    let provider = Arc::new(HangUntilCancel);
    let (record, opened) = opened_unadded(
        &sessions,
        &root,
        Load::Saved,
        provider,
        /*parent*/ None,
    )
    .await;
    let new = record.id.clone();
    let states = |sessions: &Arc<Sessions>, jobs: &Arc<JobRegistry>| {
        let (sessions, jobs) = (Arc::clone(sessions), Arc::clone(jobs));
        // Off this thread: with a write under a lock it takes, it never
        // returns.
        let list = tokio::task::spawn_blocking(move || {
            let jobs = job_feed::list(&jobs, &sessions).jobs;
            jobs.into_iter().map(|job| job.id).collect::<Vec<_>>()
        });
        async move { timeout(TEST_BUDGET, list).await.map(Result::unwrap) }
    };

    let hanging = gate.hang(None);
    let adding = tokio::spawn({
        let sessions = Arc::clone(&sessions);
        async move {
            let job = SessionJobRecord::Register(record);
            sessions.add(job, opened, FirstTurn::Daemon).await.map(drop)
        }
    });
    gate.reached_by(&new).await;
    let moving = tokio::task::spawn_blocking({
        let loaded = Arc::clone(&loaded);
        move || loaded.retitle("moved".into())
    });
    gate.reached_by(&loaded.job).await;
    let meanwhile = states(&sessions, &jobs).await;
    drop(hanging);
    moving.await.unwrap();
    adding.await.unwrap().unwrap();
    let after = states(&sessions, &jobs).await;

    let mut both = vec![(&loaded.job).into(), (&new).into()];
    both.sort_by_key(|id: &rho_protocol::JobId| format!("{id:?}"));
    let after = after.map(|mut ids| {
        ids.sort_by_key(|id| format!("{id:?}"));
        ids
    });
    assert_eq!(
        (meanwhile, after),
        (Ok(vec![(&loaded.job).into()]), Ok(both))
    );
}

// Covers: a prompt whose turn began is answered only once the job's record
// is on disk, so a daemon killed right after the answer knows the prompt.
// Owner: daemon session turn start.
#[tokio::test]
async fn a_prompt_is_answered_once_its_turn_is_on_disk() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (gate, store) = StoreGate::before(JobStore::open(home.path()).unwrap());
    let jobs = Arc::new(JobRegistry::open(store));
    let sessions = Sessions::new(Arc::clone(&jobs), home.path(), ScriptedForge::new());
    let session = load(&sessions, &root, Load::Busy).await;
    let turn = jobs.get(&session.job).unwrap().turn.unwrap().id;
    let (_started, start) = watch::channel(PromptStart::Began);
    let sent = SentBefore {
        id: turn.clone(),
        start,
        message: PromptMessage::default(),
    };

    let hanging = gate.hang(None);
    jobs.turn_began(&session.job, &turn, /*message*/ None);
    let answer = sessions.answer_prompt(&session.job, sent, /*sent_again*/ false);
    tokio::pin!(answer);
    let while_stuck = poll!(answer.as_mut()).is_pending();
    drop(hanging);
    let answered = timeout(TEST_BUDGET, answer)
        .await
        .expect("the disk works again")
        .map(|answer| answer.response.turn);

    assert_eq!((while_stuck, answered.unwrap()), (true, turn));
    assert_eq!(jobs.get(&session.job).unwrap().state, JobState::Running);
}

// Covers: an attach is answered only once what a reopen recorded of its
// session's job, as how the session opened, is on disk.
// Owner: daemon session attach.
#[tokio::test]
async fn an_attach_is_answered_once_the_sessions_job_is_on_disk() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (gate, store) = StoreGate::before(JobStore::open(home.path()).unwrap());
    let jobs = Arc::new(JobRegistry::open(store));
    let sessions = Sessions::new(Arc::clone(&jobs), home.path(), ScriptedForge::new());
    let session = load(&sessions, &root, Load::Saved).await;

    let hanging = gate.hang(None);
    jobs.set_title(&session.job, "reopened");
    let attach = sessions.attach(SessionAttachQuery::new(SessionAttachParams {
        session: session_to_wire(session.id.clone()),
        after: None,
        environment: ClientEnvironment::default(),
        setup: SessionSetup::default(),
    }));
    tokio::pin!(attach);
    let answered = poll!(attach.as_mut()).is_ready();
    // It got as far as its answer.
    let followed = session.feed.followed();
    drop(hanging);
    timeout(TEST_BUDGET, attach)
        .await
        .expect("the disk works again")
        .unwrap();

    assert_eq!((followed, answered), (true, false));
}

// Covers: the daemon's stop ends only once the turns it interrupted are on
// disk as interrupted, since the process ends or starts anew right after.
// Owner: daemon session stop.
#[tokio::test]
async fn a_stop_waits_for_the_records_it_leaves() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let store = JobStore::open(home.path()).unwrap();
    let (gate, gated) = StoreGate::before(store.clone());
    let jobs = Arc::new(JobRegistry::open(gated));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let sessions = Arc::new(sessions);
    let job = load(&sessions, &root, Load::Busy).await.job.clone();
    sessions.jobs.flush().await;

    let hanging = gate.hang(None);
    let stop = tokio::spawn({
        let sessions = Arc::clone(&sessions);
        async move {
            sessions
                .stop(Ending::Stop, tokio::time::Instant::now())
                .await
        }
    });
    // On this one-thread runtime, a stop that waits for nothing after it
    // queued the record has ended by now.
    gate.reached_by(&job).await;
    let ended_early = stop.is_finished();
    drop(hanging);
    timeout(TEST_BUDGET, stop)
        .await
        .expect("the disk works again")
        .unwrap();
    let states: Vec<_> = (store.load().unwrap().into_iter())
        .map(|record| record.state)
        .collect();

    assert_eq!(
        (ended_early, states),
        (false, vec![JobState::Ended(TurnEnd::Interrupted)])
    );
}

// Covers: the daemon's stop, which has seconds for all of it, forgets its
// unsaved sessions side by side: one that waits for each removal in turn
// runs out of time on a slow disk, and leaves the folders made for them.
// Owner: daemon session stop.
#[tokio::test]
async fn a_stop_removes_the_jobs_of_unsaved_sessions_side_by_side() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (gate, store) = StoreGate::before(JobStore::open(home.path()).unwrap());
    let jobs = Arc::new(JobRegistry::open(store));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let mut unsaved = Vec::new();
    for _ in 0..3 {
        let session = load(&sessions, &root, Load::Unsaved).await;
        unsaved.push(session.job.clone());
    }
    sessions.jobs.flush().await;

    let hanging = gate.hang(None);
    let stop = sessions.stop(Ending::Stop, tokio::time::Instant::now());
    let removals = async {
        for job in &unsaved {
            gate.reached_by(job).await;
        }
        drop(hanging);
    };
    let (drained, ()) = tokio::join!(stop, removals);

    assert_eq!((drained, sessions.jobs.list()), (true, Vec::new()));
}
