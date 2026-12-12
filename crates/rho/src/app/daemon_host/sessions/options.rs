//! A daemon session's options on the wire: its settings and their choices,
//! and the commands its prompts run, which the ACP adapter (#1670) and the
//! TUI client (#1667) render. [`crate::app::session_options`] builds them
//! with the daemon's commands; this keeps each session's feed current.

use std::sync::Arc;

use rho_protocol as wire;

use super::engine::Engine;
use super::{LoadedSession, Sessions};
use crate::app::daemon_host::jobs::JobAgent;
pub(super) use crate::app::session_options::available_auths;
use crate::{
    app::{
        session_options::{self, CommandMenu},
        session_runtime::{
            SessionRuntime, StartedMode, StartedModel, StartedSessionDefaults, StartedSessions,
        },
    },
    config::Config,
};

impl LoadedSession {
    /// Rebuilds the session's options from `runtime` and `auths` (see
    /// [`available_auths`]), tells attached clients when they, the agent
    /// the session runs as, or what the sessions it starts open with
    /// changed, and returns the options. Call after
    /// anything that may change them: a configure, a plan approval's mode
    /// switch, a credential write, an `/agent:` rebind, or a turn, which may
    /// leave new skills, prompts, or MCP prompts behind.
    pub(super) fn refresh_options(
        &self,
        runtime: &SessionRuntime,
        auths: &[String],
    ) -> wire::SessionOptions {
        *self
            .mcp
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            crate::app::session_mcp::SessionMcp::of(runtime);
        self.background.refresh(runtime);
        // Before the options, so a client knows whose they are; the job's
        // record keeps it for a list that names the agent once the session
        // unloads.
        self.feed.update_agent(runtime.agent_id().as_str());
        self.jobs.set_agent(
            &self.job,
            JobAgent {
                id: runtime.agent_id().as_str().to_owned(),
                engine: rho_protocol::AgentRuntime::Rho,
            },
        );
        self.feed
            .update_started_session_defaults(started_session_defaults(
                runtime.started_session_defaults(),
            ));
        let config = self.config();
        // Listed under the lock, so a refresh listed before this does not
        // replace it (see `commands_refresh`).
        let mut listing = self
            .command_menu
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let menu = super::opening::command_menu(runtime, &config);
        let options = daemon_options(runtime, &config, auths, &menu);
        if let Some(listing) = listing.as_mut() {
            listing.relisted(menu);
        }
        self.feed.update_options(options);
        self.feed
            .update_persistent_reasoning(runtime.persistent_reasoning());
        drop(listing);
        self.feed.options()
    }
}

impl Sessions {
    /// Follows a credential write or a refreshed model list, which may
    /// change the models clients may pick: each `rho/model/list`
    /// subscriber builds its list again (see [`Self::model_changes`]), and
    /// every loaded session refreshes its options, first moving one that
    /// follows a config whose auth nothing chose to the auth it would start
    /// on now ([`SessionRuntime::follow_credentials`]), so a sign-in or
    /// sign-out while it waits for its first prompt, as rho-ui's draft
    /// does, changes the auth it asks to sign in to. Each refresh waits in
    /// its own task for the session's runtime, so a session in a turn or a
    /// configure refreshes once it lets the runtime go, even when its own
    /// refresh there read the auths before the write. The runtime's lock
    /// is fair, so refreshes for later writes queue after this one's.
    pub(in crate::app::daemon_host) async fn models_changed(&self) {
        self.model_lists.send_replace(());
        let sessions: Vec<Arc<LoadedSession>> = self.loaded().values().cloned().collect();
        for session in sessions {
            tokio::spawn(async move {
                // `None` once the daemon's stop or the idle unload took it,
                // and for an agent's session, whose agent signs in itself.
                if let Some(runtime) = session
                    .engine
                    .lock()
                    .await
                    .as_mut()
                    .and_then(Engine::as_rho_mut)
                {
                    // Each session's own: their clients' credentials differ.
                    let auths = available_auths(runtime.credentials()).await;
                    if let Err(error) = runtime.follow_credentials(&session.config(), &auths).await
                    {
                        tracing::warn!(
                            %error,
                            "could not move the session to the auth with credentials"
                        );
                    }
                    session.refresh_options(runtime, &auths);
                }
            });
        }
    }

    /// What [`Self::models_changed`] signals, for a `rho/model/list`
    /// subscriber to build its list again on.
    pub(in crate::app::daemon_host) fn model_changes(&self) -> tokio::sync::watch::Receiver<()> {
        self.model_lists.subscribe()
    }
}

/// `runtime`'s options now, with the choices `process_config` and `auths`
/// give it, its commands listed from `menu`.
pub(super) fn daemon_options(
    runtime: &SessionRuntime,
    process_config: &Config,
    auths: &[String],
    menu: &CommandMenu,
) -> wire::SessionOptions {
    session_options::listing(runtime, process_config, auths, menu.list(process_config))
}

/// `started`, what the sessions a session starts open with, on the wire.
/// A mode this rho does not know is `Unknown`, and so is a saved choice it
/// cannot read, with no model: both refuse every session started under
/// them, as either may choose a stricter mode than the config's.
pub(super) fn started_session_defaults(started: &StartedSessions) -> wire::StartedSessionDefaults {
    let StartedSessionDefaults {
        permission_mode,
        runtime,
        model,
        reasoning,
    } = match started {
        StartedSessions::Chosen(defaults) => defaults,
        StartedSessions::Unreadable(_) => {
            return wire::StartedSessionDefaults {
                permission_mode: Some(wire::PermissionMode::Unknown),
                runtime: None,
                model: None,
                reasoning: None,
            }
        }
    };
    wire::StartedSessionDefaults {
        permission_mode: permission_mode.as_ref().map(|mode| match mode {
            StartedMode::Known(mode) => (*mode).into(),
            StartedMode::Unknown(_) => wire::PermissionMode::Unknown,
        }),
        // Rho's loop is reported as no runtime.
        runtime: (*runtime != crate::agent::AgentRuntime::Rho).then(|| (*runtime).into()),
        model: model
            .as_ref()
            .map(|StartedModel { provider, model }| wire::ModelRef {
                provider: provider.clone(),
                model: model.clone(),
            }),
        reasoning: reasoning.map(session_options::reasoning_to_wire),
    }
}
