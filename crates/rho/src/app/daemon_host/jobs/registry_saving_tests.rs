use std::{path::PathBuf, sync::Arc, time::Duration};

use futures_util::FutureExt as _;
use pretty_assertions::assert_eq;
use rho_protocol::TurnOutcome;
use tempfile::TempDir;

use crate::{
    app::{
        daemon_host::jobs::{
            JobEvent, JobId, JobRecord, JobRegistry, JobState, JobStore, KeptReport, RegisterError,
            StarterNotice, StoreGate, TurnEnd, TurnEnding, TurnRecord, WordChange, WorkLeft,
        },
        mesh::addressed::Addressed,
        starter_report::{Report, ReportKind},
    },
    daemon::Ending,
};

/// Bounds a wait that fails the test; never the way a test syncs.
const TEST_BUDGET: Duration = Duration::from_secs(10);

fn job(state: JobState) -> JobRecord {
    JobRecord {
        state,
        ..JobRecord::new_session(
            JobId::generate(),
            PathBuf::from("/work"),
            rho_sdk::SessionId::new(),
        )
    }
}

/// Every job of `store`'s next daemon would find, and its title.
fn on_disk(store: &JobStore) -> Vec<(JobId, Option<String>, JobState)> {
    let mut jobs: Vec<_> = store
        .load()
        .unwrap()
        .into_iter()
        .map(|record| (record.id, record.title, record.state))
        .collect();
    jobs.sort_by(|a, b| a.0.cmp(&b.0));
    jobs
}

// Covers: while the disk hangs on one job's record, listing the jobs and
// changing and saving another job go on, and so does the next change of the
// job itself.
// Owner: daemon job registry.
#[tokio::test(flavor = "multi_thread")]
async fn a_stuck_write_holds_up_no_other_job() {
    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    let (gate, gated) = StoreGate::before(store.clone());
    let registry = Arc::new(JobRegistry::open(gated));
    let (stuck, other) = (job(JobState::Idle), job(JobState::Idle));
    let ids = (stuck.id.clone(), other.id.clone());
    registry.register(stuck).unwrap();
    registry.register(other).unwrap();

    let _hanging = gate.hang(Some(&ids.0));
    // Off this thread: with the write under the lock, these never return.
    let changes = tokio::task::spawn_blocking({
        let (registry, ids) = (Arc::clone(&registry), ids.clone());
        move || {
            registry.set_title(&ids.0, "stuck");
            registry.set_title(&ids.1, "saved");
            registry.set_title(&ids.0, "newer");
        }
    });
    let answered = tokio::time::timeout(TEST_BUDGET, async {
        changes.await.unwrap();
        registry.saved(&ids.1).await;
        let registry = Arc::clone(&registry);
        tokio::task::spawn_blocking(move || registry.list())
            .await
            .unwrap()
    })
    .await
    .expect("a stuck write holds up no other job");

    let mut titles: Vec<_> = answered
        .into_iter()
        .map(|record| (record.id, record.title.unwrap()))
        .collect();
    let mut expected = vec![
        (ids.0.clone(), "newer".to_owned()),
        (ids.1.clone(), "saved".to_owned()),
    ];
    titles.sort();
    expected.sort();
    assert_eq!(titles, expected);
    assert!(on_disk(&store).contains(&(ids.1, Some("saved".into()), JobState::Idle)));
}

/// What of a job is on its way to disk when its session is deleted.
#[derive(Clone, Copy, Debug)]
enum OnItsWay {
    AWrite,
    AWriteAndOneBehindIt,
    /// Its turn's end, which the turn records only after the delete.
    AnEnd,
}

// Covers: a session deleted while the disk hangs on its job is gone from the
// job list at once, which the disk doesn't hold up, nor the daemon's status
// or another session's hiding and showing; no write brings the job back, for
// this daemon or a later one, and the delete waits for that.
// Owner: daemon job registry.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_deleted_during_a_write_stays_deleted() {
    use OnItsWay::{AWrite, AWriteAndOneBehindIt, AnEnd};
    for on_its_way in [AWrite, AWriteAndOneBehindIt, AnEnd] {
        let home = TempDir::new().unwrap();
        let store = JobStore::open(home.path()).unwrap();
        let (gate, gated) = StoreGate::before(store.clone());
        let registry = Arc::new(JobRegistry::open(gated));
        let (deleted, other) = (job(JobState::Running), job(JobState::Idle));
        let [id, other_id] = [&deleted, &other].map(|job| job.id.clone());
        let [session, away] = [&deleted, &other].map(|job| job.subject.session().unwrap().clone());
        registry.register(deleted).unwrap();
        registry.register(other).unwrap();

        let hanging = gate.hang(None);
        let end = TurnEnd::Completed;
        let ending = match on_its_way {
            AnEnd => Some(registry.end_ahead(&id, &end, /*ending*/ None)),
            AWrite | AWriteAndOneBehindIt => {
                registry.set_title(&id, "on its way");
                None
            }
        };
        gate.reached_by(&id).await;
        if let AWriteAndOneBehindIt = on_its_way {
            registry.set_title(&id, "behind it");
        }
        // Off this thread: with the disk waited for under the lock, it never
        // returns.
        let (meanwhile_sent, meanwhile) = tokio::sync::oneshot::channel();
        let deleting = tokio::task::spawn_blocking({
            let registry = Arc::clone(&registry);
            move || {
                let mut forgotten = Box::pin(registry.forget_session(&session));
                registry.files_away(&away);
                let hidden = registry.listed().len();
                registry.files_back(&away);
                let left: Vec<_> = registry.listed().into_iter().map(|job| job.id).collect();
                registry.in_progress();
                let waits = forgotten.as_mut().now_or_never().is_none();
                meanwhile_sent.send((left, hidden, waits)).unwrap();
                tokio::runtime::Handle::current().block_on(forgotten)
            }
        });
        let meanwhile = tokio::time::timeout(TEST_BUDGET, meanwhile)
            .await
            .expect("the disk holds up no delete, list or count")
            .unwrap();
        // The turn ends while its job is on its way out.
        registry.record(&id, JobEvent::TurnEnded(end)).unwrap();
        drop(hanging);
        tokio::time::timeout(TEST_BUDGET, async {
            deleting.await.unwrap().unwrap();
            if let Some(ending) = ending {
                ending.await;
            }
        })
        .await
        .expect("nobody waits for a change that went");
        // Hiding and showing the other job queued its write.
        registry.saved(&other_id).await;
        let after: Vec<_> = on_disk(&store).into_iter().map(|job| job.0).collect();
        registry.flush().await;
        let later: Vec<_> = JobRegistry::open(store).list();
        let later: Vec<_> = later.into_iter().map(|job| job.id).collect();

        let kept = vec![other_id];
        assert_eq!(
            (meanwhile, after, later),
            ((kept.clone(), 0, true), kept.clone(), kept),
            "{on_its_way:?}"
        );
    }
}

// Covers: a job whose file cannot be written is not added, and leaves no
// file, and says so to the caller; a job already listed goes on in memory
// when its write fails, its worktree's removal reporting the error, and its
// next change is written once the disk works again.
// Owner: daemon job registry.
#[tokio::test]
async fn a_failed_write_refuses_a_new_job_and_not_a_listed_one() {
    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    let (gate, gated) = StoreGate::before(store.clone());
    let registry = JobRegistry::open(gated);
    let listed = job(JobState::Idle);
    let id = listed.id.clone();
    registry.register(listed).unwrap();

    gate.fail();
    let refused = [
        registry.register(job(JobState::Idle)),
        registry.prepare(job(JobState::Idle)).await.map(|_| ()),
    ]
    .map(|refused| matches!(refused, Err(RegisterError::Io(_))));
    registry.set_title(&id, "unsaved");
    registry.saved(&id).await;
    let removal = registry.set_worktree_removed(&id, None).await;
    let titles: Vec<_> = registry.list().into_iter().map(|job| job.title).collect();
    let before = on_disk(&store);
    gate.mend();
    registry.record(&id, JobEvent::TurnStarted).unwrap();
    registry.flush().await;

    assert_eq!(
        (refused, removal.is_err(), titles, before, on_disk(&store)),
        (
            [true, true],
            true,
            vec![Some("unsaved".to_owned())],
            vec![(id.clone(), None, JobState::Idle)],
            vec![(id, Some("unsaved".to_owned()), JobState::Running)],
        )
    );
}

// Covers: a job written but not listed yet leaves no file once its caller
// gives it up or the registry, closed first, refuses to list it.
// Owner: daemon job registry.
#[tokio::test]
async fn a_job_never_listed_leaves_no_file() {
    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    let registry = JobRegistry::open(store.clone());

    let given_up = registry.prepare(job(JobState::Idle)).await.unwrap();
    let outlived = registry.prepare(job(JobState::Idle)).await.unwrap();
    let written = on_disk(&store).len();
    drop(given_up);
    registry.flush().await;
    let kept = on_disk(&store).len();
    registry.close();
    let refused = matches!(registry.add(outlived), Err(RegisterError::Closed));
    registry.flush().await;
    let closed = on_disk(&store).len();

    assert_eq!((written, kept, closed, refused), (2, 1, 0, true));
    assert_eq!(registry.list(), Vec::new());
}

// Covers: a turn's end written ahead is on disk while the job still says it
// runs, so clients told of the end after it find a later daemon knows it;
// one the daemon's stop interrupts is not written ahead.
// Owner: daemon job registry.
#[tokio::test]
async fn an_end_written_ahead_is_on_disk_before_the_job_ends() {
    let cases = [
        (TurnEnd::Completed, JobState::Ended(TurnEnd::Completed)),
        (TurnEnd::Interrupted, JobState::Running),
    ];
    for (end, expected) in cases {
        let home = TempDir::new().unwrap();
        let store = JobStore::open(home.path()).unwrap();
        let registry = JobRegistry::open(store.clone());
        let running = job(JobState::Running);
        let id = running.id.clone();
        registry.register(running).unwrap();

        registry.end_ahead(&id, &end, /*ending*/ None).await;

        assert_eq!(
            (registry.get(&id).unwrap().state, on_disk(&store)),
            (JobState::Running, vec![(id, None, expected)])
        );
    }
}

/// What happens to a job while its turn's end is on its way to disk.
#[derive(Clone, Copy, Debug)]
enum Meanwhile {
    Renamed,
    /// The daemon stops, to end or, for `Ending::Restart`, to start anew.
    Stopped(Ending),
}

/// What a later daemon finds of a job whose turn ended.
#[derive(Debug, PartialEq)]
struct Found {
    state: JobState,
    title: Option<String>,
    outcome: Option<TurnOutcome>,
    reports: Vec<KeptReport>,
    /// Whether it still owes its starter the turn's end.
    owes_starter: bool,
}

// Covers: once a turn's end is on its way to disk, a rename and the daemon's
// stop leave that end there, for a run as for a session's turn, with the
// answer, the reports, each once, and what the turn owes its starter; the
// job stays in the turn until it records the end, unless the daemon stops;
// and a restart in place does not continue the turn that ended.
// Owner: daemon job registry.
#[tokio::test]
async fn an_end_on_its_way_to_disk_is_never_written_over() {
    use Meanwhile::{Renamed, Stopped};
    let stop = rho_protocol::AnswerStop::EndTurn;
    let outcome = TurnOutcome::Answered {
        text: "all done".into(),
        stop,
    };
    let starter = Addressed::Here(rho_sdk::SessionId::new());
    let report = Report::new(ReportKind::Done, "all done".into(), stop);
    let reports = KeptReport::to(&starter, vec![report.clone()]);
    let ended = JobState::Ended(TurnEnd::Completed);
    let session = JobRecord {
        turn: Some(TurnRecord {
            began: true,
            continues_after_restart: true,
            starter: Some(starter.clone()),
            ..TurnRecord::starting(/*key*/ None)
        }),
        ..job(JobState::Running)
    };
    let run = JobRecord {
        state: JobState::Running,
        ..JobRecord::new_subagent(
            JobId::generate(),
            PathBuf::from("/work"),
            /*session*/ None,
            "run".into(),
            /*worktree*/ None,
        )
    };
    let cases = [
        (&session, Renamed),
        (&session, Stopped(Ending::Restart)),
        (&run, Renamed),
        (&run, Stopped(Ending::Stop)),
    ];
    for (record, meanwhile) in cases {
        let of_session = record.turn.is_some();
        let case = format!("{meanwhile:?}, of a session: {of_session}");
        let home = TempDir::new().unwrap();
        let store = JobStore::open(home.path()).unwrap();
        let (gate, gated) = StoreGate::before(store.clone());
        let registry = JobRegistry::open(gated);
        let id = record.id.clone();
        registry.register(record.clone()).unwrap();
        let ending = of_session.then(|| TurnEnding {
            outcome: Some(outcome.clone()),
            reports: reports.clone(),
            starter: StarterNotice::Owed,
            word: WordChange::Reported,
            left: WorkLeft::Nothing,
        });

        let hanging = gate.hang(None);
        let ahead = registry.end_ahead(&id, &TurnEnd::Completed, ending);
        gate.reached_by(&id).await;
        match meanwhile {
            Renamed => registry.set_title(&id, "renamed"),
            Stopped(ending) => {
                registry.stopping_for(ending);
                registry.close();
            }
        }
        let state = registry.get(&id).unwrap().state;
        if of_session {
            registry.keep_reports(&id, &starter, vec![report.clone()]);
        }
        drop(hanging);
        tokio::time::timeout(TEST_BUDGET, async {
            ahead.await;
            registry.flush().await;
        })
        .await
        .expect("the disk works again");
        // As a daemon that dies now leaves it.
        let later = JobRegistry::open(store);
        let continued = later.take_restart_interrupted();
        let found = later.get(&id).unwrap();

        let (title, in_memory) = match meanwhile {
            Renamed => (Some("renamed".to_owned()), JobState::Running),
            Stopped(_) => (None, ended.clone()),
        };
        assert_eq!((state, continued), (in_memory, Vec::new()), "{case}");
        assert_eq!(
            Found {
                state: found.state,
                title: found.title,
                outcome: found.outcome,
                reports: found.reports,
                owes_starter: found.turn.is_some_and(|turn| turn.starter.is_some()),
            },
            Found {
                state: ended.clone(),
                title,
                outcome: of_session.then(|| outcome.clone()),
                reports: if of_session {
                    reports.clone()
                } else {
                    Vec::new()
                },
                owes_starter: of_session,
            },
            "{case}"
        );
    }
}

// Covers: a session's next input request id is on disk by the time the
// call that saves it returns, since clients learn the request right after.
// Owner: daemon job registry.
#[test]
fn an_input_requests_id_is_on_disk_before_clients_learn_it() {
    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    let registry = JobRegistry::open(store.clone());
    let job = job(JobState::Running);
    let id = job.id.clone();
    registry.register(job).unwrap();
    let next = rho_protocol::InputRequestId(3);

    registry.set_next_input_request(&id, next);

    let saved: Vec<_> = store
        .load()
        .unwrap()
        .into_iter()
        .map(|record| record.next_input_request)
        .collect();
    assert_eq!(saved, vec![next]);
}
