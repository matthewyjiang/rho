use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;
use crate::{
    app::daemon_host::jobs::{JobEvent, JobState, JobStore, TurnRecord},
    caller_context::CallerContext,
};

// Covers: when a session's work was over, from the facts kept: its linked
// pull requests merged and nothing it started runs, or it reported so with
// none left unmerged, the later of the two, and nothing runs that a later
// silent turn may have started; and no turn runs, no person wrote,
// no turn failed or asked for something, and no branch waits to be read since;
// nor while something of it waits.
// Owner: job registry (finished work)
#[test]
fn the_work_is_over_as_the_kept_facts_say() {
    const AT: u64 = 1_000;
    let merged = Standing {
        all_merged_at: Some(AT),
        last_forge_merged_at: Some(AT - 5),
        unmerged: false,
    };
    let no_forge_time = Standing {
        last_forge_merged_at: None,
        ..merged
    };
    let open = Standing {
        unmerged: true,
        ..Standing::default()
    };
    let none = Standing::default();
    let work = |facts| Work {
        facts,
        ..Work::default()
    };
    let nothing = WorkFacts::default();
    let person = |at| WorkFacts {
        person_at: Some(at),
        ..nothing
    };
    let asked = |at| WorkFacts {
        asked_at: Some(at),
        ..nothing
    };
    let reported = WorkFacts {
        reported_at: Some(AT + 5),
        ..nothing
    };
    let silent = WorkFacts {
        silent_at: Some(AT + 6),
        ..reported
    };
    let unread = WorkFacts {
        unread_at: Some(AT + 5),
        ..reported
    };
    let failed = |at| WorkFacts {
        failed_at: Some(at),
        ..nothing
    };
    let waits = |facts| Work {
        waits: true,
        ..work(facts)
    };
    let busy = Work {
        turn_under_way: true,
        ..Work::default()
    };
    let started = |facts| Work {
        started_runs: true,
        ..work(facts)
    };
    let cut_off = |facts, at| Work {
        cut_off_at: Some(at),
        ..work(facts)
    };
    let cases = [
        ("nothing linked", work(nothing), none, None),
        ("one unmerged", work(nothing), open, None),
        ("all merged", work(nothing), merged, Some(AT)),
        ("a turn runs", busy, merged, None),
        ("started work runs", started(nothing), merged, None),
        (
            "started work was cut off before the merge",
            cut_off(nothing, AT - 6),
            merged,
            Some(AT),
        ),
        (
            "started work was cut off since, before the merge was found",
            cut_off(nothing, AT - 5),
            merged,
            None,
        ),
        (
            "started work was cut off, and when it merged is not known",
            cut_off(nothing, AT - 6),
            no_forge_time,
            None,
        ),
        (
            "a person wrote before",
            work(person(AT - 1)),
            merged,
            Some(AT),
        ),
        ("a person wrote since", work(person(AT)), merged, None),
        ("a turn asked before", work(asked(AT - 1)), merged, Some(AT)),
        ("a turn asked since", work(asked(AT)), merged, None),
        (
            "a turn failed before",
            work(failed(AT - 1)),
            merged,
            Some(AT),
        ),
        ("a turn failed since", work(failed(AT)), merged, None),
        ("something waits", waits(nothing), merged, None),
        ("reported, something waits", waits(reported), none, None),
        ("reported", work(reported), none, Some(AT + 5)),
        ("reported, one unmerged", work(reported), open, None),
        (
            "reported, started work runs",
            started(reported),
            none,
            Some(AT + 5),
        ),
        ("reported, then silent", work(silent), none, Some(AT + 5)),
        (
            "reported, then silent, started work runs",
            started(silent),
            none,
            None,
        ),
        (
            "reported after the merge",
            work(reported),
            merged,
            Some(AT + 5),
        ),
        ("branches not read since", work(unread), merged, None),
    ];
    for (case, work, links, expected) in cases {
        assert_eq!(work.finished_at(links), expected, "{case}");
    }
}

// Covers: a session's own job tells that its work can't be over, as while its
// turn runs, so the daemon goes over all jobs only for one that may be, whose
// started job then keeps it open. A miss of either shows a session wrong.
// Owner: job registry (finished work)
#[test]
fn a_sessions_own_job_tells_whether_it_may_be_over() {
    let merged = Standing {
        all_merged_at: Some(1),
        ..Standing::default()
    };
    let home = TempDir::new().unwrap();
    let jobs = JobRegistry::open(JobStore::open(home.path()).unwrap());
    let [session, other] = [(); 2].map(|()| rho_sdk::SessionId::new());
    let [id, _] = [&session, &other].map(|session| {
        let job = JobRecord::new_session(JobId::generate(), "/work".into(), session.clone());
        let id = job.id.clone();
        jobs.register(job).unwrap();
        id
    });
    let looks = || {
        let listed = jobs.listing_of([session.as_str()]);
        let over = listed[0].work.finished_at(merged).is_some();
        let merged = HashMap::from([(session.clone(), merged)]);
        let may = |standings| jobs.may_be_over(&id, standings).unwrap().1;
        (may(&HashMap::new()), may(&merged), over)
    };
    let turn = TurnRecord::starting(/*key_digest*/ None);
    jobs.start_turn(&id, turn, CallerContext::ROOT).unwrap();
    assert_eq!(looks(), (false, false, false), "at work");
    jobs.record(&id, JobEvent::TurnEnded(TurnEnd::Completed))
        .unwrap();
    assert_eq!(looks(), (false, true, true), "its turn ended");
    let run = JobRecord::new_subagent(
        id.clone(),
        "/work".into(),
        /*session*/ None,
        "run".into(),
        /*worktree*/ None,
    );
    jobs.register(run).unwrap();
    assert_eq!(looks(), (false, true, false), "what it started runs");
}

// Covers: a worker a restart cut off no longer keeps the session that started
// it active once it is deleted, though its worktree stays, and the daemon looks
// at that session again. It would stay active for good, as nothing else ends
// the wait, or show so to a client that has it open.
// Owner: job registry (finished work)
#[test]
fn a_deleted_worker_that_was_cut_off_holds_nothing_open() {
    let (home, worktree) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let jobs = JobRegistry::open(JobStore::open(home.path()).unwrap());
    let [session, worker] = [(); 2].map(|()| rho_sdk::SessionId::new());
    let mut job = JobRecord::new_session(JobId::generate(), "/work".into(), session.clone());
    job.seen.turn_ended_at_ms = Some(1);
    let id = job.id.clone();
    jobs.register(job).unwrap();
    let mut job = JobRecord::new_session(JobId::generate(), "/work".into(), worker.clone());
    job.parent = Some(id.clone());
    job.state = JobState::Ended(TurnEnd::Interrupted);
    job.worktree = Some(rho_protocol::SessionWorktree {
        path: worktree.path().to_owned(),
        branch: "rho/worker".into(),
        origin: "/work".into(),
    });
    jobs.register(job).unwrap();
    let mut moves = jobs.take_work_moves().unwrap();
    while moves.try_recv().is_ok() {}
    let merged = Standing {
        all_merged_at: Some(2),
        ..Standing::default()
    };
    let done = || {
        let listed = jobs.listing_of([session.as_str()]);
        listed[0].work.finished_at(merged).is_some()
    };

    let cut_off = done();
    jobs.forget_sessions(&[&worker]).unwrap();
    assert_eq!((cut_off, done()), (false, true));
    assert_eq!(moves.try_recv(), Ok(id));
}

// Covers: work that a restart, or a crash, cut off keeps the session that
// started it active, whatever kind of job it was, until a turn of the session
// ends. One that reported done before a turn that told nothing started it would
// otherwise show as done with its work lost.
// Owner: job registry (finished work)
#[test]
fn work_a_daemons_end_cut_off_is_open_until_the_next_turn() {
    type Started = fn(&JobId) -> JobRecord;
    let run = |parent: &JobId| {
        let (session, worktree) = (None, None);
        JobRecord::new_subagent(
            parent.clone(),
            "/work".into(),
            session,
            "run".into(),
            worktree,
        )
    };
    let workflow = |parent: &JobId| {
        JobRecord::new_workflow(
            parent.clone(),
            "/work".into(),
            crate::workflow::RunId::new(),
        )
    };
    let worker = |parent: &JobId| {
        let session = rho_sdk::SessionId::new();
        let mut job = JobRecord::new_session(JobId::generate(), "/work".into(), session);
        job.parent = Some(parent.clone());
        job.state = JobState::Running;
        job
    };
    let kinds: [(&str, Started); 3] = [
        ("subagent", run),
        ("workflow", workflow),
        ("worker", worker),
    ];
    for (kind, started) in kinds {
        for clean in [true, false] {
            let home = TempDir::new().unwrap();
            let open = || JobRegistry::open(JobStore::open(home.path()).unwrap());
            let session = rho_sdk::SessionId::new();
            let job = JobRecord::new_session(JobId::generate(), "/work".into(), session.clone());
            let id = job.id.clone();
            let turn = |jobs: &JobRegistry, left| {
                let turn = TurnRecord::starting(/*key_digest*/ None);
                jobs.start_turn(&id, turn, CallerContext::ROOT).unwrap();
                let ended = jobs.work_left(&id, left).unwrap();
                jobs.branches_read(&id, ended);
                jobs.record(&id, JobEvent::TurnEnded(TurnEnd::Completed))
                    .unwrap();
            };
            let done = |jobs: &JobRegistry| {
                let listed = jobs.listing_of([session.as_str()]);
                listed[0].work.finished_at(Standing::default()).is_some()
            };
            let jobs = open();
            jobs.register(job).unwrap();
            turn(&jobs, Left::Done);
            let reported = done(&jobs);
            jobs.register(started(&id)).unwrap();
            turn(&jobs, Left::AsItWas);
            let runs = done(&jobs);
            if clean {
                jobs.close();
            }
            drop(jobs);
            let jobs = open();
            let cut = done(&jobs);
            turn(&jobs, Left::AsItWas);
            // A job keeps whole seconds: the turn ended in a later one.
            let ended = jobs.lock()[&id].seen.turn_ended_at_ms.unwrap();
            jobs.lock().get_mut(&id).unwrap().seen.turn_ended_at_ms = Some(ended + 1000);
            assert_eq!(
                (reported, runs, cut, done(&jobs)),
                (true, false, false, true),
                "{kind}, clean: {clean}"
            );
        }
    }
}

// Covers: a turn that failed after the merge, or that the daemon's end cut
// short, a crash included, which only the next daemon records, keeps the
// session active until a later one completes, not only until one is cancelled
// before it began.
// Owner: job registry (finished work)
#[test]
fn a_failure_stands_until_a_turn_completes() {
    use TurnEnd::{Cancelled, Completed, Interrupted};
    let failed = || TurnEnd::Failed("boom".into());
    let merged = Standing {
        all_merged_at: Some(1),
        ..Standing::default()
    };
    let (began, not_begun) = (true, false);
    let cases = [
        (vec![(failed(), began)], None),
        (vec![(failed(), began), (Cancelled, not_begun)], None),
        (vec![(Completed, began), (Interrupted, began)], None),
        (vec![(Interrupted, began), (Completed, began)], Some(1)),
        (vec![(failed(), began), (Completed, began)], Some(1)),
        (vec![(Completed, began), (Cancelled, not_begun)], Some(1)),
        (vec![(Completed, began), (Cancelled, began)], None),
    ];
    for (turns, finished) in cases {
        let home = TempDir::new().unwrap();
        let jobs = JobRegistry::open(JobStore::open(home.path()).unwrap());
        let session = rho_sdk::SessionId::new();
        let job = JobRecord::new_session(JobId::generate(), "/work".into(), session.clone());
        let id = job.id.clone();
        jobs.register(job).unwrap();
        for (end, began) in &turns {
            let turn = TurnRecord::starting(/*key_digest*/ None);
            let named = turn.id.clone();
            jobs.start_turn(&id, turn, CallerContext::ROOT).unwrap();
            if *began {
                jobs.turn_began(&id, &named, /*message*/ None);
            }
            jobs.record(&id, JobEvent::TurnEnded(end.clone())).unwrap();
        }
        let listing = &jobs.listing_of([session.as_str()])[0];
        assert_eq!(listing.work.finished_at(merged), finished, "{turns:?}");

        let turn = TurnRecord::starting(/*key_digest*/ None);
        let named = turn.id.clone();
        jobs.start_turn(&id, turn, CallerContext::ROOT).unwrap();
        jobs.turn_began(&id, &named, /*message*/ None);
        drop(jobs);
        let after_a_crash = JobRegistry::open(JobStore::open(home.path()).unwrap());
        let listing = &after_a_crash.listing_of([session.as_str()])[0];
        assert_eq!(listing.work.finished_at(merged), None, "crash: {turns:?}");
    }
}
