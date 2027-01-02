//! A Claude Code session another session started shares the daemon-wide
//! agent budget: its agent makes its own model requests, so its turn lends
//! its slot only while it does not run alone, waiting on work it started
//! or on a person's answer to one of its served calls, and the agent is
//! blocked in a call of a tool rho serves it, with no tool call of its own
//! in progress; it takes a slot back before that call's result reaches the
//! agent.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{JobList, SessionNewQueried},
    AnswerStop, JobListParams, JobState, SessionId, TurnOutcome,
};
use serde_json::{json, Value};

use super::{
    super::sessions::REPLY, fake_claude_journal, fake_claude_playing, journaled, on_claude_code,
    prompt, settled_job, Part, Sandbox,
};

/// The JSON a served call returned the agent, in its reply as the agent's
/// journal shows it, ahead of any note the tool adds.
fn returned(reply: &Value) -> Value {
    let text = reply["result"]["content"][0]["text"]
        .as_str()
        .expect("the call returned text");
    serde_json::Deserializer::from_str(text)
        .into_iter::<Value>()
        .next()
        .expect("the call returned JSON")
        .expect("the call returned JSON")
}

// Covers: with a one-slot agent budget, a Claude Code session another
// session started, whose turn holds the only slot, starts a `Task` of its
// own and a session through the served `sessions` tool, ends the `Task`,
// and waits for the session with `sessions` `wait`: the turn lends its slot
// while its served calls block the agent and no call of its own runs, so
// the session it started runs, as its child, and `wait` hands the agent
// that session's answer, and the turn completes. That the turn takes a
// slot back before each result goes back is `budget_tests`' to assert.
// Kills: the Claude Code turn holding its slot for the whole turn, as
// before (`Lending::WhileAgentBlocked` in `turn.rs` replaced by holding);
// the agent's end of its own call not heard (`OwnCalls::hear`'s end arm
// dropped: the `Task` counts on). Either way the started session stays
// queued, so `wait` returns `queued`, not done, once its own 30-second
// wait is up, with no outcome.
// Owner: daemon shared agent budget, started Claude Code sessions' served
// calls.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_started_claude_session_lends_its_slot_while_it_waits_in_a_served_call() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_tools_lend.json");
    sandbox.set_config("bypass", "agent_concurrency = 1\n");
    let client = sandbox.start_daemon("tool-call").await;
    let lead = sandbox.new_session(&client).await;
    let session = client
        .request::<SessionNewQueried>(&on_claude_code(&sandbox, environment.clone(), Some(lead)))
        .await
        .expect("the started Claude Code session opens")
        .session;
    let journal = fake_claude_journal(&sandbox);

    prompt(&client, &session, "Start one and wait.", &environment).await;
    // Bounded by the daemon's own `wait`, which the agent's call makes, and
    // the poll's deadline past it.
    let ended = settled_job(&sandbox, &client, &session).await;
    let replies = journaled(&journal, "mcp/message", Part::Reply);
    // Discovery, the listing, `new`, then `wait`.
    let started: SessionId = serde_json::from_value(returned(&replies[2])["session"].clone())
        .expect("`new` names the session it started");
    let mut waited = returned(&replies[3]);
    let fields = waited.as_object_mut().expect("`wait` returns an object");
    let outcome: Option<TurnOutcome> = fields
        .remove("outcome")
        .map(|outcome| serde_json::from_value(outcome).expect("an outcome"));
    // Ids and a resume point that differ from run to run.
    fields.remove("turn");
    fields.remove("cursor");
    let child = client
        .request::<JobList>(&JobListParams::default())
        .await
        .unwrap()
        .jobs
        .into_iter()
        .find(|job| job.session.as_ref() == Some(&started))
        .map(|job| (job.parent, job.state));

    assert_eq!(
        (ended.state, waited, outcome, child),
        (
            JobState::Completed,
            json!({"session": started, "state": "completed", "done": true}),
            Some(TurnOutcome::Answered {
                text: REPLY.to_owned(),
                stop: AnswerStop::EndTurn,
            }),
            Some((Some(ended.id.clone()), JobState::Completed)),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
