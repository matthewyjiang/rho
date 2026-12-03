//! Reports a host reads about a session between its turns.

use super::{context_window, model_scoped_config, SessionRuntime};
use crate::{
    app::{
        context_report::{mcp_tool_servers, session_context_report},
        provider_context_report::ProviderContextReport,
        session_options::{resolve_model, AuthPick},
    },
    compaction::CompactionConfig,
    config::Config,
    diagnostics::{CompactionContext, CompactionDiagnostics},
    hooks::HookSnapshot,
};

impl SessionRuntime {
    /// What fills the context window on the next request, by source. Scans
    /// the committed history, so hosts read it on demand.
    pub(crate) fn context_report(&self) -> rho_protocol::SessionContextReport {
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
    pub(crate) fn compaction_diagnostics(&self, process_config: &Config) -> CompactionDiagnostics {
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

    /// What of the conversation the session's model cannot be sent, whether
    /// a `/compact` under `process_config`'s compaction settings would
    /// summarize any of it, and whether the session may switch to the model
    /// that produced it on one of `auths`. Scans the committed history, so
    /// hosts read it on demand.
    pub(crate) fn provider_context_report(
        &self,
        process_config: &Config,
        auths: &[String],
    ) -> ProviderContextReport {
        let session = &self.built.session;
        let history = session.history();
        let config = model_scoped_config(&self.current_model(), process_config);
        let target_tokens = CompactionConfig::from(&config).target_tokens_for_context(
            self.configured_context_window(),
            rho_sdk::CompactionTrigger::Manual,
            session.estimate_context(&history),
        );
        let can_compact = crate::compaction::partition_messages_for_compaction(
            &history,
            &self.built.tools.specs(),
            target_tokens,
        )
        .is_some();
        let current = self.current_model();
        ProviderContextReport::new(
            &history,
            self.built.provider.identity(),
            can_compact,
            |source| {
                resolve_model(
                    &source.provider,
                    &source.model,
                    Some(&current),
                    AuthPick::AnyOf(auths),
                )
                // The resolver falls back to the provider's default auth,
                // which has no credentials unless `auths` lists it.
                .is_ok_and(|selection| auths.contains(&selection.auth))
            },
        )
    }

    /// The session's hooks report: its hooks files read again and checked
    /// against the hooks it runs, which stay as they are (see
    /// [`crate::hooks::read_snapshot`]).
    pub(crate) fn hooks_report(&self) -> HookSnapshot {
        let environment = &self.build.host.environment;
        crate::hooks::read_snapshot(
            self.built.hooks.as_ref(),
            self.cwd(),
            environment.project_trust(),
            crate::hooks::running_inside_hook(&environment.current()),
        )
    }

    /// Reloads the session's hooks from their files, as `/hooks` asks (see
    /// [`crate::hooks::reload_for_session`]).
    pub(crate) fn reload_hooks(&self) -> Result<(), crate::hooks::HookReloadError> {
        let environment = &self.build.host.environment;
        crate::hooks::reload_for_session(
            self.built.hooks.as_ref(),
            self.cwd(),
            environment.project_trust(),
            crate::hooks::running_inside_hook(&environment.current()),
        )
    }
}
