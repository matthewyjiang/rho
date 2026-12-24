//! The permission modes a person's new session on each runtime takes, as
//! `rho/runtime/list` lists them ([`rho_protocol::RuntimeInfo::permission_modes`]).
//!
//! Rho's own loop takes every mode, but Auto only with a permission
//! classifier model: without one, an open that asks for Auto is refused,
//! though one that asks for no mode still opens in the config's Auto.
//!
//! Another runtime's are the modes its built-in agent takes, attended, as a
//! session a person opens with no parent binds it. No catalog may redefine
//! a runtime's built-in agent, so the workspace changes nothing, and it
//! binds in the home directory, as the list names none. A session nobody
//! attends may take fewer, which its open refuses
//! (`open_failed::ModeUnsupported`).

use std::collections::BTreeMap;

use super::{
    super::settings::ConfigStore,
    open::{bind_session_agent, config_for_new},
};
use crate::{
    acp_runtime::person::Attendance,
    agent::AgentRuntime,
    permission::PermissionMode,
    session_environment::{Ambient, SessionEnvironment},
};

/// The modes, strictest first, a session a person opens from `ambient`
/// takes on each runtime the daemon can tell, read with `settings`' config.
/// A runtime it cannot tell, as when the config does not load or its agent
/// does not bind, is left out; one that takes no mode maps to none. Rho's
/// own loop is always there, with every mode when the config does not load,
/// so that the open's refusal says why.
pub(in crate::app::daemon_host) async fn new_session_modes(
    settings: &ConfigStore,
    ambient: &Ambient,
) -> BTreeMap<AgentRuntime, Vec<PermissionMode>> {
    let config = config_for_new(settings)
        .await
        .inspect_err(|error| {
            tracing::warn!(
                error = error.message,
                "could not load the config to list the runtimes' modes"
            );
        })
        .ok();
    let home = crate::paths::home_dir();
    let environment = SessionEnvironment::new(ambient.clone());
    // Rho's own loop runs no agent to bind.
    let takes_auto = config
        .as_deref()
        .is_none_or(crate::permission_classifier::model_configured);
    let own_loop = move || -> Vec<_> {
        PermissionMode::ALL
            .into_iter()
            .filter(|mode| *mode != PermissionMode::Auto || takes_auto)
            .collect()
    };
    let listed = tokio::task::spawn_blocking(move || {
        AgentRuntime::ALL
            .into_iter()
            .filter_map(|runtime| {
                let modes = match runtime.session_agent() {
                    None => own_loop(),
                    Some(_) => {
                        let (Some(home), Some(config)) = (&home, &config) else {
                            return None;
                        };
                        match bind_session_agent(home, config, runtime, &environment) {
                            Ok(agent) => agent.attended_as(Attendance::Attended).permission_modes(),
                            Err(error) => {
                                tracing::debug!(
                                    runtime = runtime.as_str(),
                                    error = format!("{error:#}"),
                                    "could not bind the runtime's agent to list its modes"
                                );
                                return None;
                            }
                        }
                    }
                };
                Some((runtime, PermissionMode::strictest_first(modes)))
            })
            .collect()
    })
    .await;
    listed.unwrap_or_else(|error| {
        tracing::warn!(error = %error, "could not list the runtimes' agents' modes");
        AgentRuntime::ALL
            .into_iter()
            .filter(|runtime| runtime.session_agent().is_none())
            .map(|runtime| (runtime, PermissionMode::strictest_first(own_loop())))
            .collect()
    })
}
