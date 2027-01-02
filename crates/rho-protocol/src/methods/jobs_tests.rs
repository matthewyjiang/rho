use pretty_assertions::assert_eq;

use super::*;
use crate::{Ask, InputAsker, InputRequestId, QuestionAsk};

// Covers: a kind or state a newer daemon adds reads as `Unknown` instead of
// failing the whole job list, while known names keep their meaning.
// Owner: protocol forward compatibility.
#[test]
fn unknown_job_kinds_and_states_read_as_unknown() {
    for (json, kind) in [
        ("\"session\"", JobKind::Session),
        ("\"subagent\"", JobKind::Subagent),
        ("\"workflow\"", JobKind::Workflow),
        ("\"schedule\"", JobKind::Unknown),
    ] {
        assert_eq!(
            serde_json::from_str::<JobKind>(json).unwrap(),
            kind,
            "{json}"
        );
    }
    for (json, state) in [
        ("\"waiting_for_input\"", JobState::WaitingForInput),
        ("\"interrupted\"", JobState::Interrupted),
        ("\"queued\"", JobState::Queued),
        ("\"paused\"", JobState::Unknown),
    ] {
        assert_eq!(
            serde_json::from_str::<JobState>(json).unwrap(),
            state,
            "{json}"
        );
    }
}

/// A session job in `state`; with `told`, listing a request for each, told
/// to the starter or not.
fn session_job(state: JobState, told: Option<Vec<bool>>) -> JobSummary {
    let request = |(id, told_starter): (u64, bool)| InputRequest {
        id: InputRequestId(id),
        ask: Ask::Question(QuestionAsk {
            title: "Deploy".into(),
            reason: None,
            questions: Vec::new(),
        }),
        tool_call: None,
        timeout: None,
        asker: InputAsker::Turn,
        subagent: None,
        told_starter,
        held_by: None,
    };
    JobSummary {
        id: JobId::new("job-1"),
        kind: JobKind::Session,
        state,
        workspace: PathBuf::from("/work"),
        parent: None,
        parent_address: None,
        started_by_machine: None,
        grant: None,
        grant_limit: None,
        session: None,
        run: None,
        workflow_run: None,
        result_pending: false,
        created_at: 1,
        updated_at: 1,
        error: None,
        queue: None,
        live: told.map(|told| JobLive {
            background: Vec::new(),
            title: None,
            model: ModelRef {
                provider: "anthropic".into(),
                model: "claude".into(),
            },
            turn_elapsed_ms: None,
            usage: None,
            activity: None,
            inputs: (0..).zip(told).map(request).collect(),
        }),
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

// Covers: a job waits on a person while any open request is theirs, a
// subagent's question included, but not while its only requests are
// questions told to its starter; a job that waits for input and lists no
// request, as one from a daemon that predates the list, still does.
// Owner: protocol job summaries
#[test]
fn a_job_waits_on_a_person_unless_every_request_was_told_to_its_starter() {
    let (person, starter) = (false, true);
    let cases = [
        (JobState::WaitingForInput, Some(vec![person]), true),
        (JobState::WaitingForInput, Some(vec![starter]), false),
        (JobState::WaitingForInput, Some(vec![starter, person]), true),
        (JobState::Running, Some(vec![person]), true),
        (JobState::Running, Some(vec![starter]), false),
        (JobState::WaitingForInput, Some(Vec::new()), true),
        (JobState::WaitingForInput, None, true),
        (JobState::Running, None, false),
    ];
    for (state, told, waits) in cases {
        let job = session_job(state, told.clone());
        assert_eq!(job.waits_on_person(), waits, "{state:?} {told:?}");
    }
}
