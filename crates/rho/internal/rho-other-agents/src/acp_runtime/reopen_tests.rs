use super::super::{
    handshake::HANDSHAKE_STEP_BUDGET,
    scripted_agent::{LoadScript, Record, Script, ScriptedAgent, Step},
    session::run_on_channel,
    test_support::*,
};
use super::Reopen;
use crate::{
    run_artifacts::AttachmentEvent,
    runtime_sign_in::SignIn,
    subagent::{RunFailure, RunState, RunStatus},
};
use agent_client_protocol::{
    v1::schema::{
        AgentCapabilities, SessionCapabilities, SessionResumeCapabilities, SessionUpdate,
        StopReason,
    },
    Channel, Error,
};
use pretty_assertions::assert_eq;
use serde_json::json;
use std::time::Duration;

fn updates(updates: serde_json::Value) -> Vec<SessionUpdate> {
    serde_json::from_value(updates).unwrap()
}

fn chunk(kind: &str, text: &str) -> serde_json::Value {
    json!({"sessionUpdate": kind, "content": {"type": "text", "text": text}})
}

/// A turn that replies `text`.
fn replies(text: &str) -> Vec<Step> {
    let mut reply = updates(json!([chunk("agent_message_chunk", text)]));
    vec![
        Step::Update {
            update: Box::new(reply.remove(0)),
        },
        Step::Stop {
            reason: StopReason::EndTurn,
        },
    ]
}

/// A later turn of session `earlier`, whose mode must be `plan`, on an
/// agent that offers only `session/load` and answers it as `load` says.
/// The status comes without its times, which differ between runs.
async fn reopen_by_loading(load: LoadScript) -> (RunStatus, Vec<AttachmentEvent>, Record) {
    reopen_within(HANDSHAKE_STEP_BUDGET, load).await
}

/// [`reopen_by_loading`], with `step_budget` for each setup step.
async fn reopen_within(
    step_budget: Duration,
    load: LoadScript,
) -> (RunStatus, Vec<AttachmentEvent>, Record) {
    let dir = tempfile::tempdir().unwrap();
    let mut request = request(dir.path(), None);
    request.overrides.resume = Some("earlier".into());
    let mut policy = TestPolicy::new(dir.path());
    policy.mode = Some("plan".into());
    policy.step_budget = step_budget;
    policy.sign_in = Some(SignIn::ClaudeCode);
    policy.load_meta = json!({"vendor": "load"}).as_object().cloned();
    let (client, agent) = Channel::duplex();
    let (fake, record, _signals) = ScriptedAgent::new(Script {
        modes: vec!["plan".into(), "default".into()],
        load: Some(load),
        ..Script::default()
    });
    tokio::time::timeout(TEST_BUDGET, async {
        let (client, agent) =
            tokio::join!(run_on_channel(request, policy, client), fake.run(agent));
        client.unwrap();
        agent.unwrap();
    })
    .await
    .expect("ACP runtime/agent finished");
    let (mut status, events) = read_artifacts(dir.path());
    status.started_at = None;
    status.finished_at = None;
    let mut record = std::mem::take(&mut *record.lock().unwrap());
    for request in &mut record.requests {
        if let Some(cwd) = request["params"].get_mut("cwd") {
            assert_eq!(*cwd, json!(dir.path()));
            *cwd = json!("<cwd>");
        }
    }
    (status, events, record)
}

// Covers: nothing `session/load` replays reaches the run: with a replayed
// conversation, tool call, usage and old mode, its events, status and
// requests are those of an agent that replays nothing. An update right after
// the answer is the new turn's, and is kept.
// Owner: ACP driver (reopening a session).
#[tokio::test]
async fn a_replay_leaves_no_trace_and_what_follows_it_is_kept() {
    let load = |replay| LoadScript {
        replay: updates(replay),
        after_answer: updates(json!([chunk("agent_message_chunk", "new ")])),
        turns: vec![replies("reply")],
        ..LoadScript::default()
    };
    let replayed = reopen_by_loading(load(json!([
        chunk("user_message_chunk", "old prompt"),
        {"sessionUpdate": "tool_call", "toolCallId": "old", "title": "old call",
         "kind": "execute", "status": "completed"},
        chunk("agent_message_chunk", "old reply"),
        {"sessionUpdate": "usage_update", "used": 9000, "size": 10000,
         "cost": {"amount": 9.0, "currency": "USD"}},
        {"sessionUpdate": "current_mode_update", "currentModeId": "default"},
    ])))
    .await;
    let silent = reopen_by_loading(load(json!([]))).await;

    assert_eq!(
        (
            serde_json::to_value(&replayed.0).unwrap(),
            &replayed.1,
            &replayed.2.requests
        ),
        (
            serde_json::to_value(&silent.0).unwrap(),
            &silent.1,
            &silent.2.requests
        ),
    );
    assert_eq!(
        (silent.0.state, silent.0.result.as_deref()),
        (RunState::Ok, Some("new reply"))
    );
    assert_eq!(
        silent.2.requests[1..],
        [
            json!({"method": "session/load", "params": {
                "sessionId": "earlier", "cwd": "<cwd>", "mcpServers": [],
                "_meta": {"vendor": "load"},
            }}),
            json!({"method": "session/set_mode",
                "params": {"sessionId": "earlier", "modeId": "plan"}}),
            json!({"method": "session/prompt", "params": {
                "sessionId": "earlier", "prompt": [{"type": "text", "text": "task"}],
            }}),
        ]
    );
}

// Covers: which failed reopenings by `session/load` say the conversation is
// gone: the agent's refusal does, one that wants a sign-in says that, and
// an agent that leaves the required mode once it answered fails the run as
// neither.
// Owner: ACP driver (reopening a session).
#[tokio::test]
async fn only_a_refused_load_says_the_conversation_is_gone() {
    let refuses = |refusal| LoadScript {
        refuse: Some(refusal),
        ..LoadScript::default()
    };
    let leaves_its_mode = LoadScript {
        after_answer: updates(json!([
            {"sessionUpdate": "current_mode_update", "currentModeId": "default"},
        ])),
        turns: vec![replies("unfenced")],
        ..LoadScript::default()
    };
    for (load, failure, names) in [
        (
            refuses(Error::invalid_params()),
            Some(RunFailure::ConversationNotRestored),
            "session/load",
        ),
        (
            refuses(Error::auth_required()),
            Some(RunFailure::SignInRequired),
            "signed out",
        ),
        (leaves_its_mode, None, "leaving required mode `plan`"),
    ] {
        let (status, ..) = reopen_by_loading(load).await;
        let error = status.error.unwrap_or_default();
        assert_eq!(
            (status.state, status.failure, error.contains(names)),
            (RunState::Error, failure, true),
            "{error}"
        );
    }
}

// Covers: an agent that is slow to load a session has as long as its policy
// gives a setup step, and past that the error says how long rho waited.
// Owner: ACP driver (reopening a session).
#[tokio::test(start_paused = true)]
async fn a_load_has_as_long_as_the_policy_gives_a_step() {
    let load = || LoadScript {
        takes: HANDSHAKE_STEP_BUDGET * 2,
        turns: vec![replies("reply")],
        ..LoadScript::default()
    };
    let (patient, ..) = reopen_within(HANDSHAKE_STEP_BUDGET * 3, load()).await;
    let (hasty, ..) = reopen_within(HANDSHAKE_STEP_BUDGET, load()).await;
    let waited = format!("{} s", HANDSHAKE_STEP_BUDGET.as_secs());
    let error = hasty.error.unwrap_or_default();
    assert_eq!(
        (
            patient.state,
            hasty.state,
            error.contains("session/load") && error.contains(&waited)
        ),
        (RunState::Ok, RunState::Error, true),
        "{error}"
    );
}

// Covers: an agent that offers both requests is resumed, so it replays
// nothing; one that offers neither cannot reopen a session.
// Owner: ACP driver (reopening a session).
#[test]
fn an_agent_is_resumed_if_it_can_be_and_loaded_otherwise() {
    let offered = |resume: bool, load: bool| {
        let resume = resume.then(SessionResumeCapabilities::new);
        Reopen::offered(
            &AgentCapabilities::new()
                .session_capabilities(SessionCapabilities::new().resume(resume))
                .load_session(load),
        )
    };
    assert_eq!(
        [
            offered(true, true),
            offered(true, false),
            offered(false, true),
            offered(false, false),
        ],
        [
            Some(Reopen::Resume),
            Some(Reopen::Resume),
            Some(Reopen::Load),
            None
        ]
    );
}

// Covers: a session the policy refuses hears nothing more, a new one after
// `session/new` and an earlier one before it is reopened, and the run fails
// with the policy's own words, the earlier one as a conversation that could
// not be restored. Kills: the policy asked after the prompt is sent.
// Owner: ACP driver (session setup).
#[tokio::test]
async fn a_session_the_policy_refuses_is_sent_nothing() {
    for (resume, failure, heard) in [
        (None, None, &["initialize", "session/new"][..]),
        (
            Some("earlier"),
            Some(RunFailure::ConversationNotRestored),
            &["initialize"],
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut request = request(dir.path(), None);
        request.overrides.resume = resume.map(Into::into);
        let mut policy = TestPolicy::new(dir.path());
        policy.refuses = Some("not on rho's agent");
        let (client, agent) = Channel::duplex();
        let (fake, record, _signals) = ScriptedAgent::new(Script {
            load: Some(LoadScript::default()),
            ..Script::default()
        });
        tokio::time::timeout(TEST_BUDGET, async {
            let (client, agent) =
                tokio::join!(run_on_channel(request, policy, client), fake.run(agent));
            client.unwrap();
            agent.unwrap();
        })
        .await
        .expect("ACP runtime/agent finished");
        let status = read_artifacts(dir.path()).0;
        let requests = std::mem::take(&mut record.lock().unwrap().requests);
        assert_eq!(
            (
                status.state,
                status.failure,
                status.error.as_deref(),
                requests
                    .iter()
                    .filter_map(|request| request["method"].as_str())
                    .collect::<Vec<_>>(),
            ),
            (
                RunState::Error,
                failure,
                Some("not on rho's agent"),
                heard.to_vec()
            )
        );
    }
}
