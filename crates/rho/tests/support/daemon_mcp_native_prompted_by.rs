//! Who is behind a session's turn (`prompted_by` on its job), read from the
//! job list alone: a person, through a frontend's connection; another
//! agent, a session's `sessions` tool or `rho mcp serve`; or Rho.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionAnswerQuestionByAgent, SessionSteer},
    Client, DaemonFeature, InputAnswer, InputRequestId, JobState, PromptedBy, QuestionAnswer,
    SessionAnswerQuestionByAgentParams, SessionId, SessionSteerParams,
};
use serde_json::{json, Value};

use super::{
    attach_taking_turns, job_of, native, notified, restart, started_while_idle, taking_turns,
};
use crate::{
    detach::{detach, session_of},
    mcp::{bash, bash_call, call, elsewhere, stdio_server, Sandbox},
    sessions::{answer, settled_job},
};

/// A bash call that says it started, then blocks until `go` exists.
fn blocked_until(go: &str) -> String {
    format!("touch {go}.started; while [ ! -e {go} ]; do sleep 0.02; done")
}

/// Waits until `path` exists.
async fn appears(sandbox: &Sandbox, path: &std::path::Path) {
    sandbox
        .poll_until("the turn's command to start", async || {
            path.exists().then_some(())
        })
        .await;
}

/// Who is behind `session`'s last turn, once it ended.
async fn behind(sandbox: &Sandbox, client: &Client, session: &SessionId) -> Option<PromptedBy> {
    settled_job(sandbox, client, session).await.prompted_by
}

// Covers: the job list says a person is behind the turn they prompted, also
// with `rho run --detach`, whose connection may answer nothing; an agent
// behind the one another session's tool or an MCP client prompted and the
// one a child's report woke; and a restarted daemon still says so. The turn
// that continues a person's interrupted one is still the person's, not
// Rho's; and the hello names the feature. A client otherwise alerts them
// for their agents' turns, or never for their own.
// Owner: daemon turn start (`sessions/start.rs`, `idle_wake.rs`,
// `restart_resume.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_says_who_prompted_its_turn_across_a_restart() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let workspace = elsewhere(&sandbox);
    let client = sandbox.start_daemon("tool-call").await;
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    let lead = sandbox
        .new_session_with_setup(&client, taking_turns())
        .await;
    let before_any = job_of(&client, &lead).await.prompted_by;

    let start = native(json!({
        "action": "new",
        "workspace": workspace,
        "prompt": bash(&blocked_until("go")),
    }));
    sandbox.prompt_tool_call(&client, &lead, &start).await;
    let child = started_while_idle(&sandbox, &client, &lead).await;
    let lead_prompted = behind(&sandbox, &client, &lead).await;
    let child_running = job_of(&client, &child).await.prompted_by;
    std::fs::write(workspace.join("go"), "").unwrap();
    notified(&sandbox, &client, &lead).await;
    let lead_woken = behind(&sandbox, &client, &lead).await;
    assert_eq!(sandbox.prompt(&client, &child).await, Ok(()));
    let child_by_person = behind(&sandbox, &client, &child).await;
    let prompt = json!({"session": child, "prompt": "hello"});
    call(&host, "prompt", prompt).await.unwrap();
    let child_by_outsider = behind(&sandbox, &client, &child).await;
    let detached = session_of(&detach(&sandbox, "tool-call", &["hello"]));
    let by_command = behind(&sandbox, &client, &detached).await;

    let cut_short = sandbox
        .new_session_with_setup(&client, taking_turns())
        .await;
    let never = bash_call(&blocked_until("never"));
    sandbox.prompt_tool_call(&client, &cut_short, &never).await;
    appears(&sandbox, &sandbox.workspace.join("never.started")).await;
    let client = restart(&sandbox).await;
    let kept = (
        behind(&sandbox, &client, &lead).await,
        behind(&sandbox, &client, &child).await,
    );
    attach_taking_turns(&sandbox, &client, &cut_short).await;
    let continued = settled_job(&sandbox, &client, &cut_short).await;

    let (person, agent) = (Some(PromptedBy::Person), Some(PromptedBy::Agent));
    assert_eq!(
        (
            client
                .daemon_features()
                .contains(&DaemonFeature::PromptedBy),
            before_any,
            (lead_prompted, lead_woken),
            (child_running, child_by_person, child_by_outsider),
            by_command,
            kept,
            (continued.state, continued.prompted_by),
        ),
        (
            true,
            None,
            (person, agent),
            (agent, person, agent),
            person,
            (agent, agent),
            (JobState::Completed, person),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// How someone turns to an agent's running turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Joins {
    Steer,
    Answer,
}

// Covers: a person who steers an agent's running turn, or answers its
// question, makes it theirs; an outside agent that does either over an
// agent's connection leaves it the agent's, though neither names a session.
// Owner: daemon steer and answer (`sessions/steer.rs`, `sessions/answer.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_who_joins_an_agents_turn_makes_it_theirs() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let person = sandbox.start_daemon("tool-call").await;
    let agent = sandbox.connect_as_agent().await;
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    let cases = [
        (Joins::Steer, PromptedBy::Person),
        (Joins::Steer, PromptedBy::Agent),
        (Joins::Answer, PromptedBy::Person),
        (Joins::Answer, PromptedBy::Agent),
    ];
    let mut seen = Vec::new();
    for (at, (joins, who)) in cases.into_iter().enumerate() {
        let go = format!("go-{at}");
        let prompt = match joins {
            Joins::Steer => bash(&blocked_until(&go)),
            Joins::Answer => json!({
                "id": "ask",
                "name": "questionnaire",
                "arguments": {"questions": [
                    {"id": "go", "question": "Ship it?", "choices": ["Yes", "No"]},
                ]},
            })
            .to_string(),
        };
        let new = json!({"workspace": sandbox.workspace, "prompt": prompt});
        let started = call(&host, "new", new).await.unwrap();
        let session = SessionId::new(started["session"].as_str().unwrap());
        match joins {
            Joins::Steer => {
                appears(&sandbox, &sandbox.workspace.join(format!("{go}.started"))).await;
                let client = match who {
                    PromptedBy::Person => &person,
                    _ => &agent,
                };
                let steer = SessionSteerParams {
                    session: session.clone(),
                    text: "use tabs".into(),
                };
                client.request::<SessionSteer>(&steer).await.unwrap();
                std::fs::write(sandbox.workspace.join(&go), "").unwrap();
            }
            Joins::Answer => {
                let request = asked(&sandbox, &person, &session).await;
                let answers = [("go".to_owned(), vec!["Yes".to_owned()])].into();
                match who {
                    PromptedBy::Person => {
                        let yes = InputAnswer::Answers { answers };
                        answer(&person, &session, request, yes).await.unwrap();
                    }
                    _ => {
                        let yes = QuestionAnswer::Answers { answers };
                        let params =
                            SessionAnswerQuestionByAgentParams::new(session.clone(), request, yes);
                        agent
                            .request::<SessionAnswerQuestionByAgent>(&params)
                            .await
                            .unwrap();
                    }
                }
            }
        }
        seen.push((joins, behind(&sandbox, &person, &session).await));
    }

    assert_eq!(
        seen,
        cases.map(|(joins, who)| (joins, Some(who))),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// The request `session` waits on, once it asks.
async fn asked(sandbox: &Sandbox, client: &Client, session: &SessionId) -> InputRequestId {
    sandbox
        .poll_until("the session to ask", async || {
            let live = job_of(client, session).await.live?;
            live.inputs.first().map(|request| request.id)
        })
        .await
}

// Covers: a process a turn left running wakes the idle session when it
// ends: Rho is behind that turn after an agent's prompt, and the person
// after theirs, who still waits on it. Kills reading the wrong work as left
// at a turn's end, which leaves the person unalerted.
// Owner: daemon wake (`sessions/awaited.rs`, `idle_wake.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_turn_a_finished_process_wakes_is_the_waiting_persons() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    let session = sandbox
        .new_session_with_setup(&client, taking_turns())
        .await;
    let process = |go: &str| -> Value {
        json!({
            "id": "process",
            "name": "process",
            "arguments": {"action": "start", "command": blocked_until(go)},
        })
    };

    let by_agent = json!({"session": session, "prompt": process("first").to_string()});
    call(&host, "prompt", by_agent).await.unwrap();
    let agents = delivered(&sandbox, &client, &session, "first").await;
    sandbox
        .prompt_tool_call(&client, &session, &process("second"))
        .await;
    let persons = delivered(&sandbox, &client, &session, "second").await;

    assert_eq!(
        (agents, persons),
        (
            (Some(PromptedBy::Agent), Some(PromptedBy::Rho)),
            (Some(PromptedBy::Person), Some(PromptedBy::Person)),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// Who is behind `session`'s turn that left the process waiting for `go`
/// running, and then the turn its end wakes.
async fn delivered(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    go: &str,
) -> (Option<PromptedBy>, Option<PromptedBy>) {
    let left = settled_job(sandbox, client, session).await;
    std::fs::write(sandbox.workspace.join(go), "").unwrap();
    let woken = sandbox
        .poll_until("the turn the process's end wakes to end", async || {
            let job = job_of(client, session).await;
            let ended = job.seen.turn_ended_at_ms;
            (ended.is_some() && ended != left.seen.turn_ended_at_ms).then_some(job)
        })
        .await;
    (left.prompted_by, woken.prompted_by)
}
