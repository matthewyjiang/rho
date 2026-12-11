//! The permission modes a person's new session on each runtime takes, as
//! `rho/runtime/list` lists them ([`rho_protocol::RuntimeInfo::permission_modes`]).
//!
//! Rho's own loop takes every mode. Another runtime's are the modes its
//! built-in agent takes, attended, bound with the daemon's config as a new
//! session binds it, in the home directory, since the list names no
//! workspace: a project's own agents or config may take fewer, which that
//! session's open refuses (`open_failed::ModeUnsupported`).

use std::collections::BTreeMap;

use super::{
    open::{bind_session_agent, config_for_new},
    Sessions,
};
use crate::{
    acp_runtime::person::Attendance,
    agent::AgentRuntime,
    permission::PermissionMode,
    session_environment::{Ambient, SessionEnvironment},
};

impl Sessions {
    /// The modes, strictest first, a session a person opens from `ambient`
    /// takes on each runtime the daemon can tell: rho's own loop, and each
    /// other one whose agent binds. A runtime whose agent does not bind, as
    /// when the config does not load, is left out.
    pub(in crate::app::daemon_host) async fn new_session_modes(
        &self,
        ambient: &Ambient,
    ) -> BTreeMap<AgentRuntime, Vec<PermissionMode>> {
        let mut modes = BTreeMap::from([(
            AgentRuntime::Rho,
            strictest_first(PermissionMode::ALL.to_vec()),
        )]);
        let (Some(home), Ok(config)) = (
            crate::paths::home_dir(),
            config_for_new(&self.settings).await,
        ) else {
            return modes;
        };
        let environment = SessionEnvironment::new(ambient.clone());
        let bound = tokio::task::spawn_blocking(move || {
            AgentRuntime::ALL
                .into_iter()
                .filter(|&runtime| runtime != AgentRuntime::Rho)
                .filter_map(|runtime| {
                    match bind_session_agent(&home, &config, runtime, &environment) {
                        Ok(agent) => Some((runtime, agent.attended_as(Attendance::Attended))),
                        Err(error) => {
                            tracing::debug!(
                                runtime = runtime.as_str(),
                                error = format!("{error:#}"),
                                "could not bind the runtime's agent to list its modes"
                            );
                            None
                        }
                    }
                })
                .map(|(runtime, agent)| (runtime, strictest_first(agent.permission_modes())))
                .collect::<Vec<_>>()
        })
        .await;
        modes.extend(bound.unwrap_or_default());
        modes
    }
}

fn strictest_first(mut modes: Vec<PermissionMode>) -> Vec<PermissionMode> {
    modes.sort_by_key(|mode| mode.restrictiveness_rank());
    modes
}
