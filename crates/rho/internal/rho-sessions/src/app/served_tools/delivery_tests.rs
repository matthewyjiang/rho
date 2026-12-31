use futures_util::FutureExt;
use pretty_assertions::assert_eq;
use rho_other_agents::cli_runtime::{parent_messages::Delivered, PromptKind};

use super::{AgentActivity, TurnDelivery};
use crate::{
    app::{
        background_delivery::BackgroundDelivery,
        served_tools::fixture::{manager, sources, workflow},
        session_address::here,
        starter_report::{ReportKind, StarterReport},
        triggers::RunBatch,
    },
    tools::workflow_tracker::WorkflowRunTracker,
};

const SESSION_ID: &str = "acp-background-fixture";

/// What the run does with the results a turn's prompt carries.
#[derive(Clone, Copy, Debug)]
enum Run {
    /// It sent the prompt, so the results went with it.
    SentThePrompt,
    /// It ended before it sent the prompt, as one whose agent failed to
    /// start does.
    EndedFirst,
}

// Covers: results the next turn's prompt carries are committed once the
// run delivered them, even when the turn ends before the delivery pump
// heard the receipt, and put back for the next turn when the run never
// sent them. Kills: `TurnDelivery::finish` dropping a delivered batch
// uncommitted (the agent gets the same result again next turn) or
// committing one the run never delivered (the agent never gets it).
// Owner: daemon ACP background delivery (commit points).
#[tokio::test]
async fn a_turn_commits_only_the_results_its_run_delivered() {
    let mut seen = Vec::new();
    for run in [Run::SentThePrompt, Run::EndedFirst] {
        let root = tempfile::tempdir().unwrap();
        let manager = manager(root.path());
        let workflows = WorkflowRunTracker::new();
        workflow(&workflows, SESSION_ID, "wf-1", /*finished*/ true);
        let delivery = BackgroundDelivery::bind(
            SESSION_ID.to_owned(),
            sources(&manager, &workflows),
            /*held*/ None,
        );

        let (turn, mailbox) = TurnDelivery::start(
            delivery,
            AgentActivity::default(),
            /*report*/ None,
            PromptKind::Message,
        );
        let carried = mailbox.prompt_results.is_some();
        match run {
            Run::SentThePrompt => {
                let shown = mailbox
                    .prompt_results
                    .map(|results| results.settle(Delivered::NextTurn));
                assert!(shown.is_some_and(|shown| !shown.is_empty()), "{run:?}");
            }
            Run::EndedFirst => drop(mailbox),
        }
        let held = turn.finish();
        let mut next =
            BackgroundDelivery::bind(SESSION_ID.to_owned(), sources(&manager, &workflows), held);
        let left = {
            let lock = crate::app::notification_delivery::lock();
            next.collect(RunBatch::default(), &lock)
        };
        seen.push((carried, left.has_results()));
    }

    // (the prompt carried them, the next turn finds them)
    assert_eq!(seen, vec![(true, false), (true, true)]);
}

// Covers: a result that waits as a turn starts with a command of the agent's
// goes neither ahead of the command nor into the turn, where it could
// interrupt a `/compact`, not even with a result that lands meanwhile; the
// next turn finds both.
// Owner: daemon ACP background delivery (turn start).
#[tokio::test]
async fn a_result_that_waits_stays_out_of_a_commands_turn() {
    let root = tempfile::tempdir().unwrap();
    let manager = manager(root.path());
    let workflows = WorkflowRunTracker::new();
    workflow(&workflows, SESSION_ID, "wf-1", /*finished*/ true);
    let delivery = BackgroundDelivery::bind(
        SESSION_ID.to_owned(),
        sources(&manager, &workflows),
        /*held*/ None,
    );
    let (mut turn, mut mailbox) = TurnDelivery::start(
        delivery,
        AgentActivity::default(),
        /*report*/ None,
        PromptKind::Command,
    );
    let carried = mailbox.prompt_results.is_some();
    let _ = turn.deliver().now_or_never();
    workflow(&workflows, SESSION_ID, "wf-2", /*finished*/ true);
    let _ = turn.deliver().now_or_never();
    let sent = mailbox.inbox.recv().now_or_never().flatten().is_some();
    drop(mailbox);
    let next = BackgroundDelivery::bind(
        SESSION_ID.to_owned(),
        sources(&manager, &workflows),
        turn.finish(),
    );
    let (_, mailbox) = TurnDelivery::start(
        next,
        AgentActivity::default(),
        /*report*/ None,
        PromptKind::Message,
    );
    let left = mailbox
        .prompt_results
        .map(|results| ["wf-1", "wf-2"].map(|run| results.framed().contains(run)));

    assert_eq!((carried, sent, left), (false, false, Some([true; 2])));
}

// Covers: a result that lands once the turn marked a report, whose text the
// agent has yet to write, is not sent into the turn, which the report then
// ends, but waits for the session's next one. A miss steers it in, and the
// starter reads what the agent said of it as the report.
// Owner: daemon ACP background delivery (mid-turn gate on a report).
#[tokio::test]
async fn a_turn_that_marked_a_report_is_sent_no_result() {
    let mut seen = Vec::new();
    for marks in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let manager = manager(root.path());
        let workflows = WorkflowRunTracker::new();
        let delivery = BackgroundDelivery::bind(
            SESSION_ID.to_owned(),
            sources(&manager, &workflows),
            /*held*/ None,
        );
        let report = StarterReport::to(here("starter"));
        let (mut turn, mut mailbox) = TurnDelivery::start(
            delivery,
            AgentActivity::default(),
            Some(report.clone()),
            PromptKind::Message,
        );
        if marks {
            report.mark(ReportKind::Done);
        }
        workflow(&workflows, SESSION_ID, "wf-1", /*finished*/ true);
        let _ = turn.deliver().now_or_never();
        let next_turn = mailbox.inbox.take_next_or_close().is_some();
        drop(mailbox);
        let held = turn.finish();
        let next =
            BackgroundDelivery::bind(SESSION_ID.to_owned(), sources(&manager, &workflows), held);
        let left = {
            let mut next = next;
            let lock = crate::app::notification_delivery::lock();
            next.collect(RunBatch::default(), &lock).has_results()
        };
        seen.push((marks, next_turn, left));
    }

    // (marked, sent into the turn's run, left for the session's next turn);
    // a run that ends with a message it was sent puts it back.
    assert_eq!(seen, vec![(false, true, true), (true, false, true)]);
}
