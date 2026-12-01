use pretty_assertions::assert_eq;
use rho_protocol as wire;

use super::replay;
use crate::{
    app::daemon_host::jobs::{JobState, TurnEnd},
    subagent::{RunState, RunStatus},
};

// Covers: a replayed external run ends as its job did while the daemon
// knows the job, else as its status says, and as interrupted when its
// status never ended, as when the daemon that ran it died mid-run.
// Owner: daemon session observe (engine replay).
#[test]
fn a_replayed_run_ends_as_its_job_or_status_did() {
    let ended = |state: RunState, job: Option<TurnEnd>| {
        let status = RunStatus {
            state,
            ..RunStatus::default()
        };
        replay(&status, &[], wire::PermissionMode::Bypass, job)
            .attach(/*after*/ None)
            .job
    };
    let shown = |end: TurnEnd| wire::JobState::from(&JobState::Ended(end));

    assert_eq!(
        [
            ended(RunState::Ok, /*job*/ None),
            ended(RunState::Stopped, /*job*/ None),
            ended(RunState::Running, /*job*/ None),
            ended(RunState::Stopped, Some(TurnEnd::Interrupted)),
        ],
        [
            shown(TurnEnd::Completed),
            shown(TurnEnd::Cancelled),
            shown(TurnEnd::Interrupted),
            shown(TurnEnd::Interrupted),
        ]
    );
}
