use std::{
    path::PathBuf,
    time::{Duration, UNIX_EPOCH},
};

use pretty_assertions::assert_eq;

use super::{job_changes, BuiltJobs, TurnClocks};
use crate::{
    FinishedJobs, JobChangedParams, JobId, JobKind, JobListParams, JobListResponse, JobLive,
    JobState, JobSummary, ModelRef,
};

fn job(id: &str, created_at: u64, state: JobState) -> JobSummary {
    JobSummary {
        id: JobId::new(id),
        kind: JobKind::Subagent,
        state,
        workspace: PathBuf::from("/work"),
        parent: None,
        parent_address: None,
        started_by_machine: None,
        grant: None,
        grant_limit: None,
        session: None,
        run: None,
        workflow_run: None,
        result_pending: false,
        created_at,
        updated_at: created_at,
        error: None,
        queue: None,
        live: None,
        worktree: None,
        worktree_stale: false,
        child: None,
        seen: Default::default(),
        prompted_by: None,
        waiting: None,
        agent: None,
        engine: None,
        title: None,
        bot_channel: None,
    }
}

fn list(jobs: &[&JobSummary]) -> JobListResponse {
    JobListResponse {
        jobs: jobs.iter().map(|job| (*job).clone()).collect(),
    }
}

fn listed(finished: FinishedJobs, list: &JobListResponse) -> JobListResponse {
    list.clone().listed(finished)
}

// Covers: a follower that applies each `rho/job/changed` to its answer holds
// what a fresh list would answer, for either finished choice; a followed
// job that finishes is sent once more, finished, and a job the daemon
// forgot is removed only if the follower had it.
// Owner: protocol job forwarding.
#[test]
fn applied_changes_hold_what_a_fresh_list_answers() {
    use FinishedJobs::{Include, Omit};
    use JobState::{Completed, Running, WaitingForInput};
    let running = job("a", 1, Running);
    let waiting = job("a", 1, WaitingForInput);
    let done = job("a", 1, Completed);
    let old_done = job("b", 0, Completed);
    let started = job("c", 2, Running);
    let pending = JobSummary {
        result_pending: true,
        ..job("w", 3, Completed)
    };
    let delivered = job("w", 3, Completed);
    let cases = [
        // (finished, sent, next, the change sent)
        (
            Omit,
            list(&[&running]),
            list(&[&running]),
            JobChangedParams::default(),
        ),
        (
            Omit,
            list(&[&old_done, &running]),
            list(&[&old_done, &waiting, &started]),
            JobChangedParams::new(vec![waiting.clone(), started.clone()], vec![]),
        ),
        (
            Omit,
            list(&[&running]),
            list(&[&done]),
            JobChangedParams::new(vec![done.clone()], vec![]),
        ),
        (
            Omit,
            list(&[&old_done, &running]),
            list(&[&running]),
            JobChangedParams::default(),
        ),
        (
            Include,
            list(&[&old_done, &running]),
            list(&[&running]),
            JobChangedParams::new(vec![], vec![JobId::new("b")]),
        ),
        (
            Omit,
            list(&[&pending]),
            list(&[&delivered]),
            JobChangedParams::new(vec![delivered.clone()], vec![]),
        ),
        (
            Omit,
            list(&[&done]),
            list(&[&running]),
            JobChangedParams::new(vec![running.clone()], vec![]),
        ),
        (
            Include,
            list(&[&started]),
            list(&[&old_done, &started]),
            JobChangedParams::new(vec![old_done.clone()], vec![]),
        ),
    ];
    for (finished, sent, next, change) in cases {
        let changed = job_changes(finished, &sent, &next, PartialEq::eq);
        assert_eq!(changed, change, "{finished:?} {sent:?} -> {next:?}");
        let mut applied = listed(finished, &sent);
        applied.apply(changed);
        assert_eq!(
            listed(finished, &applied),
            listed(finished, &next),
            "{finished:?}"
        );
    }
}

/// A list built `at` milliseconds after some moment, of one job in `state`
/// whose turn has run `elapsed` milliseconds, if one is under way.
fn built(at: u64, state: JobState, elapsed: Option<u64>) -> BuiltJobs {
    let running = JobSummary {
        live: Some(JobLive {
            background: Vec::new(),
            title: None,
            model: ModelRef {
                provider: "xai".into(),
                model: "grok-fixture".into(),
            },
            turn_elapsed_ms: elapsed,
            usage: None,
            activity: None,
            inputs: Vec::new(),
        }),
        ..job("a", 1, state)
    };
    BuiltJobs::new(
        list(&[&running]),
        UNIX_EPOCH + Duration::from_secs(1_000_000) + Duration::from_millis(at),
    )
}

// Covers: a client that counts the turns' time itself is sent a job again
// only when what it counts is wrong by over a second, however far apart the
// lists are built, and from then on by the time sent last. A client that
// does not is sent it each time.
// Owner: protocol job forwarding.
#[test]
fn a_turns_time_is_sent_again_only_when_the_client_counts_wrong() {
    type Look = (u64, Option<u64>, bool);
    let cases: [(&str, &[Look]); 8] = [
        // (built at, the turn's time, whether it is sent), the answer first
        (
            "looks far apart",
            &[
                (0, Some(5_000), true),
                (500, Some(5_500), false),
                (10_500, Some(15_490), false),
                (20_500, Some(25_510), false),
            ],
        ),
        (
            "small errors add up",
            &[
                (0, Some(5_000), true),
                (10_000, Some(14_400), false),
                (20_000, Some(23_800), true),
                (30_000, Some(33_200), false),
            ],
        ),
        (
            "another turn ran longer while the connection stalled",
            &[(0, Some(5_000), true), (60_000, Some(20_000), true)],
        ),
        (
            "the daemon's machine slept",
            &[
                (0, Some(5_000), true),
                (600_000, Some(5_500), true),
                (600_500, Some(6_000), false),
            ],
        ),
        (
            "the wall clock was set back",
            &[
                (600_000, Some(5_000), true),
                (0, Some(5_500), true),
                (500, Some(6_000), false),
            ],
        ),
        (
            "a short turn started over",
            &[(0, Some(500), true), (400, Some(300), true)],
        ),
        (
            "a turn ends",
            &[
                (0, Some(5_000), true),
                (500, None, true),
                (900, None, false),
            ],
        ),
        (
            "a turn starts",
            &[
                (0, None, true),
                (500, Some(100), true),
                (1_000, Some(600), false),
            ],
        ),
    ];
    // The time goes on while a turn is queued or waits for input.
    for state in [
        JobState::Running,
        JobState::Queued,
        JobState::WaitingForInput,
    ] {
        for (case, looks) in cases {
            let looks: Vec<_> = looks
                .iter()
                .map(|(at, elapsed, sent)| (built(*at, state, *elapsed), *sent))
                .collect();
            let mut clocks = TurnClocks::of(&looks[0].0);
            for pair in looks.windows(2) {
                let ((sent, _), (next, goes)) = (&pair[0], &pair[1]);
                let whole = JobChangedParams::new(next.list.jobs.clone(), vec![]);
                let expected = if *goes {
                    whole.clone()
                } else {
                    JobChangedParams::default()
                };
                assert_eq!(
                    clocks.changes(FinishedJobs::Omit, sent, next),
                    expected,
                    "{case}, {state:?}, {:?}",
                    next.at
                );
                if sent.list != next.list {
                    assert_eq!(
                        job_changes(FinishedJobs::Omit, &sent.list, &next.list, PartialEq::eq),
                        whole,
                        "not counted: {case}"
                    );
                }
            }
        }
    }
}

// Covers: a list asked for some sessions holds their jobs, finished ones too,
// and no other's; one that names none holds every job.
// Owner: protocol job list query.
#[test]
fn a_list_read_once_holds_the_jobs_of_the_sessions_it_names() {
    let session = |id: &str| Some(crate::SessionId::new(id));
    let of = |id, session| JobSummary {
        session,
        ..job(id, 1, JobState::Completed)
    };
    let (first, again) = (of("a", session("s")), of("b", session("s")));
    let (other, none) = (of("c", session("t")), of("d", None));
    let all = list(&[&first, &again, &other, &none]);
    let asked = |sessions| JobListParams::of_sessions(sessions).read_once(all.clone());

    assert_eq!(
        asked(vec![crate::SessionId::new("s")]),
        list(&[&first, &again])
    );
    assert_eq!(asked(vec![]), all);
}
