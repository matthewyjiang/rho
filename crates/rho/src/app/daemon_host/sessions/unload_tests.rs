use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::FsMakeFolderParams, FsService as _, SessionChange, SessionConfigureParams, Trigger,
    TriggerTarget, TriggerTime,
};
use tempfile::TempDir;

use crate::{
    app::{
        daemon_host::{
            jobs::{JobId, JobRecord, JobRegistry, JobStore},
            machine::Machine,
            machine_test_support::{caller, host},
            sessions::{
                engine::Engine,
                feed::ResumeFrom,
                pull_request_wake::watch_for_tests,
                test_sessions::{load, load_in, Load},
                LoadedSession, Sessions,
            },
            wire::session_to_wire,
        },
        triggers::By,
    },
    daemon::Ending,
    tools::workflow_tracker::WorkflowFinishedSnapshot,
};
use rho_pull_requests::ScriptedForge;

const GRACE: Duration = Duration::from_secs(60);

/// The jobs of `sessions`.
fn jobs_of<'a>(sessions: impl IntoIterator<Item = &'a Arc<LoadedSession>>) -> BTreeSet<String> {
    sessions
        .into_iter()
        .map(|session| session.job.to_string())
        .collect()
}

/// The ids of `records`.
fn ids(records: Vec<JobRecord>) -> BTreeSet<String> {
    records
        .into_iter()
        .map(|record| record.id.to_string())
        .collect()
}

// Covers: sweeps less than a grace apart only mark an idle session idle;
// one a grace after the first unloads a saved one, tearing its runtime down
// and turning away requests that found it before, and discards one that
// has saved nothing the same way, its job gone. A session with a turn
// under way, one a client follows, saved or not, one a request used since
// the first sweep, and one whose own question waits for its answer, which
// only a loaded session can take, stay loaded (#1661).
// Owner: daemon idle session unload (unit).
#[tokio::test]
async fn a_session_idle_for_the_grace_leaves_and_no_other() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let busy = load(&sessions, &root, Load::Busy).await;
    let followed = load(&sessions, &root, Load::Saved).await;
    let _follower = followed.feed.attach(ResumeFrom::default());
    let followed_unsaved = load(&sessions, &root, Load::Unsaved).await;
    let _unsaved_follower = followed_unsaved.feed.attach(ResumeFrom::default());
    let used = load(&sessions, &root, Load::Saved).await;
    let unsaved = load(&sessions, &root, Load::Unsaved).await;
    let idle = load(&sessions, &root, Load::Saved).await;
    let asking = load(&sessions, &root, Load::Asking).await;
    let everything = jobs_of(sessions.loaded().values());

    sessions.sweep(GRACE).await;
    sessions.sweep(GRACE).await;
    let within_the_grace = jobs_of(sessions.loaded().values());
    drop(used.enter());
    tokio::time::pause();
    tokio::time::advance(GRACE).await;
    tokio::time::resume();
    sessions.sweep(GRACE).await;
    let mut torn_down = Vec::new();
    for session in [&idle, &unsaved] {
        torn_down.push((
            session.engine.lock().await.is_none(),
            session.enter().is_none(),
        ));
    }

    let kept = jobs_of([&busy, &followed, &followed_unsaved, &used, &asking]);
    let recorded = jobs_of([&busy, &followed, &followed_unsaved, &used, &idle, &asking]);
    assert_eq!(
        (
            within_the_grace,
            jobs_of(sessions.loaded().values()),
            torn_down,
            ids(sessions.jobs.list()),
        ),
        (everything, kept, vec![(true, true); 2], recorded)
    );
}

// Covers: a session something else works on, as a delete that waits for the
// disk, holds up no other session's unload, and leaves at a later sweep once
// it is free.
// Owner: daemon idle session unload.
#[tokio::test]
async fn a_session_locked_by_other_work_holds_up_no_other_unload() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let locked = load(&sessions, &root, Load::Saved).await;
    load(&sessions, &root, Load::Saved).await;
    sessions.sweep(GRACE).await;
    tokio::time::pause();
    tokio::time::advance(GRACE).await;
    tokio::time::resume();

    let deleting = sessions.reopening.lock(&locked.id).await;
    // A failure bound: a sweep that waits for the lock never ends.
    tokio::time::timeout(Duration::from_secs(30), sessions.sweep(GRACE))
        .await
        .expect("the sweep waits for no session's lock");
    let while_locked = jobs_of(sessions.loaded().values());
    drop(deleting);
    sessions.sweep(GRACE).await;

    assert_eq!(
        (while_locked, sessions.loaded().len()),
        (jobs_of([&locked]), 0)
    );
}

// Covers: the idle unload keeps the opening of a saved session, so pull
// request news or a trigger can reopen it, only when it watches a pull
// request or a trigger runs in it, and its client asked for daemon turns:
// otherwise nothing could wake it, and the client's credentials would sit in
// memory for nothing. Neither keeps it loaded or an upgrade waiting: a
// trigger has no end, so one that did would do so for good.
// Owner: daemon idle session unload.
#[tokio::test]
async fn an_unloaded_session_keeps_its_opening_only_while_something_can_wake_it() {
    #[derive(Clone, Copy)]
    enum Wakes {
        Watch,
        Trigger,
        Nothing,
    }
    // (how it is loaded, what may wake it, whether its opening is kept)
    let cases = [
        (Load::Waking, Wakes::Watch, true),
        (Load::Waking, Wakes::Trigger, true),
        (Load::Waking, Wakes::Nothing, false),
        (Load::Saved, Wakes::Watch, false),
    ];
    let mut unloaded = Vec::new();
    for (loaded_as, wakes, _) in cases {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
        let forge = ScriptedForge::new();
        let sessions = Sessions::new(jobs, home.path(), forge.clone());
        let session = load(&sessions, &root, loaded_as).await;
        match wakes {
            Wakes::Watch => {
                let inbox = sessions.pull_requests.inbox(&session.id, root.path());
                watch_for_tests(&forge, &inbox).await;
            }
            Wakes::Trigger => {
                let session = session_to_wire(session.id.clone());
                let mut trigger = Trigger::new("ci", "Look.", TriggerTarget::Session { session });
                trigger.when = Some(TriggerTime::Every { seconds: 3600 });
                sessions.triggers().save(trigger, By::Person).await.unwrap();
            }
            Wakes::Nothing => {}
        }
        let blockers = sessions.upgrade_blockers();

        sessions.sweep(GRACE).await;
        tokio::time::pause();
        tokio::time::advance(GRACE).await;
        tokio::time::resume();
        sessions.sweep(GRACE).await;
        unloaded.push((
            blockers,
            sessions.loaded().is_empty(),
            sessions.pull_requests.keeps_opening(&session.id),
        ));
    }

    assert_eq!(unloaded, cases.map(|(_, _, kept)| (0, true, kept)).to_vec());
}

// Covers: a finished result no turn took keeps a session the daemon wakes
// loaded and a daemon upgrade waiting, since a wake will deliver it, until
// the wake gave up on it (a delivery turn ended without taking it, nothing
// left running): then only live work counts, so the session may unload and
// an upgrade go ahead; a turn's start re-arms the wake, and the result
// counts again. Kills: the unload and upgrade checks ignoring the give-up
// (the session stays loaded, and every upgrade waits, for good), and a
// give-up that outlives the next turn's start.
// Owner: daemon idle session unload and upgrade hold.
#[tokio::test]
async fn a_result_the_wake_gave_up_on_holds_neither_the_session_nor_an_upgrade() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let session = load(&sessions, &root, Load::Waking).await;
    {
        let engine = session.engine.lock().await;
        let Some(Engine::Rho(runtime)) = engine.as_ref() else {
            panic!("the fixture session runs on Rho's loop");
        };
        let workflows = runtime.tools().workflow_tracker();
        let owner = Some(session.id.to_string());
        assert!(workflows.register_start("wf-1", "fixture", "digest", owner));
        workflows.mark_finished(
            "wf-1",
            WorkflowFinishedSnapshot {
                lifecycle: "completed".into(),
                outcome: Some(rho_workflow::WorkflowOutcome::Success),
                nodes: Vec::new(),
                error: None,
                outputs: Vec::new(),
            },
        );
    }
    // (keeps it loaded, keeps an upgrade waiting)
    let holds = |session: &LoadedSession| {
        (
            session.runtime_keeps().is_some(),
            session.keeps_upgrade_waiting(),
        )
    };

    let waiting = holds(&session);
    session.give_up_waking();
    let given_up = holds(&session);
    session.rearm_wake();
    let rearmed = holds(&session);

    assert_eq!(
        (waiting, given_up, rearmed),
        ((true, true), (false, false), (true, true))
    );
}

// Covers: a hello of another build is answered after the daemon counted what a
// restart would cut short. A session whose turn lock is held, as while its
// done mark waits for a slow save, must not hold that answer up, and counts
// as at work for as long as it is held.
// Owner: daemon upgrade hold.
#[tokio::test]
async fn a_session_that_saves_its_mark_holds_up_no_count_and_counts_as_at_work() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let saving = load(&sessions, &root, Load::Saved).await;
    load(&sessions, &root, Load::Saved).await;
    let count = || {
        let (counted, count) = std::sync::mpsc::channel();
        let sessions = Arc::clone(&sessions);
        std::thread::spawn(move || counted.send(sessions.upgrade_blockers()));
        // A failure bound: a count that waits for the lock never comes.
        count.recv_timeout(Duration::from_secs(30)).ok()
    };

    let before = count();
    let held = saving.turn();
    let while_held = count();
    drop(held);
    let after = count();

    assert_eq!((before, while_held, after), (Some(0), Some(1), Some(0)));
}

/// What drops an unsaved session.
#[derive(Clone, Copy, Debug)]
enum Drops {
    IdleSweep,
    Stop,
}

impl Drops {
    async fn run(self, sessions: &Sessions) {
        match self {
            Self::IdleSweep => {
                sessions.sweep(GRACE).await;
                tokio::time::pause();
                tokio::time::advance(GRACE).await;
                tokio::time::resume();
                sessions.sweep(GRACE).await;
            }
            Self::Stop => assert!(
                sessions
                    .stop(Ending::Stop, tokio::time::Instant::now())
                    .await
            ),
        }
    }
}

/// The folder `rho/fs/make_folder` makes in `parent`, as `name`.
async fn make_folder(machine: &Machine, parent: &Path, name: &str) -> PathBuf {
    let params = FsMakeFolderParams::new(host(parent), Some(name.to_owned()));
    let made = machine.make_folder(caller(), params).await.unwrap();
    PathBuf::from(made.path.as_str())
}

/// A session loaded in `folder` as [`load_in`] loads one, once it opened
/// there as `rho/session/new` opens it.
async fn load_opened_in(
    sessions: &Sessions,
    root: &TempDir,
    load: Load,
    folder: &Path,
) -> Arc<LoadedSession> {
    let (workspace, _opening) = sessions.workspace_to_open(folder).unwrap();
    load_in(sessions, root, load, workspace.path().to_path_buf()).await
}

/// A process working in `folder` until it is killed: it waits for input
/// that never comes. Returns once the process has written something: on
/// Windows it takes hold of its folder only as it starts up, after `spawn`
/// has returned, and until then the folder can be removed.
fn waiting_in(folder: &Path) -> std::process::Child {
    use std::io::{Read as _, Write as _};

    let program = if cfg!(windows) { "cmd" } else { "cat" };
    let mut process = std::process::Command::new(program)
        .current_dir(folder)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // `cat` repeats the line; `cmd` prints its banner either way.
    process.stdin.as_mut().unwrap().write_all(b"\n").unwrap();
    let mut first = [0];
    let output = process.stdout.as_mut().unwrap();
    output.read_exact(&mut first).unwrap();
    process
}

// Covers: a session dropped unsaved, by the idle sweep or the daemon's stop,
// takes its job and the empty folder the daemon made for it in `leads` or
// `scratch`, and no other: not one that was there before, one put in its place, one that
// holds something, one made elsewhere or anew for another client, or one
// another job, a saved or opening session, a session that added it, a client
// or a process still uses (#2512, #2533).
// Owner: daemon session teardown.
#[tokio::test]
async fn a_session_dropped_unsaved_takes_only_the_empty_folder_made_for_it() {
    for drops in [Drops::IdleSweep, Drops::Stop] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let home = rho_other_agents::paths::canonicalize(home.path()).unwrap();
        let jobs = Arc::new(JobRegistry::open(JobStore::open(&home).unwrap()));
        let sessions = Sessions::new(jobs, &home, ScriptedForge::new());
        let machine = Machine::hosting(&home, &sessions);
        let (leads, scratch) = (home.join("leads"), home.join("scratch"));

        let mut gone = Vec::new();
        for parent in [&leads, &scratch] {
            gone.push(make_folder(&machine, parent, "unused").await);
        }
        // Dropped together, two sessions leave nobody in it.
        let both = make_folder(&machine, &leads, "both").await;
        gone.push(both.clone());

        let existing = leads.join("existing");
        std::fs::create_dir(&existing).unwrap();
        let replaced = make_folder(&machine, &leads, "replaced").await;
        let remade = make_folder(&machine, &leads, "remade").await;
        let filled = make_folder(&machine, &leads, "filled").await;
        let elsewhere = make_folder(&machine, &home.join("projects"), "app").await;
        let nested = make_folder(&machine, &leads.join("group"), "nested").await;
        let shared = make_folder(&machine, &leads, "shared").await;
        let saved_outside = make_folder(&machine, &leads, "saved-outside").await;
        let opening = make_folder(&machine, &leads, "opening").await;
        let anew = make_folder(&machine, &leads, "anew").await;
        let added = make_folder(&machine, &leads, "added").await;
        let worked_in = make_folder(&machine, &leads, "worked-in").await;
        let mut kept = vec![
            leads.clone(),
            scratch.clone(),
            existing,
            replaced.clone(),
            remade.clone(),
            filled.clone(),
            elsewhere,
            nested,
            shared.clone(),
            saved_outside.clone(),
            opening.clone(),
            anew.clone(),
            added.clone(),
            worked_in.clone(),
        ];
        for folder in gone.iter().chain([&both]).chain(&kept) {
            load_opened_in(&sessions, &root, Load::Unsaved, folder).await;
        }
        let saved = make_folder(&machine, &leads, "saved").await;
        let adding = load_opened_in(&sessions, &root, Load::Saved, &saved).await;
        let followed = make_folder(&machine, &leads, "followed").await;
        let following = load_opened_in(&sessions, &root, Load::Unsaved, &followed).await;
        let _follower = following.feed.attach(ResumeFrom::default());

        let moved = leads.join("moved");
        std::fs::rename(&replaced, &moved).unwrap();
        std::fs::create_dir(&replaced).unwrap();
        // Which a filesystem may give the removed one's inode.
        std::fs::remove_dir(&remade).unwrap();
        std::fs::create_dir(&remade).unwrap();
        std::fs::remove_dir(&anew).unwrap();
        assert_eq!(make_folder(&machine, &leads, "anew").await, anew);
        let add = SessionConfigureParams {
            session: session_to_wire(adding.id.clone()),
            change: SessionChange::AddDirectory { path: added },
        };
        sessions.configure(add).await.unwrap();
        let mut works_there = waiting_in(&worked_in);
        std::fs::write(filled.join("notes.md"), "").unwrap();
        kept.extend([saved, followed, moved]);
        let other = JobRecord::new_session(JobId::generate(), shared, rho_sdk::SessionId::new());
        sessions.jobs.register(other).unwrap();
        // As a rho outside the daemon saves one, which no job names.
        let saved_in = crate::session::session_root_in(&home)
            .join(crate::session::workspace_key(&saved_outside));
        std::fs::create_dir_all(&saved_in).unwrap();
        std::fs::write(saved_in.join("session.jsonl"), "").unwrap();
        let (_, _opening) = sessions.workspace_to_open(&opening).unwrap();

        drops.run(&sessions).await;
        works_there.kill().unwrap();
        works_there.wait().unwrap();

        let there = |folders: &[PathBuf]| -> Vec<PathBuf> {
            let there = folders.iter().filter(|folder| folder.is_dir());
            there.cloned().collect()
        };
        // Forgotten here, as no session is saved in this home, where the
        // check for deleted ones finds nothing to go by.
        let mut jobs = sessions.jobs.list();
        jobs.retain(|job| gone.contains(&job.workspace) || job.workspace == filled);
        assert_eq!(
            (there(&gone), there(&kept), jobs.len()),
            (Vec::new(), kept.clone(), 0),
            "{drops:?}"
        );
    }
}

// Covers: with `leads` a symlink out of the rho home, a folder made through
// it stays, and so does one whose root moved out of the rho home and left a
// symlink behind (#2533).
// Owner: daemon session teardown.
#[cfg(unix)]
#[tokio::test]
async fn a_dropped_session_never_takes_a_folder_through_a_symlink() {
    use std::os::unix::fs::symlink;

    let (root, home, outside) = (
        TempDir::new().unwrap(),
        TempDir::new().unwrap(),
        TempDir::new().unwrap(),
    );
    let home = rho_other_agents::paths::canonicalize(home.path()).unwrap();
    symlink(outside.path(), home.join("leads")).unwrap();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(&home).unwrap()));
    let sessions = Sessions::new(jobs, &home, ScriptedForge::new());
    let machine = Machine::hosting(&home, &sessions);
    let through_root = make_folder(&machine, &home.join("leads"), "lead").await;
    let scratch = home.join("scratch");
    let moved_away = make_folder(&machine, &scratch, "session").await;
    for folder in [&through_root, &moved_away] {
        load_opened_in(&sessions, &root, Load::Unsaved, folder).await;
    }
    let moved = outside.path().join("moved");
    std::fs::rename(&scratch, &moved).unwrap();
    symlink(&moved, &scratch).unwrap();

    Drops::IdleSweep.run(&sessions).await;

    assert!(sessions.loaded().is_empty());
    assert_eq!(
        [&through_root, &moved_away].map(|folder| folder.is_dir()),
        [true; 2]
    );
}
