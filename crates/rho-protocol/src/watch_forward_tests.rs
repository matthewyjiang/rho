use std::path::PathBuf;

use pretty_assertions::assert_eq;

use super::job_changes;
use crate::{
    FinishedJobs, JobChangedParams, JobId, JobKind, JobListResponse, JobState, JobSummary,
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
        let changed = job_changes(finished, &sent, &next);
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
