use std::path::PathBuf;

use futures_util::FutureExt;
use pretty_assertions::assert_eq;
use tempfile::TempDir;

use crate::{
    app::daemon_host::jobs::{JobId, JobRecord, JobRegistry, JobStore, TurnRecord},
    caller_context::CallerContext,
};

// Covers: a job followed twice, as while its last turn ends and its next one
// starts, still tells the second follower once the first is gone, and nothing
// is kept of a job no one follows, or every turn would leave an entry.
// Owner: daemon job registry.
#[test]
fn a_job_is_followed_until_its_last_follower_is_gone() {
    let home = TempDir::new().unwrap();
    let jobs = JobRegistry::open(JobStore::open(home.path()).unwrap());
    let record = JobRecord::new_session(
        JobId::generate(),
        PathBuf::from("/work"),
        rho_sdk::SessionId::new(),
    );
    let job = record.id.clone();
    jobs.register(record).unwrap();

    let (ending, starting) = (jobs.follow_alone(&job), jobs.follow_alone(&job));
    drop(ending);
    let mut changed = Box::pin(starting.changed());
    changed.as_mut().enable();
    jobs.start_turn(
        &job,
        TurnRecord::starting(/*key*/ None),
        CallerContext::ROOT,
    )
    .unwrap();
    let told = changed.as_mut().now_or_never().is_some();
    drop(changed);
    drop(starting);

    assert_eq!((told, jobs.followers.lock().len()), (true, 0));
}
