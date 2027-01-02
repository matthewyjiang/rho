//! Reports a host reads about a session between its turns.

use super::{context_window, model_scoped_config, SessionRuntime};
use crate::{
    app::{
        context_report::{mcp_tool_servers, session_context_report},
        provider_context_report::ProviderContextReport,
    },
    compaction::CompactionConfig,
    config::Config,
    diagnostics::{CompactionContext, CompactionDiagnostics},
    hooks::HookSnapshot,
};

impl SessionRuntime {
    /// What fills the context window on the next request, by source. Scans
    /// the committed history, so hosts read it on demand.
    pub fn context_report(&self) -> rho_protocol::SessionContextReport {
        let breakdown = self.built.session.context_breakdown();
        session_context_report(
            &breakdown,
            &self.built.diagnostics.prompt_sources(),
            &mcp_tool_servers(self.tools().mcp_report()),
            context_window(self.configured_context_window(), breakdown.estimate()),
        )
    }

    /// The session's compaction settings against its context, and what its
    /// compactions did, under `process_config`'s compaction settings.
    pub fn compaction_diagnostics(&self, process_config: &Config) -> CompactionDiagnostics {
        let session = &self.built.session;
        let config = model_scoped_config(&self.current_model(), process_config);
        CompactionDiagnostics {
            completed: session.compaction_state(),
            current: CompactionContext::new(
                session.context_estimate(),
                self.configured_context_window(),
                &CompactionConfig::from(&config),
            ),
            last_provider_check: session.last_compaction_decision().map(Into::into),
            last_compaction: self.built.diagnostics.last_compaction(),
        }
    }

    /// What of the conversation the session's model cannot be sent:
    /// nothing, since a turn hands off what it cannot read first (see
    /// `handoff.rs`).
    pub fn provider_context_report(&self) -> ProviderContextReport {
        ProviderContextReport::nothing_omitted(self.built.provider.identity())
    }

    /// The session's hooks report: its hooks files read again and checked
    /// against the hooks it runs, which stay as they are (see
    /// [`crate::hooks::read_snapshot`]).
    pub fn hooks_report(&self) -> HookSnapshot {
        let environment = &self.build.host.environment;
        crate::hooks::read_snapshot(self.built.hooks.as_ref(), self.cwd(), environment)
    }

    /// The session's hooks, for what is saved of them while it is open.
    pub fn open_hooks(&self) -> crate::hooks::OpenHooks {
        let takes = match self.build.host.channel() {
            Some(_) => crate::hooks::HookTakes::Blocking,
            None => crate::hooks::HookTakes::All,
        };
        let environment = &self.build.host.environment;
        crate::hooks::OpenHooks::new(self.built.hooks.as_ref(), takes, self.cwd(), environment)
    }

    /// Reloads the session's hooks from their files, as `/hooks` asks (see
    /// [`crate::hooks::reload_for_session`]).
    pub fn reload_hooks(&self) -> Result<(), crate::hooks::HookReloadError> {
        let environment = &self.build.host.environment;
        crate::hooks::reload_for_session(self.built.hooks.as_ref(), self.cwd(), environment)
    }
}
