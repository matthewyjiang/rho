use pretty_assertions::assert_eq;

use futures_util::FutureExt;

use super::{CallsInFlight, TurnDelivery};
use crate::{
    app::{
        background_delivery::{BackgroundDelivery, BackgroundSources},
        subagent_manager::SubagentManager,
    },
    cli_runtime::parent_messages::Delivered,
    tools::workflow_tracker::{WorkflowFinishedSnapshot, WorkflowRunTracker},
};

const SESSION_ID: &str = "acp-background-fixture";

fn manager(root: &std::path::Path) -> SubagentManager {
    SubagentManager::new(
        crate::config::Config::default(),
        root.join("config.toml"),
        root.to_path_buf(),
        crate::app::subagent_pool::SubagentPool::Own,
    )
}

fn sources<'a>(
    manager: &'a SubagentManager,
    workflows: &'a WorkflowRunTracker,
) -> BackgroundSources<'a> {
    BackgroundSources {
        subagents: Some(manager),
        processes: None,
        workflows,
        surfaces: None,
        pull_requests: None,
        peer_sessions: None,
    }
}

/// Registers workflow run `run` to the fixture session, finished when
/// `finished`.
fn workflow(workflows: &WorkflowRunTracker, run: &str, finished: bool) {
    assert!(workflows.register_start(run, "fixture", "digest", Some(SESSION_ID.into())));
    if finished {
        workflows.mark_finished(
            run,
            WorkflowFinishedSnapshot {
                lifecycle: "completed".into(),
                outcome: Some("success".into()),
                nodes: Vec::new(),
                error: None,
                outputs: Vec::new(),
            },
        );
    }
}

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
        workflow(&workflows, "wf-1", /*finished*/ true);
        let delivery =
            BackgroundDelivery::bind(SESSION_ID.to_owned(), sources(&manager, &workflows), None);

        let (turn, mailbox) = TurnDelivery::start(delivery, CallsInFlight::default());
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
            next.collect(&lock)
        };
        seen.push((carried, left.has_results()));
    }

    // (the prompt carried them, the next turn finds them)
    assert_eq!(seen, vec![(true, false), (true, true)]);
}

// Covers: a result that lands while a served call runs is not sent into
// the turn until every call ended, and is sent once the last one does,
// with no other wake. Kills: the pump collecting mid-call (`process poll`
// or `agents status` returns the result and the pump steers it in too),
// and the pump never looking again once the calls end (the result waits
// for the next turn).
// Owner: daemon ACP background delivery (mid-turn gate on served calls).
#[tokio::test]
async fn a_turn_is_sent_nothing_while_a_served_call_runs() {
    let root = tempfile::tempdir().unwrap();
    let manager = manager(root.path());
    let workflows = WorkflowRunTracker::new();
    let calls = CallsInFlight::default();
    let delivery =
        BackgroundDelivery::bind(SESSION_ID.to_owned(), sources(&manager, &workflows), None);
    let (mut turn, mut mailbox) = TurnDelivery::start(delivery, calls.clone());

    let call = calls.enter();
    workflow(&workflows, "wf-1", /*finished*/ true);
    let mut pump = Box::pin(turn.deliver());
    // Each poll runs the pump until it waits.
    let pumping = pump.as_mut().now_or_never().is_none();
    let sent_mid_call = mailbox.inbox.recv().now_or_never().is_some();
    drop(call);
    let still_pumping = pump.as_mut().now_or_never().is_none();
    let sent_after = mailbox.inbox.recv().now_or_never().flatten().is_some();

    assert_eq!(
        (pumping, sent_mid_call, still_pumping, sent_after),
        (true, false, true, true)
    );
}
