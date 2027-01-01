//! What the sessions a lead on Claude Code starts tell it, and what they ask
//! it and the person: the sessions of [`super`]'s scripted adapter, each in
//! a folder of its own.

use std::path::Path;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionAttach, SessionNewQueried, SessionSteer},
    AgentRuntime, Ask, Client, InputAnswer, InputAsker, JobState, PermissionMode, PromptedBy,
    SessionAttachParams, SessionChange, SessionEvent, SessionId, SessionNewParams, SessionNewQuery,
    SessionSteerParams,
};
use serde_json::{json, Value};

use super::{call, configure, end, list_tools, say, taking_turns, Stage};
use crate::{
    acp_sessions::{answer, conversation, journaled, next_input, prompt, Part},
    sessions::{settled_job, Follower, Sandbox},
};

#[path = "daemon_acp_leads_tree.rs"]
mod tree;

/// What a started session's notice says of one that reported `done`.
pub(super) const REPORTED: &str = "completed, reporting done";

/// The step that reports `done` to the session's starter.
fn report_done() -> Value {
    call("report", "report_to_starter", json!({"kind": "done"}))
}

/// What a turn does that reports `done` and ends.
pub(super) fn reports_done() -> Vec<Value> {
    vec![report_done(), say("the change is ready"), end()]
}

/// The step that starts a session of agent `agent` in `folder`.
fn start(agent: &str, folder: &Path) -> Value {
    call(
        agent,
        "sessions",
        json!({"action": "new", "workspace": folder, "agent": agent, "prompt": "Own the change."}),
    )
}

/// The step that prompts `session` with `text`.
pub(super) fn prompts(session: &SessionId, text: &str) -> Value {
    call(
        "again",
        "sessions",
        json!({"action": "prompt", "session": session, "prompt": text}),
    )
}

/// Each session the notices in `prompt` tell of, with the state they name.
pub(super) fn told(prompt: &str) -> Vec<(String, String)> {
    prompt
        .lines()
        .filter_map(|line| {
            let (session, state) = line.strip_prefix("session ")?.split_once(": ")?;
            // Past the session's id, its name.
            let session = session.split_once(' ').map_or(session, |(id, _)| id);
            Some((session.to_owned(), state.to_owned()))
        })
        .collect()
}

/// The one session a notice in `prompt` tells of, and the kind of news: its
/// state up to the first detail.
pub(super) fn told_kind(prompt: &str) -> Vec<(String, String)> {
    told(prompt)
        .into_iter()
        .map(|(session, state)| {
            let kind = state.split([',', ':', ' ']).next().unwrap_or_default();
            (session, kind.to_owned())
        })
        .collect()
}

impl Stage {
    /// Turn 1 of `starter`, which works in `folder`, once `starts` ran: the
    /// session each of them started. The started sessions' own first turns
    /// wait for their scripts meanwhile, so none reports into this turn.
    async fn started(&self, client: &Client, starter: &SessionId, folder: &Path) -> Vec<SessionId> {
        let ended = settled_job(&self.sandbox, client, starter).await;
        assert_eq!(ended.state, JobState::Completed, "{}", self.log());
        journaled(
            &self.file_in(folder, 1, "jsonl"),
            "mcp/message",
            Part::Reply,
        )
        .iter()
        .map(|reply| {
            let text = reply["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default();
            serde_json::Deserializer::from_str(text)
                .into_iter::<Value>()
                .next()
                .and_then(Result::ok)
                .and_then(|started| started["session"].as_str().map(SessionId::new))
                .unwrap_or_else(|| panic!("a session starts: {reply}\n{}", self.log()))
        })
        .collect()
    }

    /// The `pr-worker` that `lead`, in the sandbox's workspace, starts in
    /// `folder` in its first turn. It plays `first` once that turn ended.
    async fn worker(
        &self,
        client: &Client,
        lead: &SessionId,
        folder: &Path,
        first: Vec<Value>,
    ) -> SessionId {
        self.script(1, vec![start("pr-worker", folder), end()]);
        prompt(client, lead, "Run the goal.", &self.environment).await;
        let mut started = self.started(client, lead, &self.sandbox.workspace).await;
        self.script_in(folder, 1, first);
        started.pop().expect("the lead started its worker")
    }

    fn log(&self) -> String {
        format!("log:\n{}", self.sandbox.isolated.daemon_log())
    }
}

// Covers: a worker on Claude Code tells its lead there nothing as a turn
// ends while work of its own can still wake it, and its report wakes the
// lead once, with its answer, for a turn an agent prompted; a worker that
// reported `done` is marked done.
// Owner: daemon wake for started sessions, on an external runtime.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_workers_report_wakes_its_claude_lead_once() {
    let stage = Stage::new();
    let client = stage.sandbox.start_daemon("tool-call").await;
    let folder = stage.folder("worker-work");
    let gate = folder.join("gate");
    let made = std::process::Command::new("mkfifo").arg(&gate).status();
    assert!(made.unwrap().success());
    let lead = stage.open_lead(&client).await;
    let waits = json!({"action": "start", "command": "cat gate"});
    let first = vec![call("wait", "process", waits), say("still working"), end()];
    let worker = stage.worker(&client, &lead, &folder, first).await;
    let quiet = settled_job(&stage.sandbox, &client, &worker).await.state;

    stage.script_in(&folder, 2, reports_done());
    stage.script(2, vec![end()]);
    std::fs::write(&gate, "go\n").unwrap();
    // The first turn the lead was woken for, so a wake for the quiet turn
    // would be this one.
    let heard = stage.prompt_of(&stage.sandbox.workspace, 2).await;
    let lead_job = settled_job(&stage.sandbox, &client, &lead).await;
    stage
        .sandbox
        .poll_until("the worker to be marked done", async || {
            let row = stage.row(&client, &worker).await;
            (row["mark"]["kind"] == "done").then_some(())
        })
        .await;

    assert_eq!(
        (
            quiet,
            told(&heard),
            heard.contains("the change is ready"),
            (lead_job.state, lead_job.prompted_by),
            stage.turns(&stage.sandbox.workspace),
        ),
        (
            JobState::Completed,
            vec![(worker.to_string(), REPORTED.to_owned())],
            true,
            (JobState::Completed, Some(PromptedBy::Agent)),
            2,
        ),
        "{}",
        stage.log()
    );
}

// Covers: a steer that reaches a worker on Claude Code once it wrote its
// report is taken in the same turn, after the report, and the lead reads
// the report, not what the worker said of the steer. A miss tells the lead
// that answer as the report.
// Owner: daemon wake for started sessions, on an external runtime (what a
// report says).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_steer_does_not_replace_a_claude_workers_report() {
    let stage = Stage::new();
    let client = stage.sandbox.start_daemon("tool-call").await;
    let folder = stage.folder("worker-work");
    let lead = stage.open_lead(&client).await;
    let supervised = SessionChange::StartedSessionPermissionMode {
        mode: Some(PermissionMode::Supervised),
    };
    configure(&client, &lead, supervised).await.unwrap();
    stage.script(1, vec![start("pr-worker", &folder), end()]);
    prompt(&client, &lead, "Run the goal.", &stage.environment).await;
    let started = stage.started(&client, &lead, &stage.sandbox.workspace);
    let worker = started.await.remove(0);
    let bash = json!({"toolCallId": "toolu_bash", "title": "touch go", "kind": "execute",
        "rawInput": {"command": "touch go"}});
    // Holds the turn open past the report until the person approves.
    let approve = json!({"step": "permission", "title": "touch go", "call": bash});
    let prompts = vec![
        vec![report_done(), say("the change is ready"), approve, end()],
        vec![say("noted the steer"), end()],
    ];
    stage.script_prompts_in(&folder, 1, prompts);
    let (mut follower, _) =
        Follower::attach(&stage.sandbox, &worker, Vec::new(), /*after*/ None).await;
    let approval = next_input(&mut follower).await;
    let steer = SessionSteerParams {
        session: worker.clone(),
        text: "Mind the docs.".to_owned(),
    };
    client.request::<SessionSteer>(&steer).await.unwrap();
    stage.script(2, vec![end()]);
    answer(&client, &worker, &approval, InputAnswer::AllowOnce).await;

    let heard = stage.prompt_of(&stage.sandbox.workspace, 2).await;
    settled_job(&stage.sandbox, &client, &worker).await;
    let journal = stage.file_in(&folder, 1, "jsonl");
    let prompted = journaled(&journal, "session/prompt", Part::Param("prompt")).len();

    assert_eq!(
        (
            told(&heard),
            heard.contains("the change is ready"),
            heard.contains("noted the steer"),
            (prompted, stage.turns(&folder)),
        ),
        (
            vec![(worker.to_string(), REPORTED.to_owned())],
            true,
            false,
            (2, 1),
        ),
        "{}",
        stage.log()
    );
}

/// How a worker's first turn ends with nothing left to wake it.
#[derive(Clone, Copy, Debug)]
enum Stops {
    WithoutReport,
    Failing,
}

// Covers: a worker on Claude Code that stops tells its lead so rather than
// leave it waiting for good: one whose turn ended without a report and that
// nothing will wake, and one whose turn failed.
// Owner: daemon wake for started sessions, on an external runtime (the
// safety net).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_worker_that_stops_tells_its_lead() {
    let cases = [
        (Stops::WithoutReport, JobState::Completed, "completed"),
        (Stops::Failing, JobState::Failed, "failed"),
    ];
    for (stops, state, news) in cases {
        let stage = Stage::new();
        let client = stage.sandbox.start_daemon("tool-call").await;
        let folder = stage.folder("worker-work");
        let lead = stage.open_lead(&client).await;
        let first = match stops {
            Stops::WithoutReport => vec![say("stopped here"), end()],
            Stops::Failing => vec![json!({"step": "idle", "stop_reason": {
                "stopReason": "error",
                "error": {"code": -32603, "message": "stopped here"},
            }})],
        };
        let worker = stage.worker(&client, &lead, &folder, first).await;
        stage.script(2, vec![end()]);
        let heard = stage.prompt_of(&stage.sandbox.workspace, 2).await;
        let ended = settled_job(&stage.sandbox, &client, &worker).await;

        assert_eq!(
            (
                ended.state,
                told_kind(&heard),
                heard.contains("stopped here"),
            ),
            (state, vec![(worker.to_string(), news.to_owned())], true),
            "{stops:?}, {}",
            stage.log()
        );
    }
}

/// Appends each event the `input_requested` hook hears to the file returned.
fn hear_requests(sandbox: &Sandbox) -> std::path::PathBuf {
    let home = sandbox.isolated.rho_home();
    let heard = home.join("asked.jsonl");
    let hook = format!("cat >> '{}'", heard.display());
    std::fs::write(
        home.join("hooks.toml"),
        format!(
            "version = 1\n\n[[hook]]\nid = \"notify\"\non = \"input_requested\"\ncommand = [\"/bin/sh\", \"-c\", {hook:?}]\ntimeout = \"5s\"\n"
        ),
    )
    .unwrap();
    heard
}

// Covers: a question a worker on Claude Code asks returns at once, so its
// turn ends; the question is held by its lead there, which it wakes, and
// the `input_requested` hooks hear it; the lead's answer wakes the worker
// with it, for a turn an agent prompted.
// Owner: daemon sessions on an external runtime (served questions of a
// reporting session).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_workers_question_goes_to_its_lead_whose_answer_wakes_it() {
    let stage = Stage::new();
    let asked = hear_requests(&stage.sandbox);
    let client = stage.sandbox.start_daemon("tool-call").await;
    let folder = stage.folder("worker-work");
    let lead = stage.open_lead(&client).await;
    let ask = call(
        "ask",
        "questionnaire",
        json!({"questions": [{"id": "color", "question": "Which color?",
            "type": "choice", "choices": ["Red", "Blue"]}]}),
    );
    let worker = stage
        .worker(&client, &lead, &folder, vec![ask, end()])
        .await;
    // Unanswered, as the lead's next turn has no script yet.
    let ended = settled_job(&stage.sandbox, &client, &worker).await.state;
    let (mut follower, _) = Follower::attach(&stage.sandbox, &worker, Vec::new(), None).await;
    let request = next_input(&mut follower).await;
    let hook: Value = stage
        .sandbox
        .poll_until("the hook to run", async || {
            let written = std::fs::read_to_string(&asked).ok()?;
            serde_json::from_str(written.lines().next()?).ok()
        })
        .await;

    let answers = json!({"action": "answer", "session": worker, "request": request.id,
        "answers": {"color": ["Blue"]}});
    stage.script(2, vec![call("answer", "sessions", answers), end()]);
    stage.script_in(&folder, 2, reports_done());
    let heard = stage.prompt_of(&stage.sandbox.workspace, 2).await;
    let woken = stage.prompt_of(&folder, 2).await;
    let answered = settled_job(&stage.sandbox, &client, &worker).await;

    assert_eq!(
        (
            ended,
            matches!(request.ask, Ask::Question(_)),
            (request.asker, request.held_by),
            [&hook["identity"]["session_id"], &hook["payload"]["kind"]],
            told_kind(&heard),
            woken.contains("Blue"),
            (answered.state, answered.prompted_by),
        ),
        (
            JobState::Completed,
            true,
            (InputAsker::Session, Some(lead)),
            [&json!(worker), &json!("question")],
            vec![(worker.to_string(), "waiting_for_input".to_owned())],
            true,
            (JobState::Completed, Some(PromptedBy::Agent)),
        ),
        "{}",
        stage.log()
    );
}

// Covers: `rho daemon restart` leaves a lead and its worker on Claude Code
// as they were: the lead, reopened, hears the worker's turn was
// interrupted, and prompts it; the worker, reopened by that prompt, resumes
// its own conversation there and still reports to the lead.
// Owner: daemon sessions on an external runtime (reopen of a reporting
// session).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_lead_and_its_worker_go_on_across_a_restart() {
    let stage = Stage::new();
    let client = stage.sandbox.start_daemon("tool-call").await;
    let folder = stage.folder("worker-work");
    let lead = stage.open_lead(&client).await;
    let hang = vec![json!({"step": "hang"})];
    let worker = stage.worker(&client, &lead, &folder, hang).await;
    stage.prompt_of(&folder, 1).await;
    drop(client);
    let restarted = stage
        .sandbox
        .rho("tool-call")
        .args(["daemon", "restart"])
        .status()
        .unwrap();
    assert!(restarted.success(), "{}", stage.log());
    let client = stage.sandbox.connect().await;

    stage.script(2, vec![prompts(&worker, "Carry on."), end()]);
    client
        .request::<SessionAttach>(&SessionAttachParams {
            session: lead.clone(),
            after: None,
            environment: stage.environment.clone(),
            setup: taking_turns(),
        })
        .await
        .unwrap_or_else(|error| panic!("the lead reopens: {error}\n{}", stage.log()));
    let interrupted = stage.prompt_of(&stage.sandbox.workspace, 2).await;
    settled_job(&stage.sandbox, &client, &lead).await;
    stage.script_in(&folder, 2, reports_done());
    stage.script(3, vec![end()]);
    let heard = stage.prompt_of(&stage.sandbox.workspace, 3).await;
    let resumed = [stage.sandbox.workspace.as_path(), folder.as_path()].map(|folder| {
        let journal = stage.file_in(folder, 2, "jsonl");
        journaled(&journal, "session/resume", Part::Param("sessionId")).len()
    });

    assert_eq!(
        (told_kind(&interrupted), resumed, told(&heard)),
        (
            vec![(worker.to_string(), "interrupted".to_owned())],
            [1, 1],
            vec![(worker.to_string(), REPORTED.to_owned())],
        ),
        "{}",
        stage.log()
    );
}

// Covers: a supervised worker on Claude Code asks the person to approve a
// tool call in its own session, though a session started it, and its turn
// lends its slot meanwhile: with a one-slot agent budget another worker's
// turn runs to its end. The person's approval reaches the agent, and the
// worker completes.
// Owner: daemon sessions on an external runtime (attendance), daemon shared
// agent budget.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_workers_approval_waits_for_the_person_without_its_slot() {
    let stage = Stage::new();
    stage
        .sandbox
        .set_config("bypass", "agent_concurrency = 1\n");
    let client = stage.sandbox.start_daemon("tool-call").await;
    let folders = [stage.folder("worker-work"), stage.folder("other-work")];
    let lead = stage.open_lead(&client).await;
    let supervised = SessionChange::StartedSessionPermissionMode {
        mode: Some(PermissionMode::Supervised),
    };
    configure(&client, &lead, supervised).await.unwrap();
    let starts = folders.iter().map(|folder| start("pr-worker", folder));
    stage.script(1, starts.chain([end()]).collect());
    prompt(&client, &lead, "Run the goal.", &stage.environment).await;
    let started = stage
        .started(&client, &lead, &stage.sandbox.workspace)
        .await;
    let [worker, other] = started.as_slice() else {
        panic!("the lead started two workers, not {started:?}");
    };
    let bash = json!({"toolCallId": "toolu_bash", "title": "touch go", "kind": "execute",
        "rawInput": {"command": "touch go"}});
    let approve = json!({"step": "permission", "title": "touch go", "call": bash});
    stage.script_in(
        &folders[0],
        1,
        vec![approve, report_done(), say("the change is ready"), end()],
    );
    let (mut follower, _) = Follower::attach(&stage.sandbox, worker, Vec::new(), None).await;
    let approval = next_input(&mut follower).await;

    // Its turn waits for the only slot, which the first worker's holds
    // unless it lent it.
    stage.script_in(&folders[1], 1, vec![say("ran meanwhile"), end()]);
    let meanwhile = settled_job(&stage.sandbox, &client, other).await.state;
    let waiting = stage.job(&client, worker).await.state;
    answer(&client, worker, &approval, InputAnswer::AllowOnce).await;
    let approved = settled_job(&stage.sandbox, &client, worker).await.state;
    let replies = journaled(
        &stage.file_in(&folders[0], 1, "jsonl"),
        "session/request_permission",
        Part::Reply,
    );

    assert_eq!(
        (
            matches!(approval.ask, Ask::Approval(_)),
            approval.held_by,
            (meanwhile, waiting, approved),
            replies
                .iter()
                .map(|reply| reply["outcome"]["optionId"].clone())
                .collect::<Vec<_>>(),
        ),
        (
            true,
            None,
            (
                JobState::Completed,
                JobState::WaitingForInput,
                JobState::Completed
            ),
            vec![json!("allow")],
        ),
        "{}",
        stage.log()
    );
}

// Covers: a prompt a lead sends its worker on Claude Code shows to the
// worker's clients as the lead wrote it, live and in a replay, though the
// worker's agent reads which session it came from.
// Owner: daemon sessions on an external runtime (prompts of a session).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leads_prompts_show_as_it_wrote_them() {
    let stage = Stage::new();
    let client = stage.sandbox.start_daemon("tool-call").await;
    let folder = stage.folder("worker-work");
    let lead = stage.open_lead(&client).await;
    let worker = stage
        .worker(&client, &lead, &folder, vec![report_done(), end()])
        .await;
    settled_job(&stage.sandbox, &client, &worker).await;
    let (mut follower, attached) =
        Follower::attach(&stage.sandbox, &worker, Vec::new(), None).await;
    for _ in 0..attached.replay_events {
        follower.read_until(|_| true).await;
    }
    // Woken by the report.
    stage.script(2, vec![prompts(&worker, "And the docs."), end()]);
    stage.script_in(&folder, 2, vec![report_done(), end()]);
    follower
        .read_until(|event| matches!(event, SessionEvent::UserMessage { .. }))
        .await;
    let shown: Vec<SessionEvent> = follower.leave().await.into_iter().map(|(_, e)| e).collect();
    let stamp = format!("[from session {lead}");
    let read = [
        stage.prompt_of(&folder, 1).await,
        stage.prompt_of(&folder, 2).await,
    ];

    assert_eq!(
        (
            conversation(&shown),
            read.map(|prompt| prompt.contains(&stamp)),
        ),
        (
            vec![
                "person: Own the change.".to_owned(),
                "person: And the docs.".to_owned(),
            ],
            [true, true],
        ),
        "{}",
        stage.log()
    );
}

// Covers: a lead a person opened on Claude Code runs its whole workstream
// there, with nothing chosen for the sessions it starts: its orchestrator,
// at the lead's effort, and the worker that one starts; the worker's report
// wakes the orchestrator, whose own report wakes the lead.
// Owner: daemon sessions other sessions start (their runtime).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_leads_workstream_runs_on_claude_code() {
    let stage = Stage::new();
    let client = stage.sandbox.start_daemon("tool-call").await;
    let orchestrator_folder = stage.folder("orchestrator-work");
    let worker_folder = stage.folder("worker-work");
    let lead = stage.open_lead(&client).await;
    configure(
        &client,
        &lead,
        SessionChange::RuntimeOptions {
            options: [("effort".into(), "high".into())].into(),
        },
    )
    .await
    .unwrap();
    stage.script(1, vec![start("orchestrator", &orchestrator_folder), end()]);
    prompt(&client, &lead, "Run the goal.", &stage.environment).await;
    let orchestrator = stage
        .started(&client, &lead, &stage.sandbox.workspace)
        .await
        .remove(0);
    let starts = vec![start("pr-worker", &worker_folder), end()];
    stage.script_in(&orchestrator_folder, 1, starts);
    stage.prompt_of(&orchestrator_folder, 1).await;
    let worker = stage
        .started(&client, &orchestrator, &orchestrator_folder)
        .await
        .remove(0);
    stage.script_in(&worker_folder, 1, reports_done());
    stage.script_in(&orchestrator_folder, 2, reports_done());
    stage.script(2, vec![end()]);
    let orchestrator_heard = stage.prompt_of(&orchestrator_folder, 2).await;
    let lead_heard = stage.prompt_of(&stage.sandbox.workspace, 2).await;
    let effort = |folder: &Path| {
        let journal = stage.file_in(folder, 1, "jsonl");
        journaled(&journal, "session/new", Part::Param("_meta"))[0]["claudeCode"]["options"]
            ["effort"]
            .clone()
    };

    assert_eq!(
        (
            [
                stage.listed(&client, &orchestrator).await,
                stage.listed(&client, &worker).await,
            ],
            [effort(&orchestrator_folder), effort(&worker_folder)],
            told(&orchestrator_heard),
            told(&lead_heard),
        ),
        (
            [
                json!(["orchestrator", "claude-cli"]),
                json!(["pr-worker", "claude-cli"]),
            ],
            [json!("high"), Value::Null],
            vec![(worker.to_string(), REPORTED.to_owned())],
            vec![(orchestrator.to_string(), REPORTED.to_owned())],
        ),
        "{}",
        stage.log()
    );
}

/// The session notifications a session on rho's loop saved, in order.
pub(super) fn saved_notices(sandbox: &Sandbox, session: &SessionId) -> Vec<String> {
    sandbox
        .session_records(session)
        .iter()
        .filter_map(|record| record["transition"]["delta"]["appended_history"].as_array())
        .flatten()
        .filter_map(|message| message["BoundaryInput"].as_array())
        .flatten()
        .filter_map(|block| block["Text"].as_str())
        .filter(|text| text.starts_with("[session notification]"))
        .map(str::to_owned)
        .collect()
}

// Covers: a lead on rho's loop whose started sessions a person set to
// Claude Code runs its worker there, and the worker's report wakes the lead
// as one on rho's loop does.
// Owner: daemon wake for started sessions, across runtimes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_worker_reports_to_a_lead_on_rhos_loop() {
    let stage = Stage::new();
    let sandbox = &stage.sandbox;
    let client = sandbox.start_daemon("tool-call").await;
    let folder = stage.folder("worker-work");
    let lead = client
        .request::<SessionNewQueried>(&SessionNewQuery::new(
            SessionNewParams {
                cwd: sandbox.workspace.clone(),
                environment: stage.environment.clone(),
                agent: Some("lead".to_owned()),
                setup: taking_turns(),
                parent: None,
                grant: None,
                worktree: false,
            },
            /*runtime*/ None,
        ))
        .await
        .expect("the lead opens on rho's loop")
        .session;
    let on_claude = SessionChange::StartedSessionRuntime {
        runtime: AgentRuntime::ClaudeCli,
        model: None,
    };
    configure(&client, &lead, on_claude).await.unwrap();
    let starts = json!({"id": "start", "name": "sessions", "arguments": {"action": "new",
        "workspace": folder, "agent": "pr-worker", "prompt": "Own the change."}});
    sandbox
        .prompt_tool_call_with_environment(&client, &lead, &starts, stage.environment.clone())
        .await;
    settled_job(sandbox, &client, &lead).await;
    stage.script_in(
        &folder,
        1,
        vec![
            list_tools(),
            report_done(),
            say("the change is ready"),
            end(),
        ],
    );
    let notices = sandbox
        .poll_until("the lead to be told", async || {
            let notices = saved_notices(sandbox, &lead);
            (!notices.is_empty()).then_some(notices)
        })
        .await;
    let lead_job = settled_job(sandbox, &client, &lead).await;
    let told = told(&notices.join("\n"));
    let [(worker, state)] = told.as_slice() else {
        panic!("one session told the lead, not {told:?}");
    };

    assert_eq!(
        (
            state.as_str(),
            stage.listed(&client, &SessionId::new(worker)).await,
            lead_job.prompted_by,
        ),
        (
            REPORTED,
            json!(["pr-worker", "claude-cli"]),
            Some(PromptedBy::Agent),
        ),
        "{}",
        stage.log()
    );
}
