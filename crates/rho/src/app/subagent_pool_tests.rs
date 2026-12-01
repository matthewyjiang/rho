use pretty_assertions::assert_eq;
use rho_protocol::{ModelRef, PermissionMode as WireMode};
use tokio::sync::mpsc;

use super::{ChildEvent, ExternalRunFeed};
use crate::{
    agent::AgentRuntime,
    cli_runtime::status_sink::RunObserver,
    permission::PermissionMode,
    run_artifacts::{AttachmentEvent, RunArtifactIdentity},
};

// Covers: an external run's feed opens its session once, before the
// session's first event, as the agent with the model and mode it was bound
// with; an agent that pins no model shows its runtime's default.
#[test]
fn an_external_runs_session_opens_once_with_its_binding() {
    let told = |model: Option<&str>| {
        let identity = RunArtifactIdentity {
            agent_id: "worker".into(),
            agent_fingerprint: "fingerprint".into(),
            provider: "antigravity".into(),
            model: model.map(str::to_owned),
            runtime: AgentRuntime::Antigravity,
            reasoning: None,
        };
        let (events, mut told) = mpsc::unbounded_channel();
        let mut feed = ExternalRunFeed::of(Some(events), &identity, PermissionMode::AllowEdits)
            .expect("a followed run has a feed");
        feed.recorded(&AttachmentEvent::Prompt("Go.".into()));
        feed.recorded(&AttachmentEvent::Notice("acp: note".into()));
        std::iter::from_fn(|| told.try_recv().ok())
            .map(|event| match event {
                ChildEvent::Opened { options, agent } => Some((
                    agent,
                    options.model.current,
                    options.permission_mode.current,
                )),
                ChildEvent::Session(_) => None,
            })
            .collect::<Vec<_>>()
    };
    let opened = |model: &str| {
        Some((
            "worker".to_owned(),
            ModelRef {
                provider: "antigravity".into(),
                model: model.into(),
            },
            WireMode::AllowEdits,
        ))
    };

    assert_eq!(
        [told(Some("gemini-3.8-flash")), told(None)],
        [
            vec![opened("gemini-3.8-flash"), None, None],
            vec![opened("default"), None, None],
        ]
    );
}
