use std::time::Duration;

use pretty_assertions::assert_eq;
use rho_protocol::{
    display::{
        NotificationAnswer, NotificationOutcome, NotificationSubject, NotificationTone,
        NotificationUrgency,
    },
    Resolution,
};

use super::BoundaryResults;
use crate::{
    app::{
        boundary_sources::Reserved,
        peer_sessions::Receipt,
        self_questions::{Answer, AnswerInbox, FormAnswers},
        subagent_manager::SubagentSnapshot,
    },
    display_transcript::{DisplayRow, NotificationRow},
    tools::{
        agent::{SubagentManager, SubagentNotification},
        workflow_tracker::{WorkflowFinishedSnapshot, WorkflowNotification, WorkflowRunTracker},
    },
};
use rho_other_agents::subagent::{RunState, RunStatus};
use rho_workflow::WorkflowOutcome;

/// The cards `reserved` renders as, for the transcript.
fn cards(reserved: Reserved) -> Vec<NotificationRow> {
    let (_, transcript) = BoundaryResults {
        notices: &[],
        reserved: &[reserved],
    }
    .render(/*manager*/ None)
    .finish()
    .expect("the results render");
    let card = |row| match row {
        DisplayRow::Notification(row) => *row,
        row => panic!("a result renders as a card, not {row:?}"),
    };
    transcript.0.into_iter().map(card).collect()
}

/// A subagent run `id` that ended in `state`.
fn ended(id: &str, state: RunState) -> SubagentNotification {
    SubagentNotification {
        snapshot: SubagentSnapshot {
            prior_notices: Vec::new(),
            persistence: crate::session::SessionPersistence::Saved,
            id: id.into(),
            agent_id: "worker".into(),
            title: Some("Fix the build".into()),
            elapsed: Duration::from_secs(5),
            status: RunStatus {
                state,
                turns: 1,
                result: Some("done".into()),
                ..RunStatus::default()
            },
            done: true,
        },
    }
}

// Covers: a subagent's result card is about its run, says how the run
// ended, and wants the reader as that ending does: a failure needs them, a
// finished run is notable, a stopped one routine. A miss files a failed
// worker among routine cards.
// Owner: boundary result rendering.
#[test]
fn a_subagent_results_card_is_as_urgent_as_its_ending() {
    use NotificationOutcome as Outcome;
    use NotificationUrgency as Urgency;
    let cases = [
        (
            "ok",
            RunState::Ok,
            NotificationTone::Success,
            Outcome::Completed,
            Urgency::Notable,
        ),
        (
            "error",
            RunState::Error,
            NotificationTone::Error,
            Outcome::Failed,
            Urgency::NeedsYou,
        ),
        (
            "stopped",
            RunState::Stopped,
            NotificationTone::Accent,
            Outcome::Stopped,
            Urgency::Routine,
        ),
    ];
    let subagents: Vec<_> = cases
        .iter()
        .map(|(id, state, ..)| ended(id, *state))
        .collect();
    let root = tempfile::tempdir().unwrap();
    let manager = SubagentManager::new(
        crate::config::Config::default(),
        root.path().join("config.toml"),
        root.path().to_path_buf(),
        crate::app::subagent_pool::SubagentPool::Own,
    );
    let read: Vec<_> = cards(Reserved::Subagents(Box::new(manager), subagents))
        .into_iter()
        .map(|row| {
            let info = row.info.expect("a result is typed");
            let outcomes: Vec<_> = info.items.iter().map(|item| item.outcome).collect();
            (row.card.tone, info.urgency, info.subject, outcomes)
        })
        .collect();
    let expected: Vec<_> = cases
        .into_iter()
        .map(|(id, _, tone, outcome, urgency)| {
            let subject = NotificationSubject::Subagent {
                run: id.into(),
                session: None,
            };
            (tone, urgency, subject, vec![outcome])
        })
        .collect();
    assert_eq!(read, expected);
}

// Covers: a workflow run's result is a card about that run, says how it
// ended, and wants the reader as that ending does; the reason and the
// exports are in it. Untyped, a client can only show its text.
// Owner: boundary result rendering.
#[test]
fn a_workflow_results_card_is_about_its_run() {
    use NotificationOutcome as Outcome;
    use NotificationUrgency as Urgency;
    let cases = [
        (
            "completed",
            Some(WorkflowOutcome::Success),
            Outcome::Completed,
            Urgency::Notable,
        ),
        (
            "completed",
            Some(WorkflowOutcome::Failure),
            Outcome::Failed,
            Urgency::NeedsYou,
        ),
        (
            "completed",
            Some(WorkflowOutcome::Cancellation),
            Outcome::Cancelled,
            Urgency::Routine,
        ),
        // Its driver failed, or it is left for recovery: neither has an
        // outcome.
        ("failed", None, Outcome::Failed, Urgency::NeedsYou),
        (
            "needs_recovery",
            None,
            Outcome::Interrupted,
            Urgency::Notable,
        ),
    ];
    let runs = cases
        .iter()
        .map(|(lifecycle, outcome, ..)| WorkflowNotification {
            run_id: "run-1".into(),
            workflow_name: "review".into(),
            program_digest: "digest".into(),
            finished: WorkflowFinishedSnapshot {
                lifecycle: (*lifecycle).into(),
                outcome: *outcome,
                nodes: Vec::new(),
                error: Some("why".into()),
                outputs: vec![("report".into(), "fine".into())],
            },
        });
    let read: Vec<_> = cards(Reserved::Workflows(
        WorkflowRunTracker::new(),
        runs.collect(),
    ))
    .into_iter()
    .map(|row| {
        let info = row.info.expect("a result is typed");
        assert_eq!(
            (info.subject, row.card.body.as_str(), row.card.output),
            (
                NotificationSubject::Workflow {
                    run: "run-1".into()
                },
                "why",
                Some("report: fine".into())
            )
        );
        (info.items[0].outcome, info.urgency)
    })
    .collect();
    let expected: Vec<_> = cases
        .into_iter()
        .map(|(_, _, outcome, urgency)| (outcome, urgency))
        .collect();
    assert_eq!(read, expected);
}

// Covers: the answer to a session's own question is a card of that kind,
// titled by its question, and tells each question with its reply, and that no
// person gave it, even for clients that show only the card body.
// Owner: boundary result rendering.
#[test]
fn an_answers_card_is_titled_by_its_question() {
    let inbox = AnswerInbox::default();
    inbox.answered(
        Answer {
            title: "Which color?".into(),
            content: r#"{"answers":[{"id":"color","answer":"Green"}],"source":"session"}"#.into(),
            given: FormAnswers {
                answers: vec![NotificationAnswer::new(
                    Some("Which color?".into()),
                    "Green",
                )],
                resolution: Some(Resolution::AnsweredBySession),
            },
        },
        Receipt::new(|| {}),
    );
    let batch = inbox.take();
    let read: Vec<_> = cards(Reserved::Answers(inbox, batch))
        .into_iter()
        .map(|row| {
            (
                row.info
                    .map(|info| (info.subject, info.answers, info.resolution)),
                row.card.title,
                row.card.body,
            )
        })
        .collect();
    assert_eq!(
        read,
        [(
            Some((
                NotificationSubject::Answer,
                vec![NotificationAnswer::new(
                    Some("Which color?".into()),
                    "Green"
                )],
                Some(Resolution::AnsweredBySession),
            )),
            "Which color?".to_owned(),
            "Which color? → Green\nanswered by another agent".to_owned()
        )]
    );
}
