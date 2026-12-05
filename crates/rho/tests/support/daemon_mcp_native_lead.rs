//! The built-in lead flow's models: what a `lead`'s `orchestrator` and its
//! `pr-worker`s run on, driven through the native `sessions` tool by the
//! fixture's scripts.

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
