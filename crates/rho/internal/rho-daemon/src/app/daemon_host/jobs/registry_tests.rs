use std::{collections::HashMap, path::PathBuf};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{
    JobRegistry, RegisterError, RunsUnder, SessionJob, StartTurnError, StarterNotice, WordChange,
    WorkLeft,
};
use crate::app::daemon_host::jobs::{
    Admission, JobEvent, JobId, JobRecord, JobState, JobStore, Presence, Removed, RemovedInFolder,
    RemovedWorktree, TurnEnd, TurnRecord,
};
use rho_sessions::app::session_address::Addressed;

fn states(records: Vec<JobRecord>) -> Vec<(JobId, JobState)> {
    let mut states: Vec<_> = records
        .into_iter()
        .map(|record| (record.id, record.state))
        .collect();
    states.sort_by(|a, b| a.0.cmp(&b.0));
    states
}

// Covers: a job refused before it was added, or whose deleted session's
// worktree is gone, is off the disk before anyone is told. A daemon killed
// right then would list a session that never was, or keep the record.
// Owner: daemon job registry.
#[test]
fn a_job_that_goes_is_waited_for() {
    let goes: [fn(&JobRegistry, &JobId); 2] = [
        JobRegistry::forget_unadded,
        JobRegistry::forget_without_worktree,
    ];
    for (goes, added) in goes.into_iter().zip([false, true]) {
        let home = TempDir::new().unwrap();
        let store = JobStore::open(home.path()).unwrap();
        let registry = JobRegistry::open(store.clone());
        let record = JobRecord {
            presence: Presence::Deleted,
            ..JobRecord::new_session(
                JobId::generate(),
                PathBuf::from("/work"),
                rho_sdk::SessionId::new(),
            )
        };
        let id = record.id.clone();
        registry.save_new(&record).unwrap();
        if added {
            registry.add(record).unwrap();
        }
        let (told, waited) = std::sync::mpsc::channel();
        registry.on_wait(move |id| told.send(id.clone()).unwrap());

        goes(&registry, &id);

        assert_eq!(waited.try_iter().collect::<Vec<_>>(), [id]);
        assert_eq!((registry.list(), store.load().unwrap()), (vec![], vec![]));
    }
}

// Covers: a daemon that starts over its predecessor's records lists every
// one, records each job that was queued, running, or waiting for input as
// interrupted, on disk as well as in memory, and leaves every other state
// as it was.
// Owner: daemon job registry startup.
#[test]
fn startup_interrupts_the_turns_a_dead_daemon_left_open() {
    use JobState::{Ended, Idle, Queued, Running, WaitingForInput};
    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    let failed = Ended(TurnEnd::Failed("provider refused the request".into()));
    let cases = [
        (Idle, Idle),
        (Queued, Ended(TurnEnd::Interrupted)),
        (Running, Ended(TurnEnd::Interrupted)),
        (WaitingForInput, Ended(TurnEnd::Interrupted)),
        (Ended(TurnEnd::Completed), Ended(TurnEnd::Completed)),
        (failed.clone(), failed),
        (Ended(TurnEnd::Cancelled), Ended(TurnEnd::Cancelled)),
        (Ended(TurnEnd::Interrupted), Ended(TurnEnd::Interrupted)),
    ];
    let mut expected = Vec::new();
    for (saved, after) in cases {
        let record = JobRecord {
            state: saved,
            ..JobRecord::new_session(
                JobId::generate(),
                PathBuf::from("/work"),
                rho_sdk::SessionId::new(),
            )
        };
        expected.push((record.id.clone(), after));
        store.write(&record).unwrap();
    }
    expected.sort_by(|a, b| a.0.cmp(&b.0));

    let registry = JobRegistry::open(store.clone());

    assert_eq!(states(registry.list()), expected);
    assert_eq!(states(store.load().unwrap()), expected);
    assert_eq!(registry.in_progress(), 0);
}

// Covers: a turn starts only on a job with none under way, so a second
// prompt to a running, waiting, or queued session is refused as busy and
// leaves it as it was, and an unknown job is reported as unknown; the turn of
// a session admitted through the shared budget queues for capacity first
// (#1714).
// Owner: daemon job registry.
#[test]
fn a_turn_starts_only_when_none_is_in_progress() {
    let home = TempDir::new().unwrap();
    let registry = JobRegistry::open(JobStore::open(home.path()).unwrap());
    let job = JobRecord::new_session(
        JobId::generate(),
        PathBuf::from("/work"),
        rho_sdk::SessionId::new(),
    );
    let id = job.id.clone();
    let started_by = JobRecord {
        admission: Admission::SharedBudget,
        ..JobRecord::new_session(
            JobId::generate(),
            PathBuf::from("/work"),
            rho_sdk::SessionId::new(),
        )
    };
    let child = started_by.id.clone();
    registry.register(job).unwrap();
    registry.register(started_by).unwrap();

    let start = |job: &JobId| {
        registry
            .start_turn(
                job,
                TurnRecord::starting(/*key*/ None),
                rho_sessions::caller_context::CallerContext::ROOT,
            )
            .map(|(moved, _)| moved.state)
    };
    let started = start(&id);
    let while_running = start(&id);
    registry.record(&id, JobEvent::InputOpened).unwrap();
    let while_waiting = start(&id);
    let unknown = start(&JobId::generate());
    let queued = start(&child);
    let while_queued = start(&child);

    assert_eq!(
        [
            started,
            while_running,
            while_waiting,
            unknown,
            queued,
            while_queued
        ],
        [
            Ok(JobState::Running),
            Err(StartTurnError::Busy),
            Err(StartTurnError::Busy),
            Err(StartTurnError::Unknown(super::UnknownJob)),
            Ok(JobState::Queued),
            Err(StartTurnError::Busy),
        ]
    );
    assert_eq!(
        registry.get(&id).map(|record| record.state),
        Some(JobState::WaitingForInput)
    );
}

// Covers: the daemon's stop records a running job as interrupted, on disk
// too, and refuses every job registered after it, writing no file of it, so
// a run started during the stop is never left listed as running.
// Owner: daemon job registry stop.
#[test]
fn a_closed_registry_interrupts_its_turns_and_takes_no_new_jobs() {
    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    let registry = JobRegistry::open(store.clone());
    let job = |state| JobRecord {
        state,
        ..JobRecord::new_session(
            JobId::generate(),
            PathBuf::from("/work"),
            rho_sdk::SessionId::new(),
        )
    };
    let running = job(JobState::Running);
    let expected = vec![(running.id.clone(), JobState::Ended(TurnEnd::Interrupted))];
    registry.register(running).unwrap();

    registry.close();
    registry.on_flush(|| panic!("a refused job is written"));

    assert!(matches!(
        registry.register(job(JobState::Queued)),
        Err(RegisterError::Closed)
    ));
    assert_eq!(states(registry.list()), expected);
    assert_eq!(states(store.load().unwrap()), expected);
}

// Covers: only a restart in place marks the session turns it interrupts
// for the restarted daemon to continue, whether the turn ended interrupted
// or the closing registry interrupted it, and only a turn that began and
// its record says may continue: never one cut short before it saved its
// prompt, one with a time limit, or one of a session whose client takes no
// daemon turns, as `rho run --detach --timeout`'s. A dead daemon's
// turn swept at the next start, a stop's, one of a restart a stop
// overrode, a turn cancelled during a restart, and a subagent run are
// never marked either. The next start takes a mark and clears it on disk,
// so the start after that, as of a daemon that died continuing the turn,
// continues nothing. A turn a switch cut short is marked as it ends, for a
// daemon that dies before it goes on; a stop clears that too.
// Owner: daemon job registry stop and startup.
#[test]
fn only_a_restart_marks_the_turns_it_interrupts_to_continue() {
    use rho_daemon_link::daemon::Ending::{self, Restart, Stop};

    /// How the job's turn ends.
    enum Ends {
        /// Its daemon died; the next start sweeps it.
        SweptAtStart,
        /// The turn task records this end during the stop.
        Turn(TurnEnd),
        /// The stop closes the registry with the turn still under way.
        Closed,
        /// It closes, then a stop is asked for.
        ClosedThenStop,
        /// A switch cut it short to go on, then the daemon died, or a stop
        /// was asked for.
        GoesOn { stopped: bool },
    }
    // A session job running a turn that `began`, or has yet to save its
    // prompt, and `continues` after a restart, as its record says.
    let session_running = |began: bool, continues: bool, session: &rho_sdk::SessionId| JobRecord {
        state: JobState::Running,
        turn: Some(TurnRecord {
            began,
            continues_after_restart: continues,
            ..TurnRecord::starting(/*key*/ None)
        }),
        ..JobRecord::new_session(JobId::generate(), PathBuf::from("/work"), session.clone())
    };
    let running_session = |session: &rho_sdk::SessionId| {
        session_running(/*began*/ true, /*continues*/ true, session)
    };
    let running_not_continued = |session: &rho_sdk::SessionId| {
        session_running(/*began*/ true, /*continues*/ false, session)
    };
    let not_begun = |session: &rho_sdk::SessionId| {
        session_running(/*began*/ false, /*continues*/ true, session)
    };
    let running_subagent = |session: &rho_sdk::SessionId| JobRecord {
        state: JobState::Running,
        ..JobRecord::new_subagent(
            JobId::generate(),
            PathBuf::from("/work"),
            Some(session.clone()),
            "run".into(),
            /*worktree*/ None,
        )
    };
    let interrupted = || Ends::Turn(TurnEnd::Interrupted);
    /// The job a case runs, for its session.
    type Job<'a> = &'a dyn Fn(&rho_sdk::SessionId) -> JobRecord;
    // Name, job, the endings asked for in order, how the turn ends, and
    // whether the next start continues it.
    let cases: [(&str, Job<'_>, &[Ending], Ends, bool); 13] = [
        (
            "dead daemon",
            &running_session,
            &[],
            Ends::SweptAtStart,
            false,
        ),
        ("stop", &running_session, &[Stop], interrupted(), false),
        (
            "stop, still running",
            &running_session,
            &[Stop],
            Ends::Closed,
            false,
        ),
        ("restart", &running_session, &[Restart], interrupted(), true),
        (
            "restart, still running",
            &running_session,
            &[Restart],
            Ends::Closed,
            true,
        ),
        (
            "restart, then stop",
            &running_session,
            &[Restart, Stop],
            interrupted(),
            false,
        ),
        (
            "restart, then stop once it interrupted the turn",
            &running_session,
            &[Restart],
            Ends::ClosedThenStop,
            false,
        ),
        (
            "restart, cancelled",
            &running_session,
            &[Restart],
            Ends::Turn(TurnEnd::Cancelled),
            false,
        ),
        (
            "restart, turn that may not continue",
            &running_not_continued,
            &[Restart],
            Ends::Closed,
            false,
        ),
        (
            "restart, turn that had not begun",
            &not_begun,
            &[Restart],
            interrupted(),
            false,
        ),
        (
            "a switch, then a dead daemon",
            &running_session,
            &[],
            Ends::GoesOn { stopped: false },
            true,
        ),
        (
            "a switch, then a stop",
            &running_session,
            &[],
            Ends::GoesOn { stopped: true },
            false,
        ),
        (
            "restart, subagent run",
            &running_subagent,
            &[Restart],
            Ends::Closed,
            false,
        ),
    ];
    // A daemon running `job`, whose stop was asked for as `endings` say, in
    // order.
    let stopping = |store: &JobStore, job: JobRecord, endings: &[Ending]| {
        let registry = JobRegistry::open(store.clone());
        registry.register(job).unwrap();
        for ending in endings {
            registry.stopping_for(*ending);
        }
        registry
    };
    let mut taken = Vec::new();
    let mut expected = Vec::new();
    for (name, job, endings, ends, marked) in cases {
        let home = TempDir::new().unwrap();
        let store = JobStore::open(home.path()).unwrap();
        let session = rho_sdk::SessionId::new();
        let job = job(&session);
        let id = job.id.clone();
        let end_turn = |job, end, notice| {
            let registry = stopping(&store, job, endings);
            let (word, left) = (WordChange::Keep, WorkLeft::Nothing);
            registry
                .end_turn(&id, end, None, notice, word, left)
                .unwrap();
            registry
        };
        match ends {
            Ends::SweptAtStart => store.write(&job).unwrap(),
            Ends::Turn(end) => drop(end_turn(job, end, StarterNotice::Owed)),
            Ends::GoesOn { stopped } => {
                let registry = end_turn(job, TurnEnd::Interrupted, StarterNotice::GoesOn);
                if stopped {
                    registry.stopping_for(Stop);
                }
            }
            Ends::Closed => stopping(&store, job, endings).close(),
            Ends::ClosedThenStop => {
                let registry = stopping(&store, job, endings);
                registry.close();
                registry.stopping_for(Stop);
            }
        }

        let next_start = JobRegistry::open(store.clone())
            .take_restart_interrupted()
            .resume;
        let start_after = JobRegistry::open(store).take_restart_interrupted().resume;

        taken.push((name, next_start, start_after));
        expected.push((
            name,
            if marked { vec![session] } else { Vec::new() },
            Vec::new(),
        ));
    }
    assert_eq!(taken, expected);
}

// Covers: a restart gives up on a disk that takes no write before it marked
// the turns it interrupted, so none of them goes on after it.
// Owner: daemon job registry stop and startup.
#[test]
fn a_restart_leaves_no_interrupted_turn_unmarked() {
    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    let registry = JobRegistry::open(store.clone());
    let session = rho_sdk::SessionId::new();
    let turn = TurnRecord {
        began: true,
        continues_after_restart: true,
        ..TurnRecord::starting(/*key*/ None)
    };
    let job = JobRecord {
        state: JobState::Running,
        turn: Some(turn),
        ..JobRecord::new_session(JobId::generate(), PathBuf::from("/work"), session.clone())
    };
    registry.register(job).unwrap();
    store.all_saved();
    registry.stopping_for(rho_daemon_link::daemon::Ending::Restart);
    store.writer.take_no_write();
    store.limit_waits(std::time::Instant::now());

    registry.close();

    let next = JobRegistry::open(JobStore::open(home.path()).unwrap());
    assert_eq!(next.take_restart_interrupted().resume, [session]);
}

// Covers: an upgrade closes the registry only while no job is in progress,
// and not after a turn that ran since it found the daemon idle, which may
// have left work its other checks missed; once closed, no turn starts, so a
// prompt that races the upgrade is refused rather than interrupted (#1713).
// Owner: daemon job registry upgrade.
#[test]
fn an_upgrade_closes_the_registry_only_while_idle() {
    let home = TempDir::new().unwrap();
    let registry = JobRegistry::open(JobStore::open(home.path()).unwrap());
    let job = JobRecord::new_session(
        JobId::generate(),
        PathBuf::from("/work"),
        rho_sdk::SessionId::new(),
    );
    let id = job.id.clone();
    registry.register(job).unwrap();

    let before = registry.idle().unwrap();
    registry
        .start_turn(
            &id,
            TurnRecord::starting(/*key*/ None),
            rho_sessions::caller_context::CallerContext::ROOT,
        )
        .unwrap();
    let while_running = registry.idle();
    registry
        .record(&id, JobEvent::TurnEnded(TurnEnd::Completed))
        .unwrap();
    // A turn that ran since the daemon was found idle may have left work.
    let after_a_turn = registry.close_if_still(before);
    let idle = registry.idle().unwrap();
    let still_idle = registry.close_if_still(idle);
    let next_turn = registry
        .start_turn(
            &id,
            TurnRecord::starting(/*key*/ None),
            rho_sessions::caller_context::CallerContext::ROOT,
        )
        .map(|(moved, _)| moved.state);

    assert_eq!(
        (while_running, after_a_turn, still_idle, next_turn),
        (None, false, true, Err(StartTurnError::Closed))
    );
}

// Covers: what a reopen finds for a session (#1661): nothing when no job ran
// its turns (another session's, or a finished subagent run that wrote it,
// does not count); the latest of its session jobs otherwise; and the job
// that writes it while one has a turn under way, a subagent run's included,
// so the session is not opened twice.
// Owner: daemon job registry session lookup.
#[test]
fn a_session_reopens_on_its_latest_job_unless_one_writes_it() {
    let session = rho_sdk::SessionId::new();
    let turns = |created_at, state| JobRecord {
        state,
        created_at,
        ..JobRecord::new_session(JobId::generate(), PathBuf::from("/work"), session.clone())
    };
    let subagent = |state| JobRecord {
        state,
        ..JobRecord::new_subagent(
            JobId::generate(),
            PathBuf::from("/work"),
            Some(session.clone()),
            "run".into(),
            /*worktree*/ None,
        )
    };
    let other = JobRecord::new_session(
        JobId::generate(),
        PathBuf::from("/work"),
        rho_sdk::SessionId::new(),
    );
    let older = turns(1, JobState::Ended(TurnEnd::Completed));
    let newer = turns(2, JobState::Ended(TurnEnd::Interrupted));
    let running = turns(3, JobState::Running);
    let writing = subagent(JobState::Running);
    let wrote = subagent(JobState::Ended(TurnEnd::Completed));
    let cases = [
        ("nothing", vec![], SessionJob::New),
        ("another session", vec![other.clone()], SessionJob::New),
        ("a finished subagent", vec![wrote.clone()], SessionJob::New),
        (
            "two session jobs",
            vec![newer.clone(), older.clone(), wrote],
            SessionJob::Last(Box::new(newer.clone())),
        ),
        (
            "a running turn",
            vec![older.clone(), running.clone()],
            SessionJob::Busy(running.id.clone()),
        ),
        (
            "a running subagent",
            vec![newer, other, writing.clone()],
            SessionJob::Busy(writing.id.clone()),
        ),
    ];
    for (name, records, expected) in cases {
        let home = TempDir::new().unwrap();
        let registry = JobRegistry::open(JobStore::open(home.path()).unwrap());
        for record in records {
            registry.register(record).unwrap();
        }
        assert_eq!(registry.session_job(&session), expected, "{name}");
    }
}

// Covers: a session list keeps the sessions whose worktree a reopen adds
// back, one worktree or a folder of them, by the workspace they are saved in,
// which may be below the worktree; not one whose worktree is on disk or was
// removed by hand, nor one whose removal only an older job recorded. It also
// keeps a session that worked in another's worktree the daemon removed.
// Owner: daemon job registry, pruned worktrees.
#[test]
fn pruned_worktrees_are_those_a_reopen_adds_back() {
    let job = |session: &rho_sdk::SessionId, created_at, removed| {
        let mut record = JobRecord {
            created_at,
            worktree: Some(rho_protocol::SessionWorktree {
                branch: "own".to_owned(),
                path: "/worktrees/shop".into(),
                origin: "/shop".into(),
            }),
            ..JobRecord::new_session(
                JobId::generate(),
                PathBuf::from("/worktrees/shop/api"),
                session.clone(),
            )
        };
        record.set_removed_worktree(removed);
        record
    };
    let in_folder = |session: &rho_sdk::SessionId, folder: &str| {
        JobRecord::new_session(JobId::generate(), folder.into(), session.clone())
    };
    let single = Removed::Worktree(RemovedWorktree {
        commit: "abc".to_owned(),
        branch: None,
        git_dir: None,
    });
    let folder = Removed::Folder(vec![RemovedInFolder {
        place: "api".into(),
        git_dir: "/shop/api/.git".into(),
        commit: "abc".to_owned(),
        branch: None,
    }]);
    let [one, several, on_disk, moved_on, guest, beside] =
        std::array::from_fn(|_| rho_sdk::SessionId::new());
    let home = TempDir::new().unwrap();
    let registry = JobRegistry::open(JobStore::open(home.path()).unwrap());
    for record in [
        job(&one, 1, None),
        job(&one, 2, Some(single.clone())),
        job(&several, 1, Some(folder)),
        job(&on_disk, 1, None),
        job(&moved_on, 1, Some(single)),
        job(&moved_on, 2, None),
        in_folder(&guest, "/worktrees/shop/api"),
        in_folder(&beside, "/worktrees/shop-2"),
    ] {
        registry.register(record).unwrap();
    }

    let workspace = PathBuf::from("/worktrees/shop/api");
    assert_eq!(
        registry.pruned_worktrees(),
        HashMap::from([
            (one.to_string(), workspace.clone()),
            (several.to_string(), workspace.clone()),
            (guest.to_string(), workspace),
        ])
    );
}

// Covers: a session job's record holds the grant of its turn under way, each
// turn's replacing the last one's, and a daemon that starts over the records
// still finds it (#1780).
// Owner: daemon job registry, session grants.
#[test]
fn a_turns_grant_is_kept_on_its_jobs_record_across_daemons() {
    use rho_other_agents::grant_limits::Workspaces;
    use rho_sessions::caller_context::{Access, CallerContext, Scope};
    let home = TempDir::new().unwrap();
    let registry = JobRegistry::open(JobStore::open(home.path()).unwrap());
    let job = JobRecord::new_session(
        JobId::generate(),
        PathBuf::from("/work"),
        rho_sdk::SessionId::new(),
    );
    let id = job.id.clone();
    registry.register(job).unwrap();
    // At depth 0, the depth of a session a person opened.
    let limited = CallerContext {
        depth: 0,
        scope: Scope {
            access: Access::Read,
            workspaces: Workspaces::Only(vec![PathBuf::from("/work")]),
            origin: None,
            max_mode: None,
        },
    };

    let opened = registry.grant_of(&id);
    registry
        .start_turn(&id, TurnRecord::starting(/*key*/ None), limited.clone())
        .unwrap();
    let under_way = registry.grant_of(&id);
    drop(registry);
    let restarted = JobRegistry::open(JobStore::open(home.path()).unwrap());

    assert_eq!(
        (opened, under_way, restarted.grant_of(&id)),
        (
            Some(CallerContext::ROOT),
            Some(limited.clone()),
            Some(limited)
        )
    );
}

// Covers: the id a session gives its next input request is saved on its
// job's record as it moves, with no transition to carry it, so a daemon
// that starts over the records, as after a crash while a request was
// open, goes on from it rather than give an id out again.
// Owner: daemon job registry, input request ids.
#[test]
fn a_sessions_next_input_id_is_kept_on_its_jobs_record_across_daemons() {
    let home = TempDir::new().unwrap();
    let registry = JobRegistry::open(JobStore::open(home.path()).unwrap());
    let session = rho_sdk::SessionId::new();
    let job = JobRecord::new_session(JobId::generate(), PathBuf::from("/work"), session.clone());
    let id = job.id.clone();
    registry.register(job).unwrap();

    registry
        .set_next_input_request(&id, rho_protocol::InputRequestId(3))
        .unwrap();
    drop(registry);
    let restarted = JobRegistry::open(JobStore::open(home.path()).unwrap());

    let SessionJob::Last(record) = restarted.session_job(&session) else {
        panic!("the restarted daemon reopens the session on its job");
    };
    assert_eq!(record.next_input_request, rho_protocol::InputRequestId(3));
}

// Covers: a job with a grant limit, as a session an agent started has, never
// records more than the limit: a turn that asks for no limit, as a person's
// prompt does, gets the limit; one that asks for less scope gets less, at
// the limit's depth whatever depth it asks for; a reopen is held the same;
// a daemon that starts over the records still holds it; and a job without a
// limit takes each grant's scope as asked, at depth 0 (#1796).
// Owner: daemon job registry, session grants.
#[test]
fn a_jobs_grant_never_exceeds_its_limit() {
    use rho_other_agents::grant_limits::Workspaces;
    use rho_sessions::caller_context::{Access, CallerContext, Scope};
    let only = |root: &str| Workspaces::Only(vec![PathBuf::from(root)]);
    let limit = CallerContext {
        depth: 2,
        scope: Scope {
            access: Access::Write,
            workspaces: only("/work"),
            origin: None,
            max_mode: None,
        },
    };
    let narrower = CallerContext {
        depth: 3,
        scope: Scope {
            access: Access::Read,
            workspaces: only("/work/deep"),
            origin: None,
            max_mode: None,
        },
    };
    let at_depth = |depth| CallerContext {
        depth,
        scope: narrower.scope.clone(),
    };
    let home = TempDir::new().unwrap();
    let registry = JobRegistry::open(JobStore::open(home.path()).unwrap());
    let session = || {
        JobRecord::new_session(
            JobId::generate(),
            PathBuf::from("/work"),
            rho_sdk::SessionId::new(),
        )
    };
    let child = JobRecord {
        grant: limit.clone(),
        grant_limit: Some(limit.clone()),
        ..session()
    };
    let top_level = session();
    let (child, top_level) = {
        let ids = (child.id.clone(), top_level.id.clone());
        registry.register(child).unwrap();
        registry.register(top_level).unwrap();
        ids
    };
    let turn = |registry: &JobRegistry, job: &JobId, asked: &CallerContext| {
        let (_, granted) = registry
            .start_turn(job, TurnRecord::starting(/*key*/ None), asked.clone())
            .unwrap();
        registry
            .record(job, JobEvent::TurnEnded(TurnEnd::Completed))
            .unwrap();
        (granted, registry.grant_of(job).unwrap())
    };

    let by_a_person = turn(&registry, &child, &CallerContext::ROOT);
    let asking_less = turn(&registry, &child, &narrower);
    registry.set_grant(&child, CallerContext::ROOT);
    let reopened = registry.grant_of(&child).unwrap();
    let unlimited = turn(&registry, &top_level, &narrower);
    drop(registry);
    let restarted = JobRegistry::open(JobStore::open(home.path()).unwrap());
    let after_a_restart = turn(&restarted, &child, &CallerContext::ROOT);

    assert_eq!(
        (
            by_a_person,
            asking_less,
            reopened,
            unlimited,
            after_a_restart
        ),
        (
            (limit.clone(), limit.clone()),
            (at_depth(2), at_depth(2)),
            limit.clone(),
            (at_depth(0), at_depth(0)),
            (limit.clone(), limit),
        )
    );
}

// Covers: a session started from a subagent's or a workflow node's session
// runs under the session whose turn runs them: it is held under that
// session's grant, not the unlimited one their own jobs keep (#1796), and
// lists that session as the one that started it; a node's session whose
// run ended is still found under that session, so a session it starts
// takes that session's choice, not the config's; a run whose session job
// the daemon does not know runs under none.
// Owner: daemon job registry, session grants and starters.
#[test]
fn a_run_runs_under_the_session_whose_turn_runs_it() {
    use rho_other_agents::grant_limits::Workspaces;
    use rho_sessions::caller_context::{Access, CallerContext, Scope};
    let home = TempDir::new().unwrap();
    let registry = JobRegistry::open(JobStore::open(home.path()).unwrap());
    let limited = CallerContext {
        depth: 1,
        scope: Scope {
            access: Access::Read,
            workspaces: Workspaces::Any,
            origin: None,
            max_mode: None,
        },
    };
    let lead = rho_sdk::SessionId::new();
    let session = JobRecord {
        grant: limited.clone(),
        ..JobRecord::new_session(JobId::generate(), PathBuf::from("/work"), lead.clone())
    };
    let workflow = JobRecord::new_workflow(
        session.id.clone(),
        PathBuf::from("/work"),
        rho_workflow::RunId::fresh(),
    );
    let subagent = |parent: JobId| {
        JobRecord::new_subagent(
            parent,
            PathBuf::from("/work"),
            /*session*/ None,
            "run".into(),
            /*worktree*/ None,
        )
    };
    let run = subagent(session.id.clone());
    let node = subagent(workflow.id.clone());
    let orphan = subagent(JobId::generate());
    // A node of the same drive that wrote a session of its own and ended.
    let written = rho_sdk::SessionId::new();
    let ended = JobRecord {
        state: JobState::Ended(TurnEnd::Completed),
        ..JobRecord::new_subagent(
            workflow.id.clone(),
            PathBuf::from("/work"),
            Some(written.clone()),
            "run".into(),
            /*worktree*/ None,
        )
    };
    let ids = [&session, &workflow, &run, &node, &orphan].map(|record| record.id.clone());
    for record in [session, workflow, run, node, orphan, ended] {
        registry.register(record).unwrap();
    }

    let under_lead = Some(RunsUnder {
        session: lead,
        grant: limited,
    });
    let ended_run = registry
        .last_run_writing(&written)
        .and_then(|run| registry.runs_under(&run));
    assert_eq!(
        (ids.map(|id| registry.runs_under(&id)), ended_run),
        (
            [
                under_lead.clone(),
                under_lead.clone(),
                under_lead.clone(),
                under_lead.clone(),
                None
            ],
            under_lead
        )
    );
}

// Covers: only the session whose job started the asking session's job may
// answer its questions, and only under a grant that acts on sessions; a
// sibling, a grandparent, a session whose job is gone, and any session
// answering a session nobody started are refused. A subagent run's session
// that started one may answer, under the grant of the session running it,
// and is refused once that session's job is gone; another session's
// subagent run, and the starter's own subagent run, are not the starter,
// and neither is a session of another machine with the starter's id.
// Owner: daemon job registry, the rule `rho/session/answer_question` checks.
#[test]
fn only_the_starting_session_may_answer_with_write_access() {
    use super::AnswerRefused::{NoGrant, NotStarter, ReadOnly};
    use rho_other_agents::grant_limits::Workspaces;
    use rho_sessions::caller_context::{Access, CallerContext, Scope};
    let home = TempDir::new().unwrap();
    let registry = JobRegistry::open(JobStore::open(home.path()).unwrap());
    let grant = |access| CallerContext {
        depth: 1,
        scope: Scope {
            access,
            workspaces: Workspaces::Any,
            origin: None,
            max_mode: None,
        },
    };
    let session = |parent: Option<&JobId>, access| JobRecord {
        parent: parent.cloned(),
        grant: grant(access),
        ..JobRecord::new_session(
            JobId::generate(),
            PathBuf::from("/work"),
            rho_sdk::SessionId::new(),
        )
    };
    let lead = session(None, Access::Write);
    let watcher = session(None, Access::Read);
    let worker = session(Some(&lead.id), Access::Write);
    let watched = session(Some(&watcher.id), Access::Write);
    let sibling = session(Some(&lead.id), Access::Write);
    let grandchild = session(Some(&worker.id), Access::Write);
    let orphan = session(Some(&JobId::generate()), Access::Write);
    let subagent = JobRecord::new_subagent(
        lead.id.clone(),
        PathBuf::from("/work"),
        Some(rho_sdk::SessionId::new()),
        "run".into(),
        /*worktree*/ None,
    );
    let subagents_worker = session(Some(&subagent.id), Access::Write);
    let siblings_subagent = JobRecord::new_subagent(
        sibling.id.clone(),
        PathBuf::from("/work"),
        Some(rho_sdk::SessionId::new()),
        "run".into(),
        /*worktree*/ None,
    );
    let orphan_subagent = JobRecord::new_subagent(
        JobId::generate(),
        PathBuf::from("/work"),
        Some(rho_sdk::SessionId::new()),
        "run".into(),
        /*worktree*/ None,
    );
    let orphan_subagents_worker = session(Some(&orphan_subagent.id), Access::Write);
    // The session each answering job writes, as this daemon's, and the
    // session of that id on another machine.
    let here = |record: &JobRecord| {
        let session = record
            .subject
            .session()
            .expect("each answering job writes a session");
        Addressed::Here(session.clone())
    };
    let elsewhere = |record: &JobRecord| {
        let machine = rho_protocol::DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap();
        let session = record.subject.session().unwrap().as_str();
        let session = rho_protocol::SessionId::new(session);
        Addressed::There(rho_protocol::SessionAddress::new(machine, session))
    };
    let cases = [
        ("the starter", &worker, here(&lead), Ok(true)),
        (
            "the starter's id on another machine",
            &worker,
            elsewhere(&lead),
            Err(NotStarter),
        ),
        (
            "a read-only starter",
            &watched,
            here(&watcher),
            Err(ReadOnly),
        ),
        ("a sibling", &worker, here(&sibling), Err(NotStarter)),
        ("a grandparent", &grandchild, here(&lead), Err(NotStarter)),
        (
            "a subagent run",
            &subagents_worker,
            here(&subagent),
            Ok(true),
        ),
        (
            "a subagent run whose session's job is gone",
            &orphan_subagents_worker,
            here(&orphan_subagent),
            Err(NoGrant),
        ),
        (
            "another session's subagent run",
            &worker,
            here(&siblings_subagent),
            Err(NotStarter),
        ),
        (
            "the starter's subagent run",
            &worker,
            here(&subagent),
            Err(NotStarter),
        ),
        (
            "a starter whose job is gone",
            &orphan,
            here(&lead),
            Err(NotStarter),
        ),
        ("nobody started it", &lead, here(&worker), Err(NotStarter)),
    ];
    for record in [
        &lead,
        &watcher,
        &worker,
        &watched,
        &sibling,
        &grandchild,
        &orphan,
        &subagent,
        &subagents_worker,
        &siblings_subagent,
        &orphan_subagent,
        &orphan_subagents_worker,
    ] {
        registry.register(record.clone()).unwrap();
    }

    let decided: Vec<_> = cases
        .iter()
        .map(|(case, asking, by, _)| {
            let decided = registry.may_answer(&asking.id, by);
            (*case, decided.map(|id| Some(id) == by.local()))
        })
        .collect();
    let expected: Vec<_> = cases
        .iter()
        .map(|(case, _, _, expected)| (*case, *expected))
        .collect();
    assert_eq!(decided, expected);
}

// Covers: while a session's files are away, clients are shown neither its job
// nor the runs under it, and both again once they are back, but for a run
// whose own session, which a person had reopened, is still away; the sessions
// it started are shown throughout.
// Owner: daemon job registry.
#[test]
fn a_session_whose_files_are_away_is_not_listed() {
    let home = TempDir::new().unwrap();
    let registry = JobRegistry::open(JobStore::open(home.path()).unwrap());
    let workspace = PathBuf::from("/work");
    let [parent, child, other] = [(); 3].map(|()| rho_sdk::SessionId::new());
    let session = |id: &rho_sdk::SessionId| {
        JobRecord::new_session(JobId::generate(), workspace.clone(), id.clone())
    };
    let parent_job = session(&parent);
    let run_of = |written: rho_sdk::SessionId| JobRecord {
        state: JobState::Ended(TurnEnd::Completed),
        ..JobRecord::new_subagent(
            parent_job.id.clone(),
            workspace.clone(),
            Some(written),
            "run".into(),
            /*worktree*/ None,
        )
    };
    let (run, childs_run) = (run_of(rho_sdk::SessionId::new()), run_of(child.clone()));
    let started = JobRecord {
        parent: Some(parent_job.id.clone()),
        ..session(&other)
    };
    let records = [&parent_job, &run, &childs_run, &session(&child), &started].map(Clone::clone);
    for record in &records {
        registry.register(record.clone()).unwrap();
    }
    let shown = |registry: &JobRegistry| {
        let listed = registry.listed();
        records
            .each_ref()
            .map(|record| listed.iter().any(|job| job.id == record.id))
    };

    registry.files_away(&parent);
    registry.files_away(&child);
    let away = shown(&registry);
    registry.files_back(&parent);
    let back = shown(&registry);

    assert_eq!(away, [false, false, false, false, true]);
    assert_eq!(back, [true, true, false, false, true]);
}

// Covers: a deleted session's job goes, on disk too, with the ended
// subagent runs under it at any depth, whose files the delete took; the
// session it started, its workflow run and that run's node stay.
// Owner: daemon job registry.
#[test]
fn a_deleted_session_takes_its_job_and_its_subagents() {
    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    let workspace = PathBuf::from("/work");
    let ended = |record: JobRecord| JobRecord {
        state: JobState::Ended(TurnEnd::Completed),
        ..record
    };
    let session = |id: &rho_sdk::SessionId| {
        JobRecord::new_session(JobId::generate(), workspace.clone(), id.clone())
    };
    let subagent = |parent: &JobRecord| {
        ended(JobRecord::new_subagent(
            parent.id.clone(),
            workspace.clone(),
            Some(rho_sdk::SessionId::new()),
            "run".into(),
            /*worktree*/ None,
        ))
    };
    let deleted = rho_sdk::SessionId::new();
    let deleted_job = ended(session(&deleted));
    let run = subagent(&deleted_job);
    let nested = subagent(&run);
    let started = JobRecord {
        parent: Some(deleted_job.id.clone()),
        ..ended(session(&rho_sdk::SessionId::new()))
    };
    let drive = ended(JobRecord::new_workflow(
        deleted_job.id.clone(),
        workspace.clone(),
        rho_workflow::RunId::fresh(),
    ));
    let node = subagent(&drive);
    let stay = states(vec![started.clone(), drive.clone(), node.clone()]);
    for record in [&deleted_job, &run, &nested, &started, &drive, &node] {
        store.write(record).unwrap();
    }
    let registry = JobRegistry::open(store.clone());

    registry.forget_sessions(&[&deleted]).unwrap();

    assert_eq!(states(registry.list()), stay);
    assert_eq!(states(store.load().unwrap()), stay);
}

// Covers: the record of a deleted session kept for its worktree holds none of
// the session's text, on disk too, but keeps the worktree and the limit.
// Owner: daemon job registry.
#[test]
fn a_deleted_sessions_kept_job_holds_no_text() {
    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    let worktree = TempDir::new().unwrap();
    let id = rho_sdk::SessionId::new();
    let kept = JobRecord {
        worktree: Some(rho_protocol::SessionWorktree {
            path: worktree.path().to_owned(),
            branch: "rho/worker".into(),
            origin: PathBuf::from("/work"),
        }),
        grant_limit: Some(rho_sessions::caller_context::CallerContext::ROOT),
        ..JobRecord::new_session(JobId::generate(), PathBuf::from("/work"), id.clone())
    };
    let starter = Addressed::Here(rho_sdk::SessionId::new());
    store
        .write(&JobRecord {
            title: Some("needle".into()),
            turn: Some(TurnRecord {
                starter: Some(starter.clone()),
                ..TurnRecord::starting(None)
            }),
            state: JobState::Ended(TurnEnd::Failed("needle".into())),
            ..kept.clone()
        })
        .unwrap();
    let registry = JobRegistry::open(store.clone());

    registry.forget_sessions(&[&id]).unwrap();

    let expected = JobRecord {
        presence: Presence::Deleted,
        state: JobState::Ended(TurnEnd::Failed(String::new())),
        ..kept
    };
    assert_eq!(store.load().unwrap(), [expected]);
    assert!(registry.untold_ends(&starter, |_| false).is_empty());
}

// Covers: a restart owes one wake to a starter, not one per interrupted
// child, and neither a stop nor a later restart can wake it for them.
// Owner: daemon job recovery.
#[test]
fn a_restart_wakes_the_starter_once_without_continuing_its_children() {
    use rho_daemon_link::daemon::Ending;

    for ending in [Ending::Restart, Ending::Stop] {
        let home = TempDir::new().unwrap();
        let store = JobStore::open(home.path()).unwrap();
        let jobs = JobRegistry::open(store.clone());
        let starter = rho_sdk::SessionId::new();
        for _ in 0..2 {
            let mut child = JobRecord::new_session(
                JobId::generate(),
                PathBuf::from("/work"),
                rho_sdk::SessionId::new(),
            );
            child.state = JobState::Running;
            child.turn = Some(TurnRecord {
                began: true,
                starter: Some(Addressed::Here(starter.clone())),
                ..TurnRecord::starting(/*key_digest*/ None)
            });
            jobs.register(child).unwrap();
        }
        jobs.stopping_for(ending);
        jobs.close();
        let next = JobRegistry::open(store.clone());
        let work = next.take_restart_interrupted();
        assert!(work.resume.is_empty());
        let wakes = work.starters;
        if matches!(ending, Ending::Restart) {
            assert_eq!(wakes.len(), 1);
            assert_eq!(wakes[&starter].len(), 2);
        } else {
            assert!(wakes.is_empty());
        }
        let later = JobRegistry::open(store);
        assert!(later.take_restart_interrupted().starters.is_empty());
    }
}
