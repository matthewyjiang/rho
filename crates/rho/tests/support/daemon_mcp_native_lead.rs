//! Model selection and public replies in the built-in lead flow.

use pretty_assertions::{assert_eq, assert_ne};
use rho_protocol::{
    methods::SessionConfigure, ModelRef, ReasoningLevel, SessionChange, SessionConfigureParams,
    SessionId, SessionOptions,
};
use serde_json::json;

use super::super::{native, restart};
use super::{children, new_lead, script, session_in, workspace_named, Children};
use crate::{mcp::Sandbox, sessions::Follower};

/// What a session runs on: its model and reasoning level.
fn runs_on(options: &SessionOptions) -> (ModelRef, Option<ReasoningLevel>) {
    (
        options.model.current.clone(),
        options
            .reasoning
            .as_ref()
            .map(|reasoning| reasoning.current),
    )
}

/// What `session` runs on, as a client attaching to it now is shown.
async fn attached_runs_on(
    sandbox: &Sandbox,
    session: &SessionId,
) -> (ModelRef, Option<ReasoningLevel>) {
    let (_follower, attached) = Follower::attach(sandbox, session, Vec::new(), None).await;
    runs_on(&attached.options)
}

// Covers: an `orchestrator` a lead starts runs on the lead's own model and
// reasoning, not the model the lead chose for the sessions it starts, and
// keeps them across a daemon restart; the `pr-worker` it starts runs on
// the chosen model; a model the `new` names replaces the lead's. A miss
// runs the orchestrator on a model nobody chose for it, or loses it on the
// next reopen.
// Owner: daemon sessions other sessions start (`session_model: starter`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_orchestrator_runs_on_its_leads_model_and_its_workers_on_the_chosen_one() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let (orchestrator_work, asked_work, worker_work) = (
        workspace_named(&sandbox, "orchestrator-work"),
        workspace_named(&sandbox, "asked-work"),
        workspace_named(&sandbox, "worker-work"),
    );
    let client = sandbox.start_daemon("tool-call").await;
    let lead = new_lead(&sandbox, &client).await;
    // Another model than the lead's own, so the two differ.
    let chosen = ModelRef {
        provider: "xai".into(),
        model: "grok-4.7".into(),
    };
    assert_ne!(lead.options.model.current, chosen);
    client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session: lead.session.clone(),
            change: SessionChange::StartedSessionModel {
                model: Some(chosen.clone()),
            },
        })
        .await
        .unwrap();
    let worker = native(json!({
        "action": "new",
        "workspace": worker_work,
        "agent": "pr-worker",
        "prompt": script(&[vec![]]),
    }));
    let orchestrator = |id: &str, workspace: &std::path::Path, model: Option<&ModelRef>| {
        let mut call = native(json!({
            "action": "new",
            "workspace": workspace,
            "agent": "orchestrator",
            "prompt": script(&[vec![worker.clone()]]),
        }));
        if let Some(model) = model {
            call["arguments"]["model"] = json!(format!("{}/{}", model.provider, model.model));
        }
        call["id"] = json!(id);
        call
    };
    // A third model, so the one the `new` names differs from both.
    let asked_model = ModelRef {
        provider: "xai".into(),
        model: "grok-4.5".into(),
    };
    let starts = json!([
        orchestrator("on-lead", &orchestrator_work, None),
        orchestrator("asked", &asked_work, Some(&asked_model)),
    ]);
    sandbox
        .prompt_tool_call(&client, &lead.session, &starts)
        .await;
    let orchestrators = children(&sandbox, &client, &lead.session, Children::Started, 2).await;
    let (on_lead, asked) = (
        session_in(&orchestrators, Some(&orchestrator_work)),
        session_in(&orchestrators, Some(&asked_work)),
    );
    let workers = children(&sandbox, &client, &on_lead, Children::Started, 1).await;
    let worker = session_in(&workers, None);

    let before = (
        attached_runs_on(&sandbox, &on_lead).await,
        attached_runs_on(&sandbox, &asked).await.0,
        attached_runs_on(&sandbox, &worker).await.0,
    );
    drop(client);
    let _client = restart(&sandbox).await;
    let reopened = attached_runs_on(&sandbox, &on_lead).await;

    let lead_runs_on = runs_on(&lead.options);
    assert_eq!(
        (before, reopened),
        ((lead_runs_on.clone(), asked_model, chosen), lead_runs_on),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// Read one live turn, keeping even empty chunks distinct from no chunks.
async fn lead_reply(follower: &mut Follower) -> (Vec<String>, String) {
    use rho_protocol::{SessionEvent, TurnOutcome};

    let start = follower.events.len();
    follower
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    let mut chunks = Vec::new();
    for (_, event) in &follower.events[start..] {
        match event {
            SessionEvent::AgentMessageChunk { text, .. } => chunks.push(text.clone()),
            SessionEvent::TurnEnded { outcome, .. } => match outcome {
                TurnOutcome::Answered { text, .. } => return (chunks, text.clone()),
                other => panic!("expected an answer, got {other:?}"),
            },
            _ => {}
        }
    }
    unreachable!("read through TurnEnded")
}

// Covers: a lead that resolves a blocked report by prompting its sender
// keeps only that reply private, live and on replay. A refused prompt must
// still tell the person what went wrong.
// Owner: daemon lead turn delivery.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_successful_recovery_of_a_blocked_orchestrator_is_private() {
    use super::{notified_times, report, told, worker};
    use crate::sessions::REPLY;
    use rho_protocol::SessionEvent;

    for (kind, action, prompt) in [
        ("blocked", "quiet_handoff", "Use the alternate CI job"),
        ("blocked", "quiet_handoff", ""),
        ("needs_decision", "quiet_handoff", "Wait for approval"),
        ("blocked", "prompt", "Use the alternate CI job"),
    ] {
        let sandbox = Sandbox::new();
        sandbox.set_permission_mode("bypass");
        let client = sandbox.start_daemon("tool-call").await;
        let lead = new_lead(&sandbox, &client).await.session;
        let (mut live, _) = Follower::attach(&sandbox, &lead, Vec::new(), None).await;
        let work = workspace_named(&sandbox, "worker-work");
        let retry = workspace_named(&sandbox, "retry-work");
        let steps = [
            vec![worker("worker", &work)],
            vec![report(kind)],
            vec![worker("retry", &retry)],
            vec![report("done")],
        ];
        let start = native(json!({
            "action": "new",
            "workspace": workspace_named(&sandbox, "orchestrator-work"),
            "agent": "orchestrator",
            "prompt": script(&steps),
        }));
        let mut resume = native(json!({
            "action": action, "session": "$NOTIFIED_SESSION", "prompt": prompt,
        }));
        resume["id"] = json!("resume");
        sandbox
            .prompt_tool_call(&client, &lead, &json!({"script": [[start], [resume], []]}))
            .await;
        let (chunks, initial) = lead_reply(&mut live).await;
        let orchestrator = session_in(
            &children(&sandbox, &client, &lead, Children::Started, 1).await,
            None,
        );
        assert!(initial.contains(orchestrator.as_str()));
        assert_eq!(chunks.concat(), initial);
        children(&sandbox, &client, &orchestrator, Children::Started, 1).await;
        std::fs::write(work.join("go"), "").unwrap();

        let before = live.events.len();
        let (chunks, recovery) = lead_reply(&mut live).await;
        let settled = live.events[before..]
            .iter()
            .filter_map(|(_, event)| match event {
                SessionEvent::ToolCall(call) => call.status,
                _ => None,
            })
            .next_back();
        let refused = prompt.is_empty() || kind == "needs_decision";
        assert_eq!(
            settled,
            Some(if refused {
                rho_protocol::ToolStatus::Failed
            } else {
                rho_protocol::ToolStatus::Completed
            })
        );
        if action == "prompt" {
            children(&sandbox, &client, &orchestrator, Children::Started, 2).await;
        }
        if refused || action == "prompt" {
            assert!(!recovery.is_empty());
            assert_eq!(chunks.concat(), recovery);
            continue;
        }
        assert_eq!((chunks, recovery), (Vec::new(), String::new()));
        // Only the recovery prompt can start the retry. Hold its report
        // until the lead has finished handling the blocked notice.
        children(&sandbox, &client, &orchestrator, Children::Started, 2).await;
        std::fs::write(retry.join("go"), "").unwrap();
        let (chunks, done) = lead_reply(&mut live).await;
        assert_eq!(
            (chunks.concat(), done),
            (REPLY.to_owned(), REPLY.to_owned())
        );
        let notices = notified_times(&sandbox, &client, &lead, 2).await;
        assert_eq!(
            told(&notices),
            ["blocked", "done"]
                .map(|kind| {
                    (
                        orchestrator.to_string(),
                        format!("completed, reporting {kind}"),
                    )
                })
                .to_vec()
        );
        live.leave().await;
        drop(client);
        let _client = restart(&sandbox).await;
        let (mut replay, attached) = Follower::attach(&sandbox, &lead, Vec::new(), None).await;
        for _ in 0..attached.replay_events {
            replay.read_until(|_| true).await;
        }
        let replayed: String = replay
            .events
            .iter()
            .filter_map(|(_, event)| match event {
                SessionEvent::AgentMessageChunk { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(replayed, initial + REPLY);
    }
}
