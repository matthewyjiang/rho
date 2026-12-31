//! Runtime-contract test inputs: no user auth/config or process environment.

use super::{
    permission::PermissionDecision,
    policy::{AcpAgentPolicy, AcpProtocol, AcpSpawnPlan, ExtensionAnswer, SessionConfigChoice},
    steering::Dialect,
    AcpSessionRequest,
};
use crate::{
    agent_runtime::AgentRuntime,
    cli_runtime::{
        parent_messages::ParentMessageInbox, status_sink::RuntimeLabel, CliExecutable,
        CliSessionOverrides,
    },
    run_artifacts::{AttachmentEvent, RunArtifactIdentity},
    runtime_sign_in::SignIn,
    subagent::{self, RunStatus},
};
use agent_client_protocol::v1::schema::{
    AuthMethod, AuthMethodId, Meta, RequestPermissionRequest, SessionModeId,
};
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};

// Failure bound only: four possible handshake steps, each with the production
// ten-second budget. Synchronization always uses observed requests/signals.
pub(super) const TEST_BUDGET: Duration = super::handshake::HANDSHAKE_STEP_BUDGET.saturating_mul(4);

pub(super) struct TestPolicy {
    pub(super) cwd: PathBuf,
    pub(super) decision: PermissionDecision,
    pub(super) mode: Option<String>,
    /// The mode an approved plan moves the agent to; `None` for a policy
    /// that never leaves plan mode.
    pub(super) plan_exit_to: Option<String>,
    pub(super) auth: Option<String>,
    pub(super) config: Vec<SessionConfigChoice>,
    /// [`AcpAgentPolicy::load_meta`].
    pub(super) load_meta: Option<Meta>,
    /// [`AcpAgentPolicy::step_budget`].
    pub(super) step_budget: Duration,
    pub(super) argv: Vec<OsString>,
    pub(super) env: Vec<(OsString, OsString)>,
    pub(super) protocol: AcpProtocol,
    /// [`AcpAgentPolicy::after_cancel`].
    pub(super) after_cancel: Option<&'static str>,
    /// The `_meta` key whose `true` marks a message as a question asked
    /// after the turn ([`AcpAgentPolicy::asks_after_turn`]).
    pub(super) question_meta: Option<&'static str>,
    /// [`AcpAgentPolicy::sign_in`].
    pub(super) sign_in: Option<SignIn>,
    /// Why the policy lets no session be used, opened or reopened
    /// ([`AcpAgentPolicy::opened`], [`AcpAgentPolicy::may_reopen`]).
    pub(super) refuses: Option<&'static str>,
    /// [`AcpAgentPolicy::steering`].
    pub(super) steering: Dialect,
}

impl TestPolicy {
    pub(super) fn new(cwd: &Path) -> Self {
        Self {
            cwd: cwd.into(),
            decision: PermissionDecision::AllowOnce,
            mode: None,
            plan_exit_to: None,
            auth: None,
            config: vec![],
            load_meta: None,
            step_budget: super::handshake::HANDSHAKE_STEP_BUDGET,
            argv: vec![],
            env: vec![],
            protocol: AcpProtocol::V1,
            after_cancel: None,
            question_meta: None,
            sign_in: None,
            refuses: None,
            steering: Dialect::Answered,
        }
    }
}

impl AcpAgentPolicy for TestPolicy {
    fn steering(&self) -> Dialect {
        self.steering
    }
    fn sign_in(&self) -> Option<SignIn> {
        self.sign_in
    }
    fn label(&self) -> RuntimeLabel {
        RuntimeLabel {
            starting_activity: "starting fake",
            program: "fake-acp",
            resume_command: None,
            session_label: "acp session",
            cost_label: "acp cost",
        }
    }
    fn resolve_executable(
        &self,
        _environment: &crate::ambient::Ambient,
    ) -> Result<CliExecutable, String> {
        Err("test must inject executable".into())
    }
    fn spawn_plan(&self) -> Result<AcpSpawnPlan, String> {
        Ok(AcpSpawnPlan {
            argv: self.argv.clone(),
            cwd: self.cwd.clone(),
            env: self.env.clone(),
        })
    }
    fn prepare(&mut self, _run_dir: &Path) -> Result<(), String> {
        Ok(())
    }
    fn log_path(&self, output: &Path) -> PathBuf {
        output.with_file_name("fake.stderr.log")
    }
    fn protocol(&self) -> AcpProtocol {
        self.protocol
    }
    fn auth_method(&self, _advertised: &[AuthMethod]) -> Option<AuthMethodId> {
        self.auth.clone().map(AuthMethodId::new)
    }
    fn session_mode(&self) -> Option<SessionModeId> {
        self.mode.clone().map(SessionModeId::new)
    }
    fn session_config(&self) -> Vec<SessionConfigChoice> {
        self.config.clone()
    }
    fn step_budget(&self) -> Duration {
        self.step_budget
    }
    fn load_meta(&self, _nested: super::NestedAgents) -> Option<Meta> {
        self.load_meta.clone()
    }
    fn opened(&self, _session: &str, _agent_version: Option<&str>) -> Result<(), String> {
        self.refuses.map_or(Ok(()), |why| Err(why.into()))
    }
    fn may_reopen(&self, _session: &str) -> Result<(), String> {
        self.refuses.map_or(Ok(()), |why| Err(why.into()))
    }
    fn decide_permission(&self, _request: &RequestPermissionRequest) -> PermissionDecision {
        self.decision
    }
    /// The fake names the tool a call is of in its `_meta.tool`, or, as
    /// agy does, in its name (`mcp_rho_<tool>`).
    fn agent_tool<'a>(&self, call: super::AgentToolCallRef<'a>) -> Option<&'a str> {
        match call.meta.and_then(|meta| meta.get("tool")) {
            Some(tool) => tool.as_str(),
            None => crate::antigravity_runtime::policy::MCP_TOOL_NAMING.tool_of(call.name?),
        }
    }
    fn leave_plan(&mut self, _to: crate::permission::PermissionMode) -> bool {
        match self.plan_exit_to.take() {
            Some(mode) => {
                self.mode = Some(mode);
                true
            }
            None => false,
        }
    }
    fn answer_extension(&self, method: &str, _params: &Value) -> Option<ExtensionAnswer> {
        (method == "fake/ask").then(|| ExtensionAnswer {
            reply: json!({"answer":"continue"}),
            events: vec![],
        })
    }
    fn after_cancel(&self) -> Option<&'static str> {
        self.after_cancel
    }
    fn asks_after_turn(&self, meta: &Meta) -> bool {
        self.question_meta
            .is_some_and(|key| meta.get(key) == Some(&Value::Bool(true)))
    }
}

pub(super) fn request(dir: &Path, inbox: Option<ParentMessageInbox>) -> AcpSessionRequest {
    AcpSessionRequest {
        identity: RunArtifactIdentity {
            agent_id: "test".into(),
            agent_fingerprint: "test-fingerprint".into(),
            provider: "fake-acp".into(),
            model: None,
            runtime: AgentRuntime::Antigravity,
            reasoning: None,
        },
        prompt: "task".into(),
        output_file: dir.join("result.json"),
        cwd: dir.into(),
        cancellation: rho_tools::cancellation::RunCancellation::new(),
        status_tx: None,
        started_status: None,
        parent_messages: inbox,
        overrides: CliSessionOverrides::default(),
        environment: crate::ambient::Ambient::ThisProcess,
    }
}

pub(super) fn watch_writer(
    request: &mut AcpSessionRequest,
) -> tokio::sync::watch::Receiver<RunStatus> {
    let (tx, rx) = tokio::sync::watch::channel(request.identity.starting_status());
    request.status_tx = Some(tx);
    rx
}

pub(super) fn read_artifacts(dir: &Path) -> (RunStatus, Vec<AttachmentEvent>) {
    let status =
        serde_json::from_str(&std::fs::read_to_string(dir.join("result.json")).unwrap()).unwrap();
    let events = std::fs::read_to_string(dir.join(subagent::ATTACHMENT_FILE_NAME))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    (status, events)
}

pub(super) fn terminal_events(events: &[AttachmentEvent]) -> Vec<AttachmentEvent> {
    events
        .iter()
        .filter(|event| {
            matches!(
                event,
                AttachmentEvent::Completed
                    | AttachmentEvent::Failed(_)
                    | AttachmentEvent::Cancelled
            )
        })
        .cloned()
        .collect()
}
