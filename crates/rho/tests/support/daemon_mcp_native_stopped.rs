//! A lead → orchestrator → worker workstream that `rho daemon restart`
//! stops midway: the lead hears once that it stopped, and its re-prompt
//! carries the workstream down to the worker and its report back up, and
//! a question the worker asked opens again under the session that held it.
//! A worker that reported and waits on an unmerged pull request takes its
//! news by itself after a restart.

use pretty_assertions::assert_eq;
use serde_json::json;

use rho_protocol::{methods::SessionPullRequestList, SessionId, SessionPullRequestListParams};

use super::{
    attach_taking_turns, children,
    held::{answer_notified, answers_taken, ask_color, states, tree, Tree, SESSION_ANSWERED},
    native, notified_times, report, restart, script, session_in, taking_turns, told, tool_call,
    workspace_named, write_agent, Children,
};
use crate::{
    mcp::Sandbox,
    pull_requests::{rho_reading_github, FakeGitHub, OPEN_PULL_REQUEST},
    sessions::{settled_job, UNLOAD_SOON},
};

/// The `sessions` call that prompts the session the notice names again.
fn prompt_notified(id: &str) -> serde_json::Value {
    let mut call = native(json!({
        "action": "prompt",
        "session": "$NOTIFIED_SESSION",
        "prompt": "carry on",
    }));
    call["id"] = json!(id);
    call
}

// Covers: a restart stops a workstream midway, its orchestrator between
// turns, owing the lead a report, and its worker's turn under way. The
// orchestrator's report survives the daemon: once the lead loads, it hears
// exactly once that the workstream stopped, and its re-prompt reopens the
// orchestrator without finding it busy with its own wake. That prompt's
// turn hears once that the worker stopped, re-prompts it, and the worker's
// report wakes the orchestrator, whose report reaches the lead exactly
// once. A miss leaves the lead waiting on a workstream for good, tells it
// twice, refuses its re-prompt, or loses the report.
// Owner: daemon wake for started sessions, across a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_stops_a_workstream_and_the_leads_reprompt_carries_it_on() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    write_agent(&sandbox, "reporter", "starter_hears: reports\n");
    let (orchestrator_work, worker_work) = (
        workspace_named(&sandbox, "orchestrator-work"),
        workspace_named(&sandbox, "worker-work"),
    );
    let client = sandbox.start_daemon("tool-call").await;
    // Works until the restart stops it; reports once prompted again.
    let worker_steps = [
        vec![tool_call(
            "bash",
            "bash",
            json!({"command": "while true; do sleep 0.02; done"}),
        )],
        vec![report("done")],
    ];
    let mut start_worker = native(json!({
        "action": "new",
        "workspace": worker_work,
        "agent": "reporter",
        "prompt": script(&worker_steps),
    }));
    start_worker["id"] = json!("worker");
    // Its re-prompt's turn takes the worker's notice with the prompt.
    let orchestrator_steps = [
        vec![start_worker],
        vec![],
        vec![prompt_notified("again")],
        vec![report("done")],
    ];
    let mut start_orchestrator = native(json!({
        "action": "new",
        "workspace": orchestrator_work,
        "agent": "reporter",
        "prompt": script(&orchestrator_steps),
    }));
    start_orchestrator["id"] = json!("orchestrator");
    let lead_steps = [vec![start_orchestrator], vec![prompt_notified("again")]];
    let lead = sandbox
        .new_session_with_setup(&client, taking_turns())
        .await;
    sandbox
        .prompt_tool_call(&client, &lead, &json!({ "script": lead_steps }))
        .await;
    let orchestrator = session_in(
        &children(&sandbox, &client, &lead, Children::Started, 1).await,
        None,
    );
    let worker = session_in(
        &children(&sandbox, &client, &orchestrator, Children::Running, 1).await,
        None,
    );

    let client = restart(&sandbox).await;
    attach_taking_turns(&sandbox, &client, &lead).await;
    let lead_notices = notified_times(&sandbox, &client, &lead, 2).await;
    let orchestrator_notices = notified_times(&sandbox, &client, &orchestrator, 2).await;

    assert_eq!(
        (told(&lead_notices), told(&orchestrator_notices)),
        (
            vec![
                (
                    orchestrator.to_string(),
                    "completed, but stopped without reporting: nothing is left to wake it, and \
                     its last turn ended without a report"
                        .to_owned()
                ),
                (
                    orchestrator.to_string(),
                    "completed, reporting done".to_owned()
                ),
            ],
            vec![
                (
                    worker.to_string(),
                    "interrupted, as the daemon stopped".to_owned()
                ),
                (worker.to_string(), "completed, reporting done".to_owned()),
            ],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// A `bash` call that runs until a restart stops it.
fn forever() -> serde_json::Value {
    tool_call(
        "bash",
        "bash",
        json!({"command": "while true; do sleep 0.02; done"}),
    )
}

// Covers: a question a worker asked, which its orchestrator passed up to
// the lead, survives a restart that stops the workstream while the lead's
// turn holds it. The lead hears once that the orchestrator stopped; its
// re-prompt reopens the orchestrator, which hears that the worker stopped
// waiting for an answer and re-prompts it. The worker's question opens
// again held by the lead, which is told of it as passed up by the
// orchestrator and answers it; the answer wakes the worker, whose report
// reaches the orchestrator and then, as the orchestrator's, the lead. A
// miss loses the question or its holder, gives it to the person, or tells
// the lead of the worker or of the stop twice.
// Owner: daemon question holders, across a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_keeps_a_passed_up_question_with_the_lead_that_held_it() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    // The lead works on the question until the restart stops it; its
    // continuing turn takes the orchestrator's stop with the daemon's note.
    let lead_steps = vec![
        vec![forever()],
        vec![],
        vec![prompt_notified("again")],
        vec![answer_notified()],
    ];
    // Leaves the question, which goes up to the lead. Its re-prompt's turn
    // takes the worker's notice with the prompt.
    let orchestrator_steps = vec![
        vec![],
        vec![],
        vec![prompt_notified("again")],
        vec![report("done")],
    ];
    // Asks, carries on without the answer when prompted again, and reports
    // once the answer wakes it.
    let worker_steps = vec![vec![ask_color()], vec![], vec![report("done")]];
    let Tree {
        lead,
        orchestrator,
        worker,
    } = tree(
        &sandbox,
        &client,
        lead_steps,
        orchestrator_steps,
        worker_steps,
    )
    .await;
    sandbox
        .poll_until("the lead to work on the passed-up question", async || {
            let running =
                super::job_of(&client, &lead).await.state == rho_protocol::JobState::Running;
            (running && super::session_notifications(&sandbox, &lead).len() == 1).then_some(())
        })
        .await;

    let client = restart(&sandbox).await;
    attach_taking_turns(&sandbox, &client, &lead).await;
    let lead_notices = notified_times(&sandbox, &client, &lead, 4).await;
    let orchestrator_notices = notified_times(&sandbox, &client, &orchestrator, 3).await;
    let reported =
        |session: &SessionId| (session.to_string(), "completed, reporting done".to_owned());
    let waiting = |session: &SessionId| (session.to_string(), "waiting_for_input".to_owned());

    assert_eq!(
        (
            states(&lead_notices),
            lead_notices[2].contains(&format!("passed up to you by session {orchestrator}")),
            states(&orchestrator_notices),
            answers_taken(&sandbox, &worker),
        ),
        (
            vec![
                waiting(&worker),
                (
                    orchestrator.to_string(),
                    "completed, but stopped without reporting: nothing is left to wake it, and \
                     its last turn ended without a report"
                        .to_owned()
                ),
                waiting(&worker),
                reported(&orchestrator),
            ],
            true,
            vec![
                waiting(&worker),
                (
                    worker.to_string(),
                    "interrupted, but the daemon stopped it while it waited for an answer to its \
                     question \"Which color?\"; prompt it to carry on, and its question opens again"
                        .to_owned()
                ),
                reported(&worker),
            ],
            vec![SESSION_ANSWERED.to_owned()],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a question a worker asked survives a restart that stops the
// workstream while its orchestrator's turn, which started the worker,
// holds it, whether the worker's turn ended after it asked or still works
// on. The lead hears once that the orchestrator's turn was cut short and
// re-prompts it; the orchestrator hears that the worker stopped waiting
// for an answer, not merely that its turn was interrupted, and re-prompts
// it; the question opens again held by the orchestrator, which is told of
// it as the worker's own, not passed up, and answers it; the worker
// reports with the answer, and so does the orchestrator. A miss gives the
// question to the person, so the workstream waits on someone nobody told,
// or hides the question from the orchestrator until it re-prompts.
// Owner: daemon question holders, across a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_keeps_a_question_with_the_orchestrator_that_held_it() {
    #[derive(Debug)]
    enum Worker {
        /// Its turn ended once it asked.
        Settled,
        /// Its turn works on after it asked, until the restart stops it.
        WorkingOn,
    }
    for worker_is in [Worker::Settled, Worker::WorkingOn] {
        let sandbox = Sandbox::new();
        sandbox.set_permission_mode("bypass");
        let client = sandbox.start_daemon("tool-call").await;
        let asks = match worker_is {
            Worker::Settled => vec![ask_color()],
            Worker::WorkingOn => vec![ask_color(), forever()],
        };
        // The orchestrator works on the question until the restart stops
        // it; its re-prompt's turn takes the worker's stop with the prompt.
        let Tree {
            lead,
            orchestrator,
            worker,
        } = tree(
            &sandbox,
            &client,
            vec![vec![prompt_notified("again")]],
            vec![
                vec![forever()],
                vec![],
                vec![prompt_notified("again")],
                vec![answer_notified()],
                vec![report("done")],
            ],
            vec![asks, vec![], vec![report("done")]],
        )
        .await;
        sandbox
            .poll_until("the orchestrator to work on the question", async || {
                let running = super::job_of(&client, &orchestrator).await.state
                    == rho_protocol::JobState::Running;
                (running && super::session_notifications(&sandbox, &orchestrator).len() == 1)
                    .then_some(())
            })
            .await;
        // The orchestrator hears of the question as it is asked, before the
        // asking turn ends: the settled worker's turn must have ended.
        match worker_is {
            Worker::Settled => {
                settled_job(&sandbox, &client, &worker).await;
            }
            Worker::WorkingOn => {}
        }

        let client = restart(&sandbox).await;
        attach_taking_turns(&sandbox, &client, &lead).await;
        let lead_notices = notified_times(&sandbox, &client, &lead, 2).await;
        let orchestrator_notices = notified_times(&sandbox, &client, &orchestrator, 4).await;
        let waiting = |session: &SessionId| (session.to_string(), "waiting_for_input".to_owned());
        let reported =
            |session: &SessionId| (session.to_string(), "completed, reporting done".to_owned());

        assert_eq!(
            (
                states(&lead_notices),
                states(&orchestrator_notices),
                orchestrator_notices[2].contains("passed up"),
                answers_taken(&sandbox, &worker),
            ),
            (
                vec![
                    (
                        orchestrator.to_string(),
                        "interrupted, as the daemon stopped".to_owned()
                    ),
                    reported(&orchestrator),
                ],
                vec![
                    waiting(&worker),
                    (
                        worker.to_string(),
                        "interrupted, but the daemon stopped it while it waited for an answer \
                         to its question \"Which color?\"; prompt it to carry on, and its \
                         question opens again"
                            .to_owned()
                    ),
                    waiting(&worker),
                    reported(&worker),
                ],
                false,
                vec![SESSION_ANSWERED.to_owned()],
            ),
            "{worker_is:?}, log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}

// Covers: an answer that reached a worker whose turn had yet to take it
// survives a restart that stops that turn: the worker's prompt again
// takes the answer once, and reports. A miss loses the answer, so the
// worker never gets it, or delivers it twice.
// Owner: daemon delivery of a session's own answers, across a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_keeps_an_answer_no_turn_took_yet() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    // The worker asks, then works until the restart stops it, so no
    // boundary takes the answer meanwhile.
    let Tree {
        lead,
        orchestrator,
        worker,
    } = tree(
        &sandbox,
        &client,
        vec![vec![prompt_notified("again")], vec![]],
        vec![
            vec![answer_notified()],
            vec![],
            vec![prompt_notified("again")],
            vec![report("done")],
        ],
        vec![vec![ask_color(), forever()], vec![], vec![report("done")]],
    )
    .await;
    notified_times(&sandbox, &client, &orchestrator, 1).await;

    let client = restart(&sandbox).await;
    attach_taking_turns(&sandbox, &client, &lead).await;
    notified_times(&sandbox, &client, &lead, 2).await;
    let orchestrator_notices = notified_times(&sandbox, &client, &orchestrator, 3).await;

    assert_eq!(
        (
            states(&orchestrator_notices),
            answers_taken(&sandbox, &worker),
        ),
        (
            vec![
                (worker.to_string(), "waiting_for_input".to_owned()),
                (
                    worker.to_string(),
                    "interrupted, as the daemon stopped".to_owned()
                ),
                (worker.to_string(), "completed, reporting done".to_owned()),
            ],
            vec![SESSION_ANSWERED.to_owned()],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a restart that stops none of a lead's sessions. Its worker
// reported done on an open pull request it watches and waits, idle, for the
// lead to merge it. After the restart a check of that pull request fails:
// the worker, which no client opens, works on it by itself, and the lead
// hears its second report and nothing of the restart. A miss leaves the
// pull request stalled, or has the lead prompt a worker that wakes anyway.
// Owner: daemon wake for started sessions, across a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reported_worker_takes_its_pull_requests_news_after_a_restart() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    write_agent(&sandbox, "reporter", "starter_hears: reports\n");
    let worker_work = workspace_named(&sandbox, "worker-work");
    let github = FakeGitHub::checks_running(&sandbox);
    let daemon = rho_reading_github(&sandbox, "tool-call", github.answer());
    let (mut daemon, client) = sandbox.spawn_daemon(daemon, &[]).await;
    let watch = tool_call(
        "watch",
        "watch_pull_request",
        json!({ "pull_request": OPEN_PULL_REQUEST }),
    );
    let worker_steps = [vec![watch, report("done")], vec![report("done")]];
    let mut start_worker = native(json!({
        "action": "new",
        "workspace": worker_work,
        "agent": "reporter",
        "prompt": script(&worker_steps),
    }));
    start_worker["id"] = json!("worker");
    let lead_steps = [vec![start_worker], vec![], vec![], vec![]];
    let lead = sandbox
        .new_session_with_setup(&client, taking_turns())
        .await;
    sandbox
        .prompt_tool_call(&client, &lead, &json!({ "script": lead_steps }))
        .await;
    notified_times(&sandbox, &client, &lead, 1).await;
    let worker = session_in(
        &children(&sandbox, &client, &lead, Children::Started, 1).await,
        None,
    );
    let stopped = sandbox.rho("tool-call").args(["daemon", "stop"]).status();
    assert!(stopped.unwrap().success());
    daemon.wait().unwrap();

    let daemon = rho_reading_github(&sandbox, "tool-call", github.answer());
    let (_daemon, client) = sandbox.spawn_daemon(daemon, &UNLOAD_SOON).await;
    attach_taking_turns(&sandbox, &client, &lead).await;
    github.fail_a_check();
    // Has the daemon read the pull request now rather than in a minute.
    client
        .request::<SessionPullRequestList>(&SessionPullRequestListParams::new(vec![worker.clone()]))
        .await
        .unwrap();
    let lead_notices = notified_times(&sandbox, &client, &lead, 2).await;

    let reported = (worker.to_string(), "completed, reporting done".to_owned());
    assert_eq!(
        told(&lead_notices),
        vec![reported.clone(), reported],
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
