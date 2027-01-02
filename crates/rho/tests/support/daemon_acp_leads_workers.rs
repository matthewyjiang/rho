//! A lead switches from rho's loop to Claude Code while the sessions it
//! started work on: what they tell and ask it, and what it is sent, at any
//! moment of the switch reaches it on Claude Code, once.

use std::path::Path;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::SessionPromptQueried, AgentRuntime, Client, ContentBlock, ErrorCode, JobState,
    PermissionMode, SessionChange, SessionId, SessionPromptParams, SessionPromptQuery,
};
use serde_json::{json, Value};

use super::{
    super::{
        acp_sessions::{next_input, prompt},
        sessions::{settled_job, Follower},
    },
    call, configure, end,
    outage::{daemon_in, outage, script_summary},
    reports::{prompts, reports_done, told, told_kind, REPORTED},
    say,
    switch::{on_rho, switch},
    Stage,
};

/// The step that asks the session's starter a question.
fn asks() -> Vec<Value> {
    let question = json!({"questions": [{"id": "color", "question": "Which color?",
        "type": "choice", "choices": ["Red", "Blue"]}]});
    vec![call("ask", "questionnaire", question), end()]
}

/// The worker on Claude Code that `lead`, on rho's loop, starts in `folder`.
/// Its first turn waits for its script.
async fn worker(stage: &Stage, client: &Client, lead: &SessionId, folder: &Path) -> SessionId {
    let on_claude = SessionChange::StartedSessionRuntime {
        runtime: AgentRuntime::ClaudeCli,
        model: None,
    };
    configure(client, lead, on_claude).await.unwrap();
    let starts = json!({"id": "start", "name": "sessions", "arguments": {"action": "new",
        "workspace": folder, "agent": "pr-worker", "prompt": "Own the change."}});
    stage
        .sandbox
        .prompt_tool_call_with_environment(client, lead, &starts, stage.environment.clone())
        .await;
    settled_job(&stage.sandbox, client, lead).await;
    let listed = client
        .request::<rho_protocol::methods::JobList>(&rho_protocol::JobListParams::default())
        .await
        .unwrap();
    listed
        .jobs
        .into_iter()
        .filter_map(|job| job.session)
        .find(|session| session != lead)
        .expect("the lead started its worker")
}

/// Waits until Claude is asked for `lead`'s summary: the switch is under way
/// until [`script_summary`] answers.
async fn until_under_way(stage: &Stage) {
    stage
        .sandbox
        .poll_until("Claude to be asked for the summary", async || {
            (stage.turns(&stage.sandbox.workspace) == 1).then_some(())
        })
        .await;
}

/// Sends `session` the person's `text`, which may wait in its queue.
async fn send(stage: &Stage, client: &Client, session: &SessionId, text: &str) {
    let mut query = SessionPromptQuery::new(SessionPromptParams {
        author: rho_protocol::PromptAuthor::Person,
        session: session.clone(),
        content: vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
        timeout_ms: None,
        environment: stage.environment.clone(),
        idempotency_key: None,
        grant: None,
    });
    query.queue = true;
    client
        .request::<SessionPromptQueried>(&query)
        .await
        .expect("the daemon takes the person's prompt");
}

// Covers: a worker that works on while its lead switches: its report, made
// in the middle of the switch or after it, wakes the lead on Claude Code
// once.
// Kills: a switch refused while a worker works, a report told to the load
// the switch ended, and one told twice.
// Owner: daemon runtime switch (peer_links.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workers_report_reaches_a_lead_that_switches_once() {
    for during in [true, false] {
        let stage = Stage::new();
        let workspace = stage.sandbox.workspace.clone();
        let (_daemon, client) = daemon_in(&stage, "tool-call").await;
        let folder = stage.folder("worker-work");
        let lead = on_rho(&stage, &client, "lead").await;
        let worker = worker(&stage, &client, &lead, &folder).await;
        std::fs::write(outage(&stage), "usage").unwrap();

        let (mode, ()) = tokio::join!(switch(&client, &lead), async {
            until_under_way(&stage).await;
            if during {
                stage.script_in(&folder, 1, reports_done());
                settled_job(&stage.sandbox, &client, &worker).await;
            }
            script_summary(&stage, 1, /*answers*/ true);
        });
        if !during {
            stage.script_in(&folder, 1, reports_done());
        }
        stage.script(2, vec![end()]);
        let heard = stage.prompt_of(&workspace, 2).await;
        settled_job(&stage.sandbox, &client, &worker).await;
        let state = settled_job(&stage.sandbox, &client, &lead).await.state;
        // One more turn hears only what was not told yet.
        stage.script(3, vec![end()]);
        stage.turn(&client, &lead).await;
        let after = stage.prompt_of(&workspace, 3).await;

        assert_eq!(
            (mode, told(&heard), state, told(&after)),
            (
                Ok(PermissionMode::Bypass),
                vec![(worker.to_string(), REPORTED.to_owned())],
                JobState::Completed,
                Vec::new(),
            ),
            "during the switch: {during}; log:\n{}",
            stage.sandbox.isolated.daemon_log()
        );
    }
}

// Covers: a question a worker asks its lead in the middle of the lead's
// switch, or before it, stays the lead's: it hears of it on Claude Code and
// its answer reaches the worker.
// Kills: a question given to the person, or whose notice is lost, as the
// old load ends.
// Owner: daemon runtime switch (peer_links.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workers_question_stays_with_a_lead_that_switches() {
    let stage = Stage::new();
    let workspace = stage.sandbox.workspace.clone();
    let (_daemon, client) = daemon_in(&stage, "tool-call").await;
    let folder = stage.folder("worker-work");
    let lead = on_rho(&stage, &client, "lead").await;
    let worker = worker(&stage, &client, &lead, &folder).await;
    std::fs::write(outage(&stage), "usage").unwrap();

    let (mode, ()) = tokio::join!(switch(&client, &lead), async {
        until_under_way(&stage).await;
        stage.script_in(&folder, 1, asks());
        settled_job(&stage.sandbox, &client, &worker).await;
        script_summary(&stage, 1, /*answers*/ true);
    });
    let (mut follower, _) = Follower::attach(&stage.sandbox, &worker, Vec::new(), None).await;
    let request = next_input(&mut follower).await;
    let answers = json!({"action": "answer", "session": worker, "request": request.id,
        "answers": {"color": ["Blue"]}});
    stage.script(2, vec![call("answer", "sessions", answers), end()]);
    stage.script_in(&folder, 2, vec![say("Blue it is."), end()]);
    let heard = stage.prompt_of(&workspace, 2).await;
    let woken = stage.prompt_of(&folder, 2).await;

    assert_eq!(
        (
            mode,
            request.held_by,
            told_kind(&heard),
            woken.contains("Blue"),
        ),
        (
            Ok(PermissionMode::Bypass),
            Some(lead),
            vec![(worker.to_string(), "waiting_for_input".to_owned())],
            true,
        ),
        "log:\n{}",
        stage.sandbox.isolated.daemon_log()
    );
}

// Covers: what a person and another session send a lead in the middle of its
// switch waits in its queue and runs on Claude Code, each once and in order.
// Kills: a prompt refused, lost with the old load, or run on it.
// Owner: daemon runtime switch and session queue (admission.rs, hold.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prompts_sent_during_a_switch_run_on_claude_code() {
    let stage = Stage::new();
    let workspace = stage.sandbox.workspace.clone();
    let (_daemon, client) = daemon_in(&stage, "tool-call").await;
    let lead = on_rho(&stage, &client, "lead").await;
    let folder = stage.folder("other-lead");
    let other = stage.open_lead_in(&client, &folder).await;
    std::fs::write(outage(&stage), "usage").unwrap();

    let (mode, ()) = tokio::join!(switch(&client, &lead), async {
        until_under_way(&stage).await;
        send(&stage, &client, &lead, "Mind the giraffe.").await;
        stage.script_in(&folder, 1, vec![prompts(&lead, "Mind the zebra."), end()]);
        prompt(&client, &other, "Tell the lead.", &stage.environment).await;
        settled_job(&stage.sandbox, &client, &other).await;
        script_summary(&stage, 1, /*answers*/ true);
    });
    stage.script(2, vec![end()]);
    stage.script(3, vec![end()]);
    let first = stage.prompt_of(&workspace, 2).await;
    let second = stage.prompt_of(&workspace, 3).await;
    settled_job(&stage.sandbox, &client, &lead).await;

    let holds = |prompt: &str| [prompt.contains("giraffe"), prompt.contains("zebra")];
    assert_eq!(
        (mode, holds(&first), holds(&second), stage.turns(&workspace),),
        (Ok(PermissionMode::Bypass), [true, false], [false, true], 3,),
        "log:\n{}",
        stage.sandbox.isolated.daemon_log()
    );
}

// Covers: a lead that can't open on Claude Code right after the switch goes on
// there once a client attaches and the person writes: the prompt that waited runs after it,
// and the report of a worker that worked all along wakes it, each once.
// Kills: a prompt lost with the failed switch, and a report told to the load
// that is gone.
// Owner: daemon runtime switch (runtime_switch.rs, peer_wake.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_that_could_not_open_on_claude_code_loses_nothing() {
    let stage = Stage::new();
    let workspace = stage.sandbox.workspace.clone();
    let (_daemon, client) = daemon_in(&stage, "tool-call").await;
    let folder = stage.folder("worker-work");
    let lead = on_rho(&stage, &client, "lead").await;
    let worker = worker(&stage, &client, &lead, &folder).await;
    std::fs::write(outage(&stage), "usage").unwrap();
    let settings = stage.sandbox.session_dir(&lead).unwrap();
    let settings = settings.join("agent/settings.json");

    let (refused, kept) = tokio::join!(switch(&client, &lead), async {
        until_under_way(&stage).await;
        send(&stage, &client, &lead, "Mind the giraffe.").await;
        let kept = std::fs::read(&settings).unwrap();
        std::fs::write(&settings, "unreadable").unwrap();
        script_summary(&stage, 1, /*answers*/ true);
        kept
    });
    std::fs::write(&settings, kept).unwrap();
    for turn in [2, 3, 4] {
        stage.script(turn, vec![end()]);
    }
    stage.attach(&client, &lead).await;
    send(&stage, &client, &lead, "Mind the zebra.").await;
    let next = stage.prompt_of(&workspace, 2).await;
    let waited = stage.prompt_of(&workspace, 3).await;
    stage.script_in(&folder, 1, reports_done());
    let heard = stage.prompt_of(&workspace, 4).await;
    settled_job(&stage.sandbox, &client, &worker).await;
    settled_job(&stage.sandbox, &client, &lead).await;

    let (_, why) = refused.expect_err("Claude Code can't open the session");
    let holds = |prompt: &str| [prompt.contains("zebra"), prompt.contains("giraffe")];
    assert_eq!(
        (
            why.starts_with("handed off to"),
            holds(&next),
            holds(&waited),
            told(&heard),
            stage.turns(&workspace),
        ),
        (
            true,
            [true, false],
            [false, true],
            vec![(worker.to_string(), REPORTED.to_owned())],
            4,
        ),
        "{why}\nlog:\n{}",
        stage.sandbox.isolated.daemon_log()
    );
}

/// Has `session`, whose daemon's fixture plays tool calls, start a subagent
/// that runs until the workspace holds `go`.
pub(super) async fn starts_a_subagent(stage: &Stage, client: &Client, session: &SessionId) {
    let sandbox = &stage.sandbox;
    let agents = sandbox.isolated.home.join(".agents/agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join("helper.md"),
        "---\ndescription: Helps\ntools: [bash]\n---\nHelp.\n",
    )
    .unwrap();
    let blocked = json!([{"id": "blocked", "name": "bash",
        "arguments": {"command": "touch began; while [ ! -e go ]; do sleep 0.02; done"}}]);
    let delegates = json!({"id": "delegate", "name": "agent",
        "arguments": {"agent_id": "helper", "prompt": blocked.to_string()}});
    sandbox
        .prompt_tool_call_with_environment(client, session, &delegates, stage.environment.clone())
        .await;
    settled_job(sandbox, client, session).await;
    sandbox
        .poll_until("the subagent to run", async || {
            sandbox.workspace.join("began").exists().then_some(())
        })
        .await;
}

// Covers: a session whose own subagent runs doesn't switch, since the subagent
// lives in the engine it would leave: the refusal says how many run and what
// to do, and once the session heard of its end the switch goes through.
// Kills: a subagent lost with the old engine.
// Owner: daemon runtime switch (runtime_switch.rs, registry_runs.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_whose_subagent_runs_switches_once_it_ended() {
    let stage = Stage::new();
    let sandbox = &stage.sandbox;
    let (_daemon, client) = daemon_in(&stage, "tool-call").await;
    let session = on_rho(&stage, &client, "default").await;
    starts_a_subagent(&stage, &client, &session).await;

    let refused = switch(&client, &session).await;
    std::fs::write(sandbox.workspace.join("go"), "").unwrap();
    let mode = sandbox
        .poll_until("the session to switch", async || {
            switch(&client, &session).await.ok()
        })
        .await;

    let (code, why) = refused.expect_err("a running subagent refuses the switch");
    assert_eq!(
        (code, why.contains("1 subagent;"), mode),
        (Some(ErrorCode::InvalidParams), true, PermissionMode::Bypass,),
        "{why}; log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
