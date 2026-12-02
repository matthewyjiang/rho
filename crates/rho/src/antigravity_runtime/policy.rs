//! Antigravity's answers to the generic ACP runtime (`agy acp`).
//!
//! The fence is per run (see `fence`): the run's agy agent with the kept
//! tools, the agy session mode, and one-shot permission answers. The model is
//! a session config option, not argv.

use std::path::{Path, PathBuf};

use agent_client_protocol::v1::schema::{
    AuthMethod, AuthMethodId, RequestPermissionRequest, SessionConfigOption, SessionModeId,
};
use serde_json::{json, Value};

use crate::{
    acp_runtime::{
        permission::PermissionDecision, AcpAgentPolicy, AcpSpawnPlan, ExtensionAnswer,
        SessionConfigChoice,
    },
    agent::{AntigravityTool, PromptPolicy},
    cli_runtime::{status_sink::RuntimeLabel, CliExecutable},
    permission::PermissionMode,
};

use super::{
    agent_file, executable,
    fence::AntigravityFence,
    models::{self, MODEL_CONFIG_ID},
    ANTIGRAVITY_LABEL,
};

/// Bound Antigravity run policy. `prepare` must run before the session
/// starts: it gates the mode, fixes the fence, and writes the run's agent.
pub(crate) struct AntigravityAcpPolicy {
    model: Option<String>,
    tools: Vec<AntigravityTool>,
    permission_mode: PermissionMode,
    cwd: PathBuf,
    /// Travels as `_meta.antigravity.systemPrompt.append`, which agy adds
    /// to its own system prompt on `session/new` and again on each
    /// `session/resume`, so a resumed session takes the current text.
    /// Recorded against agy 1.5.16 (ACP server 1.5.21).
    system_prompt: PromptPolicy,
    /// Set by `prepare`; permission requests before it fail closed.
    prepared: Option<Prepared>,
}

struct Prepared {
    fence: AntigravityFence,
    agent: agent_file::RunAgent,
}

impl AntigravityAcpPolicy {
    pub(crate) fn new(
        model: Option<String>,
        tools: Vec<AntigravityTool>,
        permission_mode: PermissionMode,
        cwd: PathBuf,
        system_prompt: PromptPolicy,
    ) -> Self {
        Self {
            model,
            tools,
            permission_mode,
            cwd,
            system_prompt,
            prepared: None,
        }
    }
}

impl AcpAgentPolicy for AntigravityAcpPolicy {
    fn label(&self) -> RuntimeLabel {
        ANTIGRAVITY_LABEL
    }

    fn resolve_executable(
        &self,
        environment: &crate::session_environment::Ambient,
    ) -> Result<CliExecutable, String> {
        executable::resolve(environment).map_err(|error| error.to_string())
    }

    fn spawn_plan(&self) -> Result<AcpSpawnPlan, String> {
        let prepared = self
            .prepared
            .as_ref()
            .ok_or("antigravity: run was not prepared")?;
        Ok(AcpSpawnPlan {
            argv: executable::server_args(&prepared.agent),
            cwd: self.cwd.clone(),
            env: Vec::new(),
        })
    }

    fn prepare(&mut self, run_dir: &Path) -> Result<(), String> {
        if let PromptPolicy::Replace(_) = self.system_prompt {
            return Err(
                "antigravity: `prompt: replace` is unsupported: agy only appends to its system prompt"
                    .into(),
            );
        }
        // Binding refuses these first; checking again keeps a run that skipped
        // binding closed, and fails through the terminal artifact.
        let fence = AntigravityFence::new(self.permission_mode, &self.tools)
            .map_err(|error| error.to_string())?;
        let agent = agent_file::write(run_dir, fence.tools()).map_err(|error| {
            format!("antigravity: could not write the run's agy agent: {error}")
        })?;
        self.prepared = Some(Prepared { fence, agent });
        Ok(())
    }

    fn log_path(&self, output_file: &Path) -> PathBuf {
        output_file.with_file_name(crate::subagent::LOG_FILE_NAME)
    }

    /// Never authenticate in a run: sign-in is interactive and belongs to
    /// `/login antigravity`. A signed-out agy fails `session/new` with
    /// "Authentication required".
    fn auth_method(&self, _advertised: &[AuthMethod]) -> Option<AuthMethodId> {
        None
    }

    fn session_meta(&self) -> Option<agent_client_protocol::v1::schema::Meta> {
        match &self.system_prompt {
            PromptPolicy::Extend(text) if !text.trim().is_empty() => {
                json!({"antigravity": {"systemPrompt": {"append": text}}})
                    .as_object()
                    .cloned()
            }
            PromptPolicy::Extend(_) | PromptPolicy::Replace(_) => None,
        }
    }

    fn session_mode(&self) -> Option<SessionModeId> {
        self.prepared
            .as_ref()
            .map(|prepared| SessionModeId::new(prepared.fence.session_mode()))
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

    /// Keeps the models agy offered, for `rho/runtime/list`.
    fn config_seen(&self, options: &[SessionConfigOption]) {
        models::record(options);
    }

    fn decide_permission(&self, request: &RequestPermissionRequest) -> PermissionDecision {
        self.prepared
            .as_ref()
            .map_or(PermissionDecision::Reject, |prepared| {
                prepared.fence.decide(request)
            })
    }

    /// agy 1.5.0 sends no extension requests that Rho can answer.
    fn answer_extension(&self, _method: &str, _params: &Value) -> Option<ExtensionAnswer> {
        None
    }
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
