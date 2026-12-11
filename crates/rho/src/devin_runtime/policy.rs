//! Devin's answers to the generic ACP runtime (`devin acp --cloud`).
//!
//! A run asks for ACP v2, the only version the cloud relay takes. The
//! model is the session's `devin_version` select option, set only when a
//! person chose one: otherwise the session runs on Devin's own default.
//! A new session opens on the workspace's repository ([`super::repos`])
//! unless the run sets `repos` itself. Devin's other options (`platform`,
//! `org_id`, `persona_slug`) are left at the session's values.
//!
//! Devin serves itself every tool on its VM, so a run serves it none of
//! rho's, and fences nothing beyond its mode ([`super::fence`]).

use std::path::{Path, PathBuf};

use agent_client_protocol::v1::schema::{
    AuthMethod, AuthMethodId, Meta, RequestPermissionRequest, SessionConfigOption, SessionModeId,
};
use serde_json::Value;

use crate::{
    acp_runtime::{
        permission::PermissionDecision, AcpAgentPolicy, AcpProtocol, AcpSpawnPlan, ExtensionAnswer,
        SessionConfigChoice, SessionDefault,
    },
    cli_runtime::{status_sink::RuntimeLabel, CliExecutable},
    permission::PermissionMode,
};

use super::{
    executable, fence,
    models::{self, MODEL_CONFIG_ID},
    repos, DEVIN_LABEL,
};

/// Bound Devin run policy. `prepare` admits the run's mode, and the
/// workspace, before the session starts.
pub(crate) struct DevinAcpPolicy {
    model: Option<String>,
    permission_mode: PermissionMode,
    cwd: PathBuf,
    /// Why the workspace refuses the run, when it does (`workspace`).
    refusal: Option<String>,
    /// The workspace's repository, as `host/owner/name`, which a new
    /// session opens on; `None` outside a git repository.
    repository: Option<String>,
}

impl DevinAcpPolicy {
    pub(crate) fn new(
        model: Option<String>,
        permission_mode: PermissionMode,
        cwd: PathBuf,
    ) -> Self {
        Self {
            model,
            permission_mode,
            cwd,
            refusal: None,
            repository: None,
        }
    }

    /// This policy, opening a new session on `repository` ([`repos`]).
    pub(crate) fn with_repository(self, repository: Option<String>) -> Self {
        Self { repository, ..self }
    }

    /// This policy, failing its run's `prepare` with `refusal`, so the
    /// run settles as failed before any process starts.
    pub(crate) fn refusing(self, refusal: String) -> Self {
        Self {
            refusal: Some(refusal),
            ..self
        }
    }
}

impl AcpAgentPolicy for DevinAcpPolicy {
    fn label(&self) -> RuntimeLabel {
        DEVIN_LABEL
    }

    fn resolve_executable(
        &self,
        environment: &crate::session_environment::Ambient,
    ) -> Result<CliExecutable, String> {
        executable::resolve(environment).map_err(|error| error.to_string())
    }

    fn spawn_plan(&self) -> Result<AcpSpawnPlan, String> {
        Ok(AcpSpawnPlan {
            argv: executable::SERVER_ARGS.iter().map(Into::into).collect(),
            cwd: self.cwd.clone(),
            env: Vec::new(),
        })
    }

    /// Binding refuses other modes first; checking again keeps a run that
    /// skipped binding closed, and fails through the terminal artifact.
    fn prepare(&mut self, _run_dir: &Path) -> Result<(), String> {
        fence::admit(self.permission_mode).map_err(|error| error.to_string())?;
        match self.refusal.take() {
            Some(refusal) => Err(refusal),
            None => Ok(()),
        }
    }

    fn log_path(&self, output_file: &Path) -> PathBuf {
        output_file.with_file_name(crate::subagent::LOG_FILE_NAME)
    }

    fn protocol(&self) -> AcpProtocol {
        AcpProtocol::V2
    }

    /// Asked on v1 only, which the relay never speaks: it signs in with
    /// the CLI's own login (`devin auth login`).
    fn auth_method(&self, _advertised: &[AuthMethod]) -> Option<AuthMethodId> {
        None
    }

    /// A cloud session advertises no modes.
    fn session_mode(&self) -> Option<SessionModeId> {
        None
    }

    fn session_config(&self) -> Vec<SessionConfigChoice> {
        self.model
            .iter()
            .map(|model| SessionConfigChoice {
                id: MODEL_CONFIG_ID.into(),
                value: model.clone().into(),
            })
            .collect()
    }

    /// The workspace's repository, as Devin's `repos` names it.
    fn session_defaults(&self) -> Vec<SessionDefault> {
        self.repository
            .clone()
            .map(|repository| SessionDefault {
                id: repos::CONFIG_ID.into(),
                pick: Box::new(move |options| repos::pick(&repository, options)),
            })
            .into_iter()
            .collect()
    }

    /// Devin pages `repos` 100 values at a time ([`repos::next_page`]).
    fn next_page(&self, option: &SessionConfigOption) -> Option<Meta> {
        repos::next_page(option)
    }

    /// Keeps the options Devin offered, its models among them, for
    /// `rho/runtime/list`.
    fn config_seen(&self, options: &[SessionConfigOption]) {
        models::CACHE.record(options);
    }

    /// Devin asks no permission (Devin CLI 3000.16.16); one that arrives
    /// anyway is refused, as nothing fences it.
    fn decide_permission(&self, _request: &RequestPermissionRequest) -> PermissionDecision {
        PermissionDecision::Reject
    }

    fn answer_extension(&self, _method: &str, _params: &Value) -> Option<ExtensionAnswer> {
        None
    }

    /// `session/cancel` ends Devin's turn, not the commands it started on
    /// the VM: a `sleep 600` was still running 76 s after the cancel
    /// (Devin CLI 3000.16.16).
    fn after_cancel(&self) -> Option<&'static str> {
        Some(CANCEL_CLEANUP_PROMPT)
    }

    /// Devin's question tool sends the question as a message marked
    /// `cognition.ai/userQuestion`, then `idle`, then the question's
    /// `elicitation/create`, all in the same second; the answer starts a
    /// turn (Devin CLI 3000.16.16).
    fn asks_after_turn(&self, meta: &Meta) -> bool {
        meta.get(USER_QUESTION_META) == Some(&Value::Bool(true))
    }
}

/// The turn a run sends after cancelling one ([`AcpAgentPolicy::after_cancel`]).
const CANCEL_CLEANUP_PROMPT: &str = "Rho cancelled your last turn. Stop every command and process that turn started, and start nothing new.";

/// The `_meta` key that marks a message as Devin's question to the person.
const USER_QUESTION_META: &str = "cognition.ai/userQuestion";

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
