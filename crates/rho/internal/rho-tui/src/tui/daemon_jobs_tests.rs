use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol::{
    Ask, ChildInfo, ChildRole, InputAsker, InputRequest, InputRequestId, JobChangedParams, JobId,
    JobKind, JobListResponse, JobLive, JobState, JobSummary, ModelRef, SessionId, SubagentRef,
};

use super::{apply_job_change, rail_jobs};
use crate::tui::{daemon_job::Waits, daemon_subagents::asking_runs};

const NOW: u64 = 1_000;

fn job(id: &str, kind: JobKind, parent: Option<&str>) -> JobSummary {
    JobSummary {
        id: JobId::new(id),
        kind,
        state: JobState::Running,
        workspace: PathBuf::from("/work"),
        parent: parent.map(JobId::new),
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
        bot_channel: None,
    }
}

fn session(id: &str, session: &str) -> JobSummary {
    JobSummary {
        session: Some(SessionId::new(session)),
        ..job(id, JobKind::Session, None)
    }
}

fn run(id: &str, parent: &str, state: JobState, updated_at: u64) -> JobSummary {
    JobSummary {
        state,
        updated_at,
        run: Some(format!("run-{id}")),
        ..job(id, JobKind::Subagent, Some(parent))
    }
}

fn live(inputs: Vec<InputRequest>) -> JobLive {
    JobLive {
        background: Vec::new(),
        title: None,
        model: ModelRef {
            provider: "xai".into(),
            model: "grok-fixture".into(),
        },
        turn_elapsed_ms: None,
        usage: None,
        activity: None,
        inputs,
    }
}

/// A question of the subagent run `run`, which the session `held_by` holds.
fn subagent_asks(run: Option<&str>, held_by: Option<&str>) -> InputRequest {
    InputRequest {
        id: InputRequestId(1),
        ask: Ask::Unknown,
        tool_call: None,
        timeout: None,
        asker: InputAsker::Subagent,
        subagent: run.map(|run| SubagentRef::new(run, None)),
        told_starter: held_by.is_some(),
        held_by: held_by.map(SessionId::new),
    }
}

// Covers: the rail shows the runs the followed session started itself,
// whatever order the jobs list in, and drops a finished run once it ended
// long enough ago unless its result is still owed to the session, so a
// workflow's agent nodes, another session's children and old history never
// show.
// Owner: daemon subagent rail (pure selection)
#[test]
fn the_rail_takes_the_sessions_live_and_just_ended_runs() {
    let jobs = [
        // Listed before its session: both began the same second.
        run("early", "mine", JobState::Running, 0),
        // A workflow's agent node, which the workflow panel shows.
        run("node", "workflow", JobState::Running, 0),
        job("workflow", JobKind::Workflow, Some("mine")),
        JobSummary {
            state: JobState::Completed,
            updated_at: NOW - 60,
            result_pending: true,
            ..job("owed", JobKind::Workflow, Some("mine"))
        },
        JobSummary {
            state: JobState::Completed,
            updated_at: NOW - 60,
            ..job("delivered", JobKind::Workflow, Some("mine"))
        },
        session("mine", "s1"),
        session("theirs", "s2"),
        run("live", "mine", JobState::Running, 0),
        run("queued", "mine", JobState::Queued, 0),
        run("old", "mine", JobState::Completed, NOW - 60),
        run("fresh", "mine", JobState::Failed, NOW - 3),
        run("foreign", "theirs", JobState::Running, 0),
        // A record from before jobs kept the run id.
        job("unnamed", JobKind::Subagent, Some("mine")),
    ];

    let rail = |kind| rail_jobs(&jobs, "s1", kind, NOW);
    assert_eq!(
        (
            rail(JobKind::Subagent)
                .into_iter()
                .filter_map(|job| job.run.as_deref())
                .collect::<Vec<_>>(),
            rail(JobKind::Workflow)
                .into_iter()
                .map(|job| job.id.as_str())
                .collect::<Vec<_>>(),
        ),
        (
            vec!["run-early", "run-live", "run-queued", "run-fresh"],
            vec!["workflow", "owed"],
        )
    );
}

// Covers: a session the followed session started shows while its turn is
// under way or it waits on a person, and for a while once it ended or went
// idle between turns, but not for good: between turns it otherwise waits on
// nobody, unlike a run still idle. A subagent's session the person prompted
// is not one: its run is listed.
// Owner: daemon agent rail (pure selection)
#[test]
fn the_rail_takes_the_sessions_it_started_while_their_turns_run() {
    let started = |id: &str, state, updated_at| JobSummary {
        state,
        updated_at,
        session: Some(SessionId::new(format!("session-{id}"))),
        ..job(id, JobKind::Session, Some("mine"))
    };
    let jobs = [
        session("mine", "s1"),
        started("working", JobState::Running, 0),
        started("asking", JobState::WaitingForInput, 0),
        started("waiting", JobState::Queued, 0),
        started("just_idle", JobState::Idle, NOW - 3),
        started("long_idle", JobState::Idle, NOW - 60),
        started("long_done", JobState::Completed, NOW - 60),
        // Its subagent asked a question after its turn ended.
        JobSummary {
            live: Some(live(vec![subagent_asks(None, None)])),
            ..started("idle_asking", JobState::Idle, NOW - 60)
        },
        run("idle_run", "mine", JobState::Idle, NOW - 60),
        JobSummary {
            child: Some(ChildInfo::new(ChildRole::Delegated)),
            ..started("reopened", JobState::Running, 0)
        },
    ];

    assert_eq!(
        (
            rail_jobs(&jobs, "s1", JobKind::Session, NOW)
                .into_iter()
                .map(|job| job.id.as_str())
                .collect::<Vec<_>>(),
            rail_jobs(&jobs, "s1", JobKind::Subagent, NOW)
                .into_iter()
                .map(|job| job.id.as_str())
                .collect::<Vec<_>>(),
        ),
        (
            vec!["working", "asking", "waiting", "just_idle", "idle_asking"],
            vec!["idle_run"],
        )
    );
}

// Covers: a push after the turn's last read wakes the owning session's
// rail once per new job, including a follow-up under the same run id.
// Owner: TUI followed job list
#[test]
fn a_late_subagent_wakes_its_parent_rail() {
    let mut list = JobListResponse {
        jobs: vec![session("other", "s2")],
    };
    let mut push = |jobs| apply_job_change(&mut list, JobChangedParams::new(jobs, vec![]));
    let child = run("first", "mine", JobState::Running, NOW);
    assert_eq!(
        push(vec![child.clone(), session("mine", "s1")]),
        [SessionId::new("s1")]
    );
    assert!(push(vec![run("first", "mine", JobState::Completed, NOW)]).is_empty());
    let follow_up = JobSummary {
        id: JobId::new("follow-up"),
        ..child
    };
    assert_eq!(push(vec![follow_up]), [SessionId::new("s1")]);
}

// Covers: a run with a question for a person waits on them, whatever else it
// asked a session and in whatever order, and only the followed session's own
// questions count.
// Owner: daemon subagent rail (pure selection)
#[test]
fn a_run_that_asks_a_person_waits_on_them_first() {
    let person = |run| subagent_asks(Some(run), None);
    let held = |run| subagent_asks(Some(run), Some("starter"));
    let asks = |job: JobSummary, inputs| JobSummary {
        live: Some(live(inputs)),
        ..job
    };
    let jobs = [
        asks(
            session("mine", "s1"),
            vec![
                person("person"),
                held("session"),
                person("person_first"),
                held("person_first"),
                held("person_last"),
                person("person_last"),
            ],
        ),
        asks(session("other", "s2"), vec![person("elsewhere")]),
    ];

    assert_eq!(
        asking_runs(&jobs, "s1"),
        [
            ("person", Waits::Person),
            ("session", Waits::Session),
            ("person_first", Waits::Person),
            ("person_last", Waits::Person),
        ]
        .map(|(run, waits)| (run.to_owned(), waits))
        .into()
    );
}
