use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol as wire;

use super::{child_role, ParentJob};
use crate::{
    app::daemon_host::jobs::{JobId, JobRecord},
    workflow::RunId,
};

fn workspace() -> PathBuf {
    PathBuf::from("/work")
}

fn session() -> JobRecord {
    JobRecord::new_session(JobId::generate(), workspace(), rho_sdk::SessionId::new())
}

fn started_by(parent: &JobRecord) -> JobRecord {
    JobRecord {
        parent: Some(parent.id.clone()),
        ..session()
    }
}

fn subagent_of(parent: &JobRecord) -> JobRecord {
    JobRecord::new_subagent(
        parent.id.clone(),
        workspace(),
        Some(rho_sdk::SessionId::new()),
        "run".into(),
        /*worktree*/ None,
    )
}

// Covers: each job is described by what it is to the job that started it,
// from that parent's kind: a session another started is started, a subagent
// of a session or of another subagent is delegated, an agent node of a
// workflow drive is a workflow node, a subagent the session's agent runtime
// started is the runtime's, and a job whose parent the daemon forgot keeps
// its own kind's role; a client's job and a workflow drive are nobody's
// child.
// Owner: daemon job list (child roles).
#[test]
fn every_child_job_is_described_by_its_parent() {
    let client = session();
    let started = started_by(&client);
    let delegated = subagent_of(&client);
    let nested = subagent_of(&delegated);
    let drive = JobRecord::new_workflow(client.id.clone(), workspace(), RunId::new());
    let node = subagent_of(&drive);
    let forgotten = session();
    let orphan_subagent = subagent_of(&forgotten);
    let orphan_session = started_by(&forgotten);
    let runtime = JobRecord::new_runtime_child(
        started.id.clone(),
        workspace(),
        Some(rho_sdk::SessionId::new()),
        "run".into(),
    );
    let orphan_runtime = JobRecord::new_runtime_child(
        forgotten.id.clone(),
        workspace(),
        Some(rho_sdk::SessionId::new()),
        "run".into(),
    );
    let records = [
        client,
        started,
        delegated,
        nested,
        drive,
        node,
        orphan_subagent,
        orphan_session,
        runtime,
        orphan_runtime,
    ];

    let roles: Vec<_> = records
        .iter()
        .zip(ParentJob::of(&records))
        .map(|(record, parent)| (parent, child_role(&record.subject, parent)))
        .collect();

    assert_eq!(
        roles,
        [
            (ParentJob::Client, None),
            (ParentJob::Agent, Some(wire::ChildRole::Started)),
            (ParentJob::Agent, Some(wire::ChildRole::Delegated)),
            (ParentJob::Agent, Some(wire::ChildRole::Delegated)),
            (ParentJob::Agent, None),
            (ParentJob::Workflow, Some(wire::ChildRole::WorkflowNode)),
            (ParentJob::Forgotten, Some(wire::ChildRole::Delegated)),
            (ParentJob::Forgotten, Some(wire::ChildRole::Started)),
            (ParentJob::Agent, Some(wire::ChildRole::Runtime)),
            (ParentJob::Forgotten, Some(wire::ChildRole::Runtime)),
        ]
    );
}
