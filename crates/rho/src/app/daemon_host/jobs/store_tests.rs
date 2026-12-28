use std::{
    fs,
    path::PathBuf,
    sync::{mpsc, Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{Disk, JobStore};
use crate::app::{
    daemon_host::jobs::{
        HeldBy, JobEvent, JobId, JobRecord, JobRegistry, JobState, OwedWord, QuestionState,
        RegisterError, SavedQuestion, SentSteer, TurnEnd, TurnRecord, Word,
    },
    mesh::addressed::{here, Addressed},
};
use crate::caller_context::CallerContext;

fn record(state: JobState) -> JobRecord {
    JobRecord {
        state,
        ..JobRecord::new_session(
            JobId::generate(),
            PathBuf::from("/work/workspace"),
            rho_sdk::SessionId::new(),
        )
    }
}

fn sorted(mut records: Vec<JobRecord>) -> Vec<JobRecord> {
    records.sort_by(|a, b| a.id.cmp(&b.id));
    records
}

// Covers: a record written and loaded back is the same record, the keyed
// steers of its turn among it, rewriting a record replaces it rather than
// adding a second, a removed record is gone and removing it again succeeds.
// Owner: daemon job store.
#[test]
fn records_round_trip_and_rewrites_replace_them() {
    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    let failed = record(JobState::Ended(TurnEnd::Failed(
        "provider refused the request".into(),
    )));
    let mut running = record(JobState::Running);
    running.turn = Some(TurnRecord {
        steer_keys: vec![SentSteer {
            digest: serde_json::from_value(serde_json::json!("digest")).unwrap(),
            steer: rho_protocol::SteerId::new("steer"),
        }],
        ..TurnRecord::starting(/*key*/ None)
    });
    store.write(&failed).unwrap();
    store.write(&running).unwrap();
    running.state = JobState::WaitingForInput;
    store.write(&running).unwrap();
    let removed = record(JobState::Idle);
    store.write(&removed).unwrap();
    store.remove(&removed.id);
    store.saved(&removed.id).unwrap();
    store.remove(&removed.id);
    store.saved(&removed.id).unwrap();

    assert_eq!(sorted(store.load().unwrap()), sorted(vec![failed, running]));
}

// Covers: files that are not a record named for its own id (not JSON, not a
// record, named for another job) are skipped without hiding the valid
// records, and files that are not record files at all (an interrupted
// write's temp file, a stray note) are ignored; a new store holds no
// records.
// Owner: daemon job store.
#[test]
fn unreadable_record_files_are_skipped() {
    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    assert_eq!(store.load().unwrap(), Vec::new());

    let kept = record(JobState::Ended(TurnEnd::Completed));
    store.write(&kept).unwrap();
    let dir = home.path().join("jobs");
    let misnamed = serde_json::to_vec(&record(JobState::Idle)).unwrap();
    for (name, contents) in [
        (
            format!("{}.json", JobId::generate()),
            b"{ not json".to_vec(),
        ),
        (
            format!("{}.json", JobId::generate()),
            b"{\"id\": 3}".to_vec(),
        ),
        (format!("{}.json", JobId::generate()), misnamed),
        ("not-a-job.json".to_owned(), b"{}".to_vec()),
        (format!(".{}.json.0123.tmp", kept.id), b"{".to_vec()),
        ("notes.txt".to_owned(), b"hello".to_vec()),
    ] {
        fs::write(dir.join(name), contents).unwrap();
    }

    assert_eq!(store.load().unwrap(), vec![kept]);
}

// Covers: a subagent run's worktree, kept on its subject, loads back there
// and not as the record's own `worktree`, which only a session job's
// worktree is: one the daemon owns, prunes, and restores; and a run its
// parent's agent runtime started loads back as one, so a restart keeps its
// role, while Rho's run, whose record leaves `started_by` out as records
// before it did, loads back as Rho's.
// Owner: daemon job store.
#[test]
fn a_subagent_runs_worktree_and_starter_load_back_as_its_own() {
    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    let worktree = rho_protocol::SessionWorktree {
        branch: "rho/run".into(),
        path: PathBuf::from("/home/.rho/worktrees/run"),
        origin: PathBuf::from("/work/repository"),
    };
    let run = JobRecord::new_subagent(
        JobId::generate(),
        PathBuf::from("/home/.rho/worktrees/run"),
        /*session*/ None,
        "run".into(),
        Some(worktree),
    );
    let runtime_child = JobRecord::new_runtime_child(
        JobId::generate(),
        PathBuf::from("/work"),
        Some(rho_sdk::SessionId::new()),
        "child".into(),
    );
    store.write(&run).unwrap();
    store.write(&runtime_child).unwrap();

    assert_eq!(
        sorted(store.load().unwrap()),
        sorted(vec![run, runtime_child])
    );
}

// Covers: a record names this daemon's sessions by bare id, as records did
// before machines could be linked: a file an earlier rho wrote loads with
// each starter, reporter and question holder as this daemon's session, and
// the file this rho writes back is the same, so an earlier rho reads it too.
// A session of another machine keeps its whole address. A miss loses a
// starter's notice, a reporting session's word or a question's holder
// across an upgrade or a downgrade.
// Owner: daemon job store.
#[test]
fn records_name_this_daemons_sessions_by_bare_id_and_another_machines_by_address() {
    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    let id = JobId::generate();
    let earlier = serde_json::json!({
        "id": id,
        "kind": "session",
        "session": "worker",
        "state": "idle",
        "workspace": "/work",
        "parent": null,
        "created_at": 1,
        "updated_at": 2,
        "turn": { "id": "turn", "began": true, "starter": "lead" },
        "word": { "starter": "lead", "word": "working" },
        "reports_to": "lead",
        "questions": [{
            "id": "question",
            "arguments": {},
            "ask": "Which color?",
            "state": "open",
            "held_by": { "session": "lead", "passed_by": "worker" },
        }],
    });
    let path = home.path().join("jobs").join(format!("{id}.json"));
    fs::write(&path, serde_json::to_vec(&earlier).unwrap()).unwrap();
    let mut expected = JobRecord::new_session(
        id,
        PathBuf::from("/work"),
        rho_sdk::SessionId::from_string("worker").unwrap(),
    );
    expected.created_at = 1;
    expected.updated_at = 2;
    expected.turn = Some(TurnRecord {
        id: rho_protocol::TurnId::new("turn"),
        began: true,
        starter: Some(here("lead")),
        ..TurnRecord::starting(/*key*/ None)
    });
    expected.word = Some(OwedWord {
        starter: here("lead"),
        word: Word::Working,
    });
    expected.reports_to = Some(here("lead"));
    expected.questions = vec![SavedQuestion {
        id: serde_json::from_value(serde_json::json!("question")).unwrap(),
        arguments: serde_json::json!({}),
        ask: "Which color?".into(),
        state: QuestionState::Open {
            held_by: Some(HeldBy {
                session: here("lead"),
                passed_by: Some(here("worker")),
            }),
        },
    }];

    let loaded = store.load().unwrap();
    store.write(&expected).unwrap();
    let written: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut elsewhere = expected.clone();
    let mac = rho_protocol::DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap();
    elsewhere.reports_to = Some(Addressed::There(rho_protocol::SessionAddress::new(
        mac,
        rho_protocol::SessionId::new("lead"),
    )));
    store.write(&elsewhere).unwrap();

    assert_eq!(
        (loaded, written, store.load().unwrap()),
        (vec![expected], earlier, vec![elsewhere])
    );
}

// Covers: while the disk answers nothing, a job moves, is added and is listed,
// and only who asks whether it is saved waits. A write under the registry's
// lock would hold up every one of them.
// Owner: daemon job registry.
#[test]
fn a_disk_that_hangs_holds_up_no_job() {
    let home = TempDir::new().unwrap();
    let mut store = JobStore::open(home.path()).unwrap();
    // The queue of a store whose thread never runs: a disk that hangs.
    let disk = Arc::new(Disk::at(home.path().join("jobs")));
    store.disk = Arc::clone(&disk);
    let (saved, waited) = mpsc::channel();
    let waiting = store.clone();
    let (done, moved) = mpsc::channel();
    std::thread::spawn(move || {
        let jobs = JobRegistry::open(store);
        let record = record(JobState::Idle);
        let id = record.id.clone();
        jobs.add(record).unwrap();
        jobs.start_turn(&id, TurnRecord::starting(/*key*/ None), CallerContext::ROOT)
            .unwrap();
        jobs.record(&id, JobEvent::InputOpened).unwrap();
        done.send((id.clone(), jobs.list()[0].state.clone()))
            .unwrap();
        saved.send(waiting.saved(&id).is_ok()).unwrap();
    });

    let (id, state) = moved.recv_timeout(Duration::from_secs(30)).unwrap();
    let early = waited.try_recv();
    assert!(disk.queue().waiting.contains_key(&id));
    while disk.write_waiting() && !disk.queue().waiting.is_empty() {}

    assert_eq!(state, JobState::WaitingForInput);
    assert_eq!(early, Err(mpsc::TryRecvError::Empty));
    assert_eq!(waited.recv_timeout(Duration::from_secs(30)), Ok(true));
}

// Covers: a new job whose file can't be written is refused and not listed,
// and a change that can't be written still applies and is written with the
// job's next one. A file in the way of the record's makes the write fail.
// Owner: daemon job registry.
#[test]
fn a_new_job_that_cannot_be_saved_is_refused_and_a_change_is_not() {
    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    let jobs = JobRegistry::open(store.clone());
    let path = |id: &JobId| {
        home.path()
            .join("jobs")
            .join(format!("{}.json", id.as_str()))
    };
    let (refused, kept) = (record(JobState::Idle), record(JobState::Idle));
    let id = kept.id.clone();
    jobs.register(kept).unwrap();
    for blocked in [&refused.id, &id] {
        let _ = fs::remove_file(path(blocked));
        fs::create_dir_all(path(blocked).join("in the way")).unwrap();
    }

    let added = jobs.register(refused);
    jobs.start_turn(&id, TurnRecord::starting(/*key*/ None), CallerContext::ROOT)
        .unwrap();
    let failed = store.saved(&id);
    fs::remove_dir_all(path(&id)).unwrap();
    jobs.record(&id, JobEvent::InputOpened).unwrap();

    assert!(matches!(added, Err(RegisterError::Io(_))));
    assert!(failed.is_err());
    store.saved(&id).unwrap();
    let states: Vec<_> = jobs.list().into_iter().map(|job| job.state).collect();
    assert_eq!(states, [JobState::WaitingForInput]);
    let on_disk = store.load().unwrap();
    assert_eq!(on_disk.len(), 1);
    assert_eq!(on_disk[0].state, JobState::WaitingForInput);
}

/// Says as each flush of a record begins, and holds it until the sender it
/// gives is dropped.
fn hold_flushes(store: &JobStore) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (began, begins) = mpsc::channel();
    let (release, held) = mpsc::channel::<()>();
    let held = Mutex::new(held);
    let began = Mutex::new(began);
    store.on_flush(move || {
        let _ = began.lock().unwrap().send(());
        let _ = held.lock().unwrap().recv();
    });
    (begins, release)
}

// Covers: a stop waits for the flush of each record in turn, so that it takes
// longer the more turns are under way.
// Owner: daemon job store.
#[test]
fn records_that_wait_together_are_flushed_side_by_side() {
    const RECORDS: usize = 20;
    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    let (begins, release) = hold_flushes(&store);
    store.change(&record(JobState::Idle));
    begins.recv_timeout(Duration::from_secs(30)).unwrap();
    let inside = Arc::new((Mutex::new(0), Condvar::new()));
    let together = Arc::clone(&inside);
    // Each goes on once all are in one: never, one after the other.
    store.on_flush(move || {
        let (count, more) = &*together;
        let mut count = count.lock().unwrap();
        *count += 1;
        more.notify_all();
        let all = |count: &mut usize| *count < RECORDS;
        drop(
            more.wait_timeout_while(count, Duration::from_secs(10), all)
                .unwrap(),
        );
    });

    for _ in 0..RECORDS {
        store.change(&record(JobState::Running));
    }
    drop(release);
    let (count, more) = &*inside;
    let (inside, waited) = more
        .wait_timeout_while(count.lock().unwrap(), Duration::from_secs(5), |count| {
            *count < RECORDS
        })
        .unwrap();

    drop(inside);
    assert!(!waited.timed_out(), "they wait for each other's flush");
    store.all_saved();
    assert_eq!(store.load().unwrap().len(), RECORDS + 1);
}

// Covers: with a disk that hangs, a stop waits for good, or ends its wait with
// a record missing or stale for the next daemon, which then continues no turn
// of it; or a flush that ends later puts the older record back.
// Owner: daemon job store.
#[test]
fn a_stop_out_of_time_leaves_every_record_to_the_next_daemon() {
    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    let mut flushing = record(JobState::Idle);
    let removed = record(JobState::Idle);
    store.write(&removed).unwrap();
    let (begins, release) = hold_flushes(&store);
    store.change(&flushing);
    begins.recv_timeout(Duration::from_secs(30)).unwrap();
    let unchanged = flushing.clone();
    let next = || {
        let found = JobStore::open(home.path()).unwrap().load().unwrap();
        sorted(found)
    };

    store.limit_waits(Instant::now());
    store.all_saved();
    let in_flight = next();
    flushing.state = JobState::Ended(TurnEnd::Interrupted);
    let waits = record(JobState::Ended(TurnEnd::Interrupted));
    store.change(&flushing);
    store.change(&waits);
    store.remove(&removed.id);
    // The stop's own limit, after one that ran out while requests ended.
    store.limit_waits(Instant::now() + Duration::from_secs(3600));
    let (done, ends) = mpsc::channel();
    let waiting = store.clone();
    std::thread::spawn(move || {
        waiting.all_saved();
        drop(waiting);
        done.send(()).unwrap();
    });
    ends.recv_timeout(Duration::from_secs(30)).unwrap();
    let all = next();
    let writer = Arc::downgrade(&store.disk);
    drop(store);
    drop(release);
    while writer.strong_count() > 0 {
        std::thread::yield_now();
    }

    assert_eq!(in_flight, sorted(vec![unchanged, removed]));
    let expected = sorted(vec![flushing, waits]);
    assert_eq!(all, expected);
    assert_eq!(next(), expected);
}

// Covers: what a killed daemon had staged stays on disk for good, with the
// text of a session that is deleted later; or one that can't be deleted keeps
// every later daemon from starting.
// Owner: daemon job store.
#[test]
fn a_write_cut_off_leaves_no_file_to_the_next_daemon() {
    let home = TempDir::new().unwrap();
    let saved = record(JobState::Idle);
    JobStore::open(home.path()).unwrap().write(&saved).unwrap();
    let staged = format!(".rho-{}.tmp", uuid::Uuid::new_v4());
    let staged = home.path().join("jobs").join(staged);
    fs::write(&staged, "text").unwrap();
    let undeletable = format!(".rho-{}.tmp", uuid::Uuid::new_v4());
    fs::create_dir(home.path().join("jobs").join(undeletable)).unwrap();

    let store = JobStore::open(home.path()).unwrap();

    assert_eq!(
        (staged.exists(), store.load().unwrap()),
        (false, vec![saved])
    );
}
