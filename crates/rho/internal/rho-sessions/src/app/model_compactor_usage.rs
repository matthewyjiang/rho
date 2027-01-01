//! Whose usage a compaction's requests are recorded as.

use std::path::Path;

use rho_sdk::{model::ModelIdentity, CompactionRequest, SessionId};

use super::{ModelCompactor, ProviderRequestUsageContext, RecordIdentity};

impl ModelCompactor {
    /// For session `id` in `workspace`, which no runtime runs, so its requests
    /// come without what names it.
    pub(crate) fn for_session(self, id: SessionId, workspace: &Path) -> Self {
        Self {
            session: Some((id, workspace.to_path_buf())),
            ..self
        }
    }

    /// Usage attribution for compaction requests sent by `identity`.
    pub(super) fn usage_context(
        &self,
        request: &CompactionRequest,
        identity: ModelIdentity,
    ) -> ProviderRequestUsageContext {
        let mut context = ProviderRequestUsageContext::for_purpose(identity, "compaction");
        if let Some((session, workspace)) = &self.session {
            context = context
                .with_session_id(session.clone())
                .with_workspace_path(workspace.clone());
        }
        if let Some(session_id) = request.session_id() {
            context = context.with_session_id(session_id.clone());
        }
        if let Some(parent_session_id) = request.parent_session_id() {
            context = context.with_parent_session_id(parent_session_id.clone());
        }
        if let Some(run_id) = request.run_id() {
            context = context.with_run_id(run_id.clone());
        }
        if let Some(step_index) = request.step_index() {
            context = context.with_step_index(step_index);
        }
        if let Some(workspace_path) = request.workspace_path() {
            context = context.with_workspace_path(workspace_path.to_path_buf());
        }
        context
    }

    /// Ledger identity for the record of `request`.
    pub(super) fn record_identity(
        &self,
        request: &CompactionRequest,
        occurred_at_ms: i64,
    ) -> RecordIdentity {
        let (session, workspace) = self
            .session
            .as_ref()
            .map(|(session, workspace)| (session.to_string(), workspace.as_path()))
            .unzip();
        RecordIdentity {
            event_id: uuid::Uuid::new_v4().to_string(),
            occurred_at_ms,
            session_id: request.session_id().map(ToString::to_string).or(session),
            parent_session_id: request.parent_session_id().map(ToString::to_string),
            run_id: request.run_id().map(ToString::to_string),
            workspace_path: request
                .workspace_path()
                .or(workspace)
                .map(|path| path.to_string_lossy().into_owned()),
        }
    }
}
