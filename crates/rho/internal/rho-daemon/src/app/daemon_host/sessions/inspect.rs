//! Reads a report about a loaded session between its turns
//! (`rho/session/report`). A report changes nothing about the session it reads.

use std::sync::Arc;

use rho_protocol::{
    ErrorCode, RpcError, SessionCapability, SessionId, SessionReport, SessionReportData,
    SessionReportParams, SessionReportResponse,
};

use super::{LoadedSession, Sessions};
use crate::app::daemon_host::jobs::SessionJob;
use rho_sessions::app::compaction_report::session_compaction_report;

impl Sessions {
    pub(in crate::app::daemon_host) async fn report(
        &self,
        params: SessionReportParams,
    ) -> Result<SessionReportResponse, RpcError> {
        let session = self
            .between_turns(&params.session, SessionCapability::ContextReports)
            .await?;
        let runtime = session.engine.lock().await;
        // `None` once the daemon's stop or the idle unload took it.
        let runtime = runtime
            .as_ref()
            .ok_or_else(not_loaded)?
            .rho_for(SessionCapability::ContextReports)?;
        let report = match params.report {
            SessionReport::Context => SessionReportData::Context(runtime.context_report()),
            SessionReport::Compaction => {
                let diagnostics = runtime.compaction_diagnostics(&session.config());
                SessionReportData::Compaction(Box::new(session_compaction_report(&diagnostics)))
            }
            SessionReport::Hooks => {
                SessionReportData::Hooks(runtime.hooks_report().session_report())
            }
            _ => {
                return Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    "this daemon does not know the report",
                ))
            }
        };
        Ok(SessionReportResponse::new(report))
    }

    /// The loaded session `session_id` names, for a request that reads or
    /// changes it between its turns and needs `capability`: refused, typed,
    /// when what runs the session cannot do it, then while a turn or
    /// another job holds it. Its runtime is `None` once the daemon's stop or
    /// the idle unload took it.
    pub(super) async fn between_turns(
        &self,
        session_id: &SessionId,
        capability: SessionCapability,
    ) -> Result<Arc<LoadedSession>, RpcError> {
        self.refuse_when_stopping()?;
        let session = self
            .loaded_session(session_id)
            .await?
            .ok_or_else(not_loaded)?;
        session.require(capability)?;
        // A turn changes what these requests read or change, and the client
        // asked now: refused, not queued behind the turn. A change or an
        // options refresh holds the runtime only briefly, so those are
        // waited for.
        match self.jobs.session_job(&session.id) {
            SessionJob::Busy(job) if job == session.job => {
                return Err(RpcError::new(
                    ErrorCode::SessionBusy,
                    "the session is in a turn; ask again once it ends",
                ));
            }
            // Another job writes it, as a subagent run writes its own
            // session: not a turn of this one, but as busy.
            SessionJob::Busy(job) => {
                return Err(RpcError::new(
                    ErrorCode::SessionBusy,
                    format!(
                        "job {job} is writing session {}; ask again once it ends",
                        session.id
                    ),
                ));
            }
            SessionJob::New | SessionJob::Last(_) => {}
        }
        Ok(session)
    }
}

pub(super) fn not_loaded() -> RpcError {
    RpcError::new(
        ErrorCode::SessionNotLoaded,
        "the daemon has not loaded the session; attach to it first",
    )
}

#[cfg(test)]
#[path = "inspect_tests.rs"]
mod tests;
