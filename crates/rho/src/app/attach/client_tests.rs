use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol::{JobId, JobKind, JobState, JobSummary, SessionId};

use super::{resolve, Target};

fn job(id: &str, kind: JobKind, parent: Option<&str>, session: Option<&str>) -> JobSummary {
    JobSummary {
        id: JobId::new(id),
        kind,
        state: JobState::Running,
        workspace: PathBuf::from(format!("/work/{id}")),
        parent: parent.map(JobId::new),
        parent_address: None,
        started_by_machine: None,
        session: session.map(SessionId::new),
        run: None,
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
        child: None,
        seen: Default::default(),
        prompted_by: None,
        waiting: None,
        agent: None,
        engine: None,
        title: None,
        awaits_work: false,
        bot_channel: None,
    }
}

// Covers: an id names a session by its job's id or its own; a subagent
// run, a workflow's agent node included, by its job's id or the id of the
// session it writes, the run under way when several wrote it, and an
// ended run of that session is refused, naming the one under way; a run on
// another runtime and a workflow run's drive
// are refused, naming the session they run in; an id no job has is taken
// as a session id for the daemon to reopen.
// Owner: rho attach id resolution (unit).
#[test]
fn an_id_names_a_session_or_a_run() {
    let jobs = [
        job(
            "session-job",
            JobKind::Session,
            None,
            Some("parent-session"),
        ),
        job("workflow-job", JobKind::Workflow, Some("session-job"), None),
        // The node runs again in the same session. Both attempts began in
        // the same second, so the list holds them in either order.
        job(
            "node-job-again",
            JobKind::Subagent,
            Some("workflow-job"),
            Some("node-session"),
        ),
        JobSummary {
            state: JobState::Completed,
            ..job(
                "node-job",
                JobKind::Subagent,
                Some("workflow-job"),
                Some("node-session"),
            )
        },
        job("cli-job", JobKind::Subagent, Some("session-job"), None),
        job("orphan-job", JobKind::Subagent, Some("gone"), None),
    ];
    let session = Ok(Target::Session(SessionId::new("parent-session")));
    let cases = [
        ("session-job", session.clone()),
        ("parent-session", session),
        (
            "node-job",
            Err("job node-job ended, and job node-job-again now runs in the same session; attach to that one".to_owned()),
        ),
        (
            "node-session",
            Ok(Target::Run {
                job: JobId::new("node-job-again"),
                session: SessionId::new("node-session"),
            }),
        ),
        (
            "workflow-job",
            Err("job workflow-job drives a workflow run, whose events are its agent nodes' jobs'; it runs in session parent-session".to_owned()),
        ),
        (
            "cli-job",
            Err("job cli-job is a subagent run on another runtime, which keeps no rho session to follow; it runs in session parent-session".to_owned()),
        ),
        (
            "orphan-job",
            Err("job orphan-job is a subagent run on another runtime, which keeps no rho session to follow".to_owned()),
        ),
        ("tui-session", Ok(Target::Session(SessionId::new("tui-session")))),
    ];
    for (id, expected) in cases {
        let resolved = resolve(&jobs, id).map_err(|exit| exit.to_string());
        assert_eq!(resolved, expected, "{id}");
    }
}
