//! The session file of a run on an external agent runtime that a host
//! follows ([`crate::session::SessionEngine::Acp`]): created when the run
//! starts, so the session is listed and its parent's delete takes it, and
//! given the run's prompt and reply when the run ends.

use std::path::PathBuf;

use rho_sdk::{model::ModelIdentity, SessionId};

use crate::{
    agent::AgentRuntime,
    permission::PermissionMode,
    run_artifacts::RunArtifactIdentity,
    session::{AcpRuntime, Session, SessionEngine, SessionProvenance},
};

/// Where a followed run on an external agent runtime records its session.
pub(crate) struct ExternalRunRecord {
    /// The session the run is followed under.
    pub(crate) session: SessionId,
    /// The workspace the run works in.
    pub(crate) cwd: PathBuf,
    pub(crate) provenance: SessionProvenance,
    /// The run's id, which names its artifacts and attach journal.
    pub(crate) run: String,
}

/// A run's session file, open until the run ends.
pub(super) struct ExternalRunFile {
    session: Session,
    model: ModelIdentity,
}

impl ExternalRunFile {
    /// Creates the file of `record`'s session, for a run of the agent bound
    /// as `identity` in permission mode `mode`. `None`, logged, when it
    /// could not: the run goes on, and its session is only followed live.
    pub(super) fn create(
        record: &ExternalRunRecord,
        identity: &RunArtifactIdentity,
        mode: PermissionMode,
    ) -> Option<Self> {
        let runtime = match identity.runtime {
            AgentRuntime::ClaudeCli => AcpRuntime::ClaudeCli,
            AgentRuntime::Antigravity => AcpRuntime::Antigravity,
            // A Rho child writes its own session.
            AgentRuntime::Rho => return None,
        };
        let engine = SessionEngine::Acp {
            runtime,
            run: record.run.clone(),
            permission_mode: mode.into(),
        };
        let created = Session::create_on_engine(
            &record.cwd,
            record.session.as_str(),
            (&identity.agent_id, &identity.agent_fingerprint),
            record.provenance.clone(),
            &engine,
        );
        let session = created
            .inspect_err(|error| {
                tracing::warn!(
                    session = %record.session,
                    run = %record.run,
                    error = format!("{error:#}"),
                    "could not create an external run's session file; it is followed live only"
                );
            })
            .ok()?;
        let model = ModelIdentity::new(
            identity.provider.clone(),
            identity.runtime.as_str(),
            identity
                .model
                .clone()
                .unwrap_or_else(|| crate::app::session_events::RUNTIME_DEFAULT_MODEL.to_owned()),
        );
        Some(Self { session, model })
    }

    /// Saves the run's `prompt` and `reply` as the session's one turn, and
    /// closes the file.
    pub(super) fn finish(self, prompt: &str, reply: Option<&str>) {
        if let Err(error) = self.session.save_engine_turn(prompt, reply, self.model) {
            tracing::warn!(
                session = self.session.id(),
                error = format!("{error:#}"),
                "could not save an external run's prompt and reply to its session file"
            );
        }
    }
}
