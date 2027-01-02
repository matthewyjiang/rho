use std::time::{Duration, Instant};

use pretty_assertions::assert_eq;
use rho_protocol::{
    JobChangedParams, JobId, JobKind, JobListResponse, JobLive, JobState, JobSummary, ModelRef,
};

use super::CountedJobs;

/// A session's job, whose turn has run `turn` milliseconds, if one is under
/// way.
pub(in crate::tui::daemon_requests) fn job(
    id: &str,
    state: JobState,
    turn: Option<u64>,
) -> JobSummary {
    JobSummary {
        id: JobId::new(id),
        kind: JobKind::Session,
        state,
        workspace: "/work".into(),
        parent: None,
        parent_address: None,
        started_by_machine: None,
        session: None,
        run: None,
        workflow_run: None,
        result_pending: false,
        created_at: 0,
        updated_at: 0,
        error: None,
        queue: None,
        live: Some(JobLive {
            background: Vec::new(),
            title: None,
            model: ModelRef {
                provider: "xai".into(),
                model: "grok-fixture".into(),
            },
            turn_elapsed_ms: turn,
            usage: None,
            activity: None,
            inputs: Vec::new(),
        }),
        grant: None,
        grant_limit: None,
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

// Covers: each running turn's time goes on from when its own job came, also
// while it is queued or waits for input. Another job's change does not set
// it back, its own job's time replaces the count, and a turn that ended has
// none.
// Owner: TUI job follow (pure count).
#[test]
fn a_turns_time_goes_on_from_when_its_job_came() {
    use JobState::{Completed, Queued, Running, WaitingForInput};
    let start = Instant::now();
    let after = |ms| start + Duration::from_millis(ms);
    let answer = vec![
        job("a", Running, Some(5_000)),
        job("b", WaitingForInput, Some(60_000)),
        job("c", Queued, Some(100)),
        job("d", Completed, None),
    ];
    let mut jobs = CountedJobs::new(JobListResponse { jobs: answer }, start);
    let shown = |jobs: &CountedJobs, ms| {
        let shown = jobs.at(after(ms)).into_iter();
        shown
            .map(|job| job.live.unwrap().turn_elapsed_ms)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        shown(&jobs, 3_000),
        [Some(8_000), Some(63_000), Some(3_100), None]
    );

    let change = JobChangedParams::new(vec![job("a", Running, Some(9_500))], vec![]);
    jobs.apply(change, after(4_000));
    assert_eq!(
        shown(&jobs, 4_500),
        [Some(10_000), Some(64_500), Some(4_600), None]
    );

    let change = JobChangedParams::new(vec![job("a", Completed, None)], vec![]);
    jobs.apply(change, after(5_000));
    assert_eq!(shown(&jobs, 9_000), [None, Some(69_000), Some(9_100), None]);
}
