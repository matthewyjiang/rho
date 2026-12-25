use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol::{
    Ask, InputAsker, InputRequest, InputRequestId, JobId, JobKind, JobLive, JobState, JobSummary,
    ModelRef, PromptedBy, SessionId, SessionSeen,
};

use super::{calling, state_of, Call, Calling, SessionState};
use crate::tui::UserWait;

/// Session `id`'s job, whose turn is in `state` or ended so at 5, unseen.
fn job(id: &str, state: JobState) -> JobSummary {
    JobSummary {
        id: JobId::new(format!("job-{id}")),
        kind: JobKind::Session,
        state,
        workspace: PathBuf::from("/work/parcel"),
        parent: None,
        parent_address: None,
        started_by_machine: None,
        session: Some(SessionId::new(id)),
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
        seen: SessionSeen::new(state.ended().then_some(5), None),
        prompted_by: Some(PromptedBy::Person),
        waiting: None,
        agent: None,
        engine: None,
        title: None,
    }
}

fn seen(job: JobSummary) -> JobSummary {
    JobSummary {
        seen: SessionSeen::new(Some(5), Some(5)),
        ..job
    }
}

fn child(job: JobSummary) -> JobSummary {
    JobSummary {
        parent: Some(JobId::new("starter")),
        ..job
    }
}

fn asking(id: &str, title: Option<&str>, requests: &[(u64, Option<&str>)]) -> JobSummary {
    JobSummary {
        live: Some(JobLive {
            title: title.map(str::to_owned),
            model: ModelRef {
                provider: "xai".into(),
                model: "grok-fixture".into(),
            },
            turn_elapsed_ms: None,
            usage: None,
            inputs: requests
                .iter()
                .map(|(id, held_by)| InputRequest {
                    id: InputRequestId(*id),
                    ask: Ask::Unknown,
                    tool_call: None,
                    timeout: None,
                    asker: InputAsker::Turn,
                    subagent: None,
                    told_starter: held_by.is_some(),
                    held_by: held_by.map(SessionId::new),
                })
                .collect(),
        }),
        ..job(id, JobState::WaitingForInput)
    }
}

// Covers: a turn that ended says so only until a person sees the session,
// one someone stopped never does, and a question another session holds is
// work, not the person's.
// Owner: session states (pure)
#[test]
fn a_session_has_one_state() {
    use SessionState::{Done, Failed, NeedsYou, Queued, Working};
    let cases = [
        ("asks", asking("s", None, &[(1, None)]), NeedsYou),
        (
            "asks a session",
            asking("s", None, &[(1, Some("lead"))]),
            Working,
        ),
        ("failed", job("s", JobState::Failed), Failed),
        ("timed out", job("s", JobState::TimedOut), Failed),
        (
            "failed, seen",
            seen(job("s", JobState::Failed)),
            SessionState::None,
        ),
        ("completed", job("s", JobState::Completed), Done),
        (
            "completed, seen",
            seen(job("s", JobState::Completed)),
            SessionState::None,
        ),
        ("stopped", job("s", JobState::Cancelled), SessionState::None),
        (
            "cut short",
            job("s", JobState::Interrupted),
            SessionState::None,
        ),
        ("running", job("s", JobState::Running), Working),
        ("queued", job("s", JobState::Queued), Queued),
        ("opened", job("s", JobState::Idle), SessionState::None),
    ];
    for (case, job, expected) in cases {
        assert_eq!(state_of(&job), expected, "{case}");
    }
}

// Covers: a session is counted once, by its newest job; a child's turn end
// is its starter's to read, but its ask is the person's; and a deleted
// session, whose job the daemon keeps, calls nobody for good.
// Owner: session states (pure)
#[test]
fn the_sessions_that_call_the_person() {
    let jobs = [
        job("reopened", JobState::Failed),
        job("deleted", JobState::Completed),
        child(job("child-done", JobState::Completed)),
        child(job("child-failed", JobState::Failed)),
        child(asking(
            "child-asks",
            Some("Fix login"),
            &[(3, None), (7, None), (8, Some("lead"))],
        )),
        JobSummary {
            prompted_by: Some(PromptedBy::Agent),
            ..job("woken", JobState::Completed)
        },
        JobSummary {
            kind: JobKind::Subagent,
            ..job("subagent", JobState::Failed)
        },
        JobSummary {
            id: JobId::new("job-reopened-again"),
            ..job("reopened", JobState::Running)
        },
    ];
    let expected = vec![
        Calling {
            session: SessionId::new("child-asks"),
            name: "Fix login".into(),
            call: Call::NeedsYou {
                requests: vec![3, 7],
                wait: UserWait::Questionnaire,
            },
        },
        Calling {
            session: SessionId::new("woken"),
            name: "parcel".into(),
            call: Call::Done {
                ended_at_ms: 5,
                for_person: false,
            },
        },
    ];
    let saved = |session: &SessionId| session.as_str() != "deleted";
    assert_eq!(calling(&jobs, /*open*/ None, saved), expected);
    // The person who opened a child hears how its turns end.
    let open = SessionId::new("child-failed");
    let with_open: Vec<_> = calling(&jobs, Some(&open), saved)
        .into_iter()
        .filter(|calling| !expected.contains(calling))
        .collect();
    assert_eq!(
        with_open,
        [Calling {
            session: open,
            name: "parcel".into(),
            call: Call::Failed { ended_at_ms: 5 },
        }]
    );
}
