//! The session file of a run on an external agent runtime that a host
//! follows ([`crate::session::SessionEngine::Acp`]): created when the run
//! starts, so the session is listed and its parent's delete takes it, and
//! given the run's prompt and reply when the run ends.

use rho_sdk::model::ModelIdentity;

use super::ExternalRun;
use crate::{
    app::session_events::runtime_model,
    permission::PermissionMode,
    run_artifacts::RunArtifactIdentity,
    session::{Session, SessionEngine},
};

/// A run's session file, open until the run ends.
pub(super) struct ExternalRunFile {
    session: Session,
    prompt: String,
    model: ModelIdentity,
}

impl ExternalRunFile {
    /// Creates the file of `run`'s session, for a run of the agent bound as
    /// `identity` in permission mode `mode`.
    pub(super) fn create(
        run: &ExternalRun,
        identity: &RunArtifactIdentity,
        mode: PermissionMode,
    ) -> anyhow::Result<Self> {
        let engine = SessionEngine::Acp {
            run: run.run.clone(),
            permission_mode: mode.into(),
        };
        let session = Session::create_on_engine(
            &run.cwd,
            run.session.as_str(),
            (&identity.agent_id, &identity.agent_fingerprint),
            run.provenance.clone(),
            &engine,
        )?;
        let model = ModelIdentity::new(
            identity.provider.clone(),
            identity.runtime.as_str(),
            runtime_model(identity.model.as_deref()),
        );
        Ok(Self {
            session,
            prompt: run.prompt.clone(),
            model,
        })
    }

    /// Saves the run's prompt and `reply`, if it gave one, as the session's
    /// one turn, and closes the file. Logged when it could not: the file
    /// keeps its header, and the session still replays from the journal.
    pub(super) fn finish(self, reply: Option<&str>) {
        if let Err(error) = self
            .session
            .save_engine_turn(&self.prompt, reply, self.model)
        {
            tracing::warn!(
                session = self.session.id(),
                error = format!("{error:#}"),
                "could not save an external run's prompt and reply to its session file"
            );
        }
    }
}
