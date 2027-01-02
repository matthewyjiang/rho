use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol::{ChildRole, JobId, JobKind, JobState, JobSummary};

use super::child_run;
use crate::tui::agent_rail::SubagentAttachTarget;

fn subagent(run: Option<&str>, child: Option<(ChildRole, &str)>) -> JobSummary {
    JobSummary {
        id: JobId::new("job"),
        kind: JobKind::Subagent,
        state: JobState::Running,
        workspace: PathBuf::from("/w"),
        started_by: Some(JobId::new("parent").into()),
        session: None,
        run: run.map(str::to_owned),
        workflow_run: None,
        result_pending: false,
        created_at: 0,
        updated_at: 0,
        error: None,
        queue: None,
        live: None,
        grant: None,
        grant_limit: None,
        worktree: None,
        worktree_stale: false,
        role: child.map(|(role, _)| role),
        seen: Default::default(),
        prompted_by: None,
        waiting: None,
        agent: child.map(|(_, agent)| agent.to_owned()),
        engine: None,
        title: None,
        bot_channel: None,
    }
}

// Covers: the list of sessions opens a run in place only for the job of a delegated
// subagent, or of one its parent's runtime started, that names its run, by
// the agent it ran as; a workflow node's job names its node, not a run, and
// a job that is no child opens none.
// Owner: daemon job reading, for opening a row.
#[test]
fn only_a_subagent_opens_its_run() {
    let delegated = (ChildRole::Delegated, "worker");
    let runtime = (ChildRole::Runtime, "claude");
    let node = (ChildRole::WorkflowNode, "worker");
    let cases = [
        (
            "delegated",
            subagent(Some("a1b2c3"), Some(delegated)),
            Some(SubagentAttachTarget {
                run_id: "a1b2c3".into(),
                agent_id: "worker".into(),
            }),
        ),
        ("delegated, no run", subagent(None, Some(delegated)), None),
        (
            "started by its parent's runtime",
            subagent(Some("d4e5f6"), Some(runtime)),
            Some(SubagentAttachTarget {
                run_id: "d4e5f6".into(),
                agent_id: "claude".into(),
            }),
        ),
        (
            "workflow node",
            subagent(Some("workflow:wf1:review:1"), Some(node)),
            None,
        ),
        ("no child", subagent(Some("a1b2c3"), None), None),
    ];
    for (case, job, want) in cases {
        assert_eq!(child_run(&job), want, "{case}");
    }
}
