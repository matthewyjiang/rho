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
use rho_pull_requests::{News, READ_FAILURE_LIMIT};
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
        crate::tools::sdk_registry::test_host(),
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

// Covers: a card's color and urgency say the most pressing thing that
// happened, and it holds one item per thing, in the body's order: new
// commits, each change, the end, each as urgent and in the tone it has on its
// own. A miss files failing checks among routine cards, hides a merge behind
// the comments that came with it, draws routine new commits as urgent as the
// failing checks beside them, or colors comments as the watch stop beside
// them.
// Owner: turn boundary.
#[test]
fn a_cards_tone_and_urgency_are_its_most_pressing_outcome() {
    use NotificationOutcome as Outcome;
    use NotificationTone as Tone;
    use NotificationUrgency as Urgency;
    let read: Vec<_> = News::notification_cases()
        .iter()
        .map(|(name, news)| {
            let row = super::pull_request_row(news);
            let info = row.info.expect("news is typed");
            let outcomes: Vec<_> = info
                .items
                .iter()
                .map(|item| (item.outcome, item.urgency, item.tone))
                .collect();
            (*name, row.card.tone, info.urgency, outcomes)
        })
        .collect();
    assert_eq!(
        read,
        vec![
            (
                "checks failed",
                Tone::Error,
                Urgency::NeedsYou,
                vec![(Outcome::ChecksFailed, Urgency::NeedsYou, Tone::Error)]
            ),
            (
                "checks passed",
                Tone::Success,
                Urgency::Notable,
                vec![(Outcome::ChecksPassed, Urgency::Notable, Tone::Success)]
            ),
            (
                "owed checks finished, one failing",
                Tone::Error,
                Urgency::NeedsYou,
                vec![(Outcome::ChecksFailed, Urgency::NeedsYou, Tone::Error)]
            ),
            (
                "remarks",
                Tone::Accent,
                Urgency::Notable,
                vec![(Outcome::NewComments, Urgency::Notable, Tone::Accent)]
            ),
            (
                "remarks with a conflict",
                Tone::Error,
                Urgency::NeedsYou,
                vec![
                    (Outcome::NewComments, Urgency::Notable, Tone::Accent),
                    (Outcome::MergeConflict, Urgency::NeedsYou, Tone::Error)
                ]
            ),
            (
                "merged",
                Tone::Success,
                Urgency::Notable,
                vec![(Outcome::Merged, Urgency::Notable, Tone::Success)]
            ),
            (
                "merged with remarks",
                Tone::Accent,
                Urgency::Notable,
                vec![
                    (Outcome::NewComments, Urgency::Notable, Tone::Accent),
                    (Outcome::Merged, Urgency::Notable, Tone::Success)
                ]
            ),
            (
                "closed",
                Tone::Warning,
                Urgency::Notable,
                vec![(Outcome::Closed, Urgency::Notable, Tone::Warning)]
            ),
            (
                "comment loop",
                Tone::Warning,
                Urgency::Notable,
                vec![
                    (Outcome::NewComments, Urgency::Notable, Tone::Accent),
                    (Outcome::WatchStopped, Urgency::Routine, Tone::Warning)
                ]
            ),
            (
                "unreadable",
                Tone::Warning,
                Urgency::NeedsYou,
                vec![(Outcome::Unreadable, Urgency::NeedsYou, Tone::Warning)]
            ),
            (
                "pushed",
                Tone::Neutral,
                Urgency::Routine,
                vec![(Outcome::NewCommits, Urgency::Routine, Tone::Neutral)]
            ),
            (
                "pushed with checks failed",
                Tone::Error,
                Urgency::NeedsYou,
                vec![
                    (Outcome::NewCommits, Urgency::Routine, Tone::Neutral),
                    (Outcome::ChecksFailed, Urgency::NeedsYou, Tone::Error),
                ]
            ),
        ]
    );
}

// Covers: an unreadable watch's item stays one line when GitHub's refusal
// runs to several, as a GraphQL error message may. A miss breaks the one
// line a client shows the item in.
// Owner: turn boundary.
#[test]
fn an_unreadable_watchs_item_is_one_line() {
    let refusal = "Could not resolve to a Repository\n  with the name 'acme/widgets'.";
    let row = super::pull_request_row(&News::unreadable(refusal));
    let texts: Vec<_> = row
        .info
        .expect("news is typed")
        .items
        .into_iter()
        .map(|item| item.text)
        .collect();
    assert_eq!(
        texts,
        [format!(
            "Stopped watching after {READ_FAILURE_LIMIT} failed reads: Could not resolve to a \
             Repository with the name 'acme/widgets'"
        )]
    );
}
