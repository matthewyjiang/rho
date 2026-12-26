use std::{collections::HashSet, path::PathBuf};

use pretty_assertions::assert_eq;
use rho_protocol as wire;

use super::{child_role, job_summary, ParentJob};
use crate::{
    app::daemon_host::jobs::{JobAgent, JobId, JobRecord},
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

// Covers: a session job says what it runs as and shows as whoever started
// it, so a client can tell a lead from the job list alone, while `child`
// still means that another job started it; a job whose agent no daemon
// recorded names none, and a subagent's stay in `child`.
// Owner: daemon job list (what each job runs as).
#[test]
fn every_session_job_names_what_it_runs_as() {
    let named = |record: JobRecord, agent: &str| JobRecord {
        agent: Some(JobAgent {
            id: agent.into(),
            engine: wire::AgentRuntime::ClaudeCli,
        }),
        title: Some("Ship it".into()),
        ..record
    };
    let lead = named(session(), "lead");
    let started = named(started_by(&lead), "worker");
    let subagent = named(subagent_of(&lead), "explorer");
    let unrecorded = session();
    let records = [lead, started, subagent, unrecorded];

    let parents = ParentJob::of(&records);
    let listed: Vec<_> = records
        .into_iter()
        .zip(parents)
        .map(|(record, parent)| {
            let job = job_summary(
                record,
                parent,
                /*queue*/ None,
                &HashSet::new(),
                /*live*/ None,
                /*awaits_work*/ false,
                /*worktree_stale*/ false,
            );
            (job.agent, job.engine, job.title, job.child)
        })
        .collect();

    let claude = wire::AgentRuntime::ClaudeCli;
    let child = |role, agent: &str| {
        Some(
            wire::ChildInfo::new(role)
                .running_as(agent, claude)
                .titled("Ship it"),
        )
    };
    let title = || Some("Ship it".to_owned());
    assert_eq!(
        listed,
        [
            (Some("lead".into()), Some(claude), title(), None),
            (
                Some("worker".into()),
                Some(claude),
                title(),
                child(wire::ChildRole::Started, "worker"),
            ),
            (
                None,
                None,
                None,
                child(wire::ChildRole::Delegated, "explorer")
            ),
            (None, None, None, None),
        ]
    );
}
