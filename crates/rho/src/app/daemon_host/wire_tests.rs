use std::{collections::HashSet, path::PathBuf};

use pretty_assertions::assert_eq;
use rho_protocol as wire;

use super::{child_role, job_summary, ListedParent, ParentJob};
use crate::{
    app::daemon_host::jobs::{JobAgent, JobId, JobRecord, JobState, TurnEnd, TurnRecord},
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
        .zip(ListedParent::of(&records))
        .map(|(record, parent)| (parent.kind, child_role(&record.subject, parent.kind)))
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
// recorded names none, and a subagent's stay in `child`. One that a client
// prompted in a finished subagent's session has both, and its parent.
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
    let lead_id = wire::JobId::new(lead.id.to_string());
    let started = named(started_by(&lead), "worker");
    let subagent = named(subagent_of(&lead), "explorer");
    let unrecorded = session();
    let reopened = JobRecord {
        subagent_of: lead.subject.session().cloned(),
        state: JobState::Running,
        turn: Some(TurnRecord::starting(/*key*/ None)),
        ..named(session(), "explorer")
    };
    let lead_job = || Some(lead_id.clone());
    let records = [lead, started, subagent, unrecorded, reopened];

    let parents = ListedParent::of(&records);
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
                /*worktree_stale*/ false,
            );
            (job.parent, job.agent, job.engine, job.title, job.child)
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
            (None, Some("lead".into()), Some(claude), title(), None),
            (
                lead_job(),
                Some("worker".into()),
                Some(claude),
                title(),
                child(wire::ChildRole::Started, "worker"),
            ),
            (
                lead_job(),
                None,
                None,
                None,
                child(wire::ChildRole::Delegated, "explorer")
            ),
            (None, None, None, None, None),
            (
                lead_job(),
                Some("explorer".into()),
                Some(claude),
                title(),
                child(wire::ChildRole::Delegated, "explorer"),
            ),
        ]
    );
}

// Covers: the job of a finished subagent's session that ran a turn is still
// the subagent's: delegated, under the latest job of the session that
// started the subagent, or under none once the daemon knows none, and after a
// rewind, which leaves it idle with its turn kept; while one
// that ran no turn, whose idle would hide how the run ended, names nothing.
// Owner: daemon job list (reopened subagents' parents).
#[test]
fn a_subagents_session_prompted_again_is_still_the_subagents() {
    let starter = session();
    let starters_session = starter.subject.session().expect("its session").clone();
    let starter_again = JobRecord {
        created_at: starter.created_at + 1,
        ..JobRecord::new_session(JobId::generate(), workspace(), starters_session.clone())
    };
    let opened = |of: &rho_sdk::SessionId| JobRecord {
        subagent_of: Some(of.clone()),
        ..session()
    };
    let reopened = |of: &rho_sdk::SessionId, state| JobRecord {
        state,
        turn: Some(TurnRecord::starting(/*key*/ None)),
        ..opened(of)
    };
    let under = Some(starter_again.id.clone());
    let delegated = Some(wire::ChildRole::Delegated);
    let ended = || JobState::Ended(TurnEnd::Completed);
    let gone = rho_sdk::SessionId::new();
    let cases = [
        (
            reopened(&starters_session, JobState::Running),
            under.clone(),
            delegated,
        ),
        (
            reopened(&starters_session, ended()),
            under.clone(),
            delegated,
        ),
        (reopened(&gone, ended()), None, delegated),
        (
            reopened(&starters_session, JobState::Idle),
            under,
            delegated,
        ),
        (opened(&starters_session), None, None),
    ];
    let mut records = vec![starter, starter_again];
    records.extend(cases.iter().map(|(record, ..)| record.clone()));

    let named: Vec<_> = records
        .iter()
        .zip(ListedParent::of(&records))
        .skip(2)
        .map(|(record, parent)| (parent.id, child_role(&record.subject, parent.kind)))
        .collect();
    let expected: Vec<_> = cases
        .into_iter()
        .map(|(_, parent, role)| (parent, role))
        .collect();
    assert_eq!(named, expected);
}
