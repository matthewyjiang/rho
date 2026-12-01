use std::{collections::BTreeMap, path::PathBuf};

use pretty_assertions::assert_eq;

use super::beyond_kept;
use crate::{
    app::daemon_host::jobs::{JobId, JobRecord, JobState, TurnEnd},
    workflow::RunId,
};

// Covers: past the cap the daemon forgets the oldest ended subagent and
// workflow runs, never a session job, a run still under way, or a run a
// kept job descends from, such as a workflow drive whose agent node is
// still running or kept; a drive goes with its nodes.
// Owner: daemon job retention.
#[test]
fn forgets_only_the_oldest_ended_runs_no_kept_job_needs() {
    let ended = || JobState::Ended(TurnEnd::Completed);
    let at = |created_at, state, record: JobRecord| JobRecord {
        created_at,
        state,
        ..record
    };
    let workspace = PathBuf::from("/work");
    let session = at(
        0,
        ended(),
        JobRecord::new_session(
            JobId::generate(),
            workspace.clone(),
            rho_sdk::SessionId::new(),
        ),
    );
    let subagent = |created_at, state, parent: &JobRecord| {
        at(
            created_at,
            state,
            JobRecord::new_subagent(
                parent.id.clone(),
                workspace.clone(),
                /*session*/ None,
                "run".into(),
                /*worktree*/ None,
            ),
        )
    };
    let workflow = |created_at, parent: &JobRecord| {
        at(
            created_at,
            ended(),
            JobRecord::new_workflow(parent.id.clone(), workspace.clone(), RunId::new()),
        )
    };
    let drive = workflow(1, &session);
    let node = subagent(2, JobState::Running, &drive);
    let ended_drive = workflow(3, &session);
    let oldest = subagent(4, ended(), &session);
    let older = subagent(5, ended(), &session);
    let ended_node = subagent(6, ended(), &ended_drive);
    let newer = subagent(7, ended(), &session);
    let newest = workflow(8, &session);
    let id = |record: &JobRecord| record.id.clone();
    let cases = [
        (3, vec![id(&oldest), id(&older)]),
        (6, vec![]),
        (
            1,
            vec![
                id(&ended_drive),
                id(&oldest),
                id(&older),
                id(&ended_node),
                id(&newer),
            ],
        ),
    ];
    let jobs: BTreeMap<_, _> = [
        session,
        drive,
        node,
        ended_drive,
        oldest,
        older,
        ended_node,
        newer,
        newest,
    ]
    .into_iter()
    .map(|record| (record.id.clone(), record))
    .collect();

    for (kept, expected) in cases {
        assert_eq!(beyond_kept(&jobs, kept), expected, "kept {kept}");
    }
}
