use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol::{
    Ask, InputAsker, InputRequest, InputRequestId, JobId, JobKind, JobLive, JobState, JobSummary,
    JobWaiting, ModelRef, PromptedBy, SessionId, SessionSeen,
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
        bot_channel: None,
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

/// `job` with two things waiting on its surfaces, the newest since 9.
fn waiting(job: JobSummary) -> JobSummary {
    JobSummary {
        waiting: Some(JobWaiting::new(/*count*/ 2, /*newest_at_ms*/ 9)),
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
// work, not the person's. What waits on its surfaces is, also during a turn,
// but a failure nobody saw goes first.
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
        (
            "finished, and something waits",
            waiting(job("s", JobState::Completed)),
            NeedsYou,
        ),
        (
            "runs, and something waits",
            waiting(job("s", JobState::Running)),
            NeedsYou,
        ),
        (
            "failed, and something waits",
            waiting(job("s", JobState::Failed)),
            Failed,
        ),
        (
            "failed, seen, and something waits",
            waiting(seen(job("s", JobState::Failed))),
            NeedsYou,
        ),
    ];
    for (case, job, expected) in cases {
        assert_eq!(state_of(&job, /*ends_are_news*/ true), expected, "{case}");
    }
}

// Covers: a session is counted once, by its newest job; and a child's
// turn end is its starter's to read, but its ask is the person's. What waits
// on a session's surfaces does not hide that its turn finished.
// Owner: session states (pure)
#[test]
fn the_sessions_that_call_the_person() {
    let jobs = [
        job("reopened", JobState::Failed),
        waiting(child(job("child-board", JobState::Failed))),
        waiting(job("board", JobState::Completed)),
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
    let child_board = Calling {
        session: SessionId::new("child-board"),
        name: "parcel".into(),
        call: Call::NeedsYou {
            requests: vec![],
            wait: UserWait::Questionnaire,
        },
        newest_at_ms: Some(9),
    };
    let board = Calling {
        session: SessionId::new("board"),
        ..child_board.clone()
    };
    let finished = Calling {
        call: Call::Done {
            ended_at_ms: 5,
            for_person: true,
        },
        ..board.clone()
    };
    let expected = vec![
        child_board,
        board,
        finished,
        Calling {
            session: SessionId::new("child-asks"),
            name: "Fix login".into(),
            call: Call::NeedsYou {
                requests: vec![3, 7],
                wait: UserWait::Questionnaire,
            },
            newest_at_ms: None,
        },
        Calling {
            session: SessionId::new("woken"),
            name: "parcel".into(),
            call: Call::Done {
                ended_at_ms: 5,
                for_person: false,
            },
            newest_at_ms: None,
        },
    ];
    assert_eq!(calling(&jobs, /*open*/ None), expected);
    // The person who opened a child hears how its turns end.
    let open = SessionId::new("child-failed");
    let with_open: Vec<_> = calling(&jobs, Some(&open))
        .into_iter()
        .filter(|calling| !expected.contains(calling))
        .collect();
    assert_eq!(
        with_open,
        [Calling {
            session: open,
            name: "parcel".into(),
            call: Call::Failed { ended_at_ms: 5 },
            newest_at_ms: None,
        }]
    );
}
