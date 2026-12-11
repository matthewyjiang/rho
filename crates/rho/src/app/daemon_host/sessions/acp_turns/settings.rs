//! The settings a daemon session an agent runs keeps in its folder, which
//! its turns take over the agent's bound ones: the permission mode, model
//! and runtime options a client set, or the mode a handoff to the agent
//! moved it to.

use std::path::Path;

use rho_protocol as wire;

use crate::{
    app::agent_binding::ExternalAgent, permission::PermissionMode, runtime_options::RuntimeOptions,
    subagent,
};

/// The settings a session an agent runs keeps in its folder, which its
/// turns take over the agent's bound ones.
const AGENT_SETTINGS_FILE: &str = "settings.json";

/// What [`AGENT_SETTINGS_FILE`] keeps.
#[derive(Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct AgentSettings {
    /// [`PermissionMode::as_str`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    permission_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    /// Absent from a folder an earlier rho wrote, whose session keeps its
    /// agent's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    options: Option<RuntimeOptions>,
}

/// Readies the session folder `artifacts` for `agent`, which a handoff
/// moves the session to: what an agent it ran on before left there goes,
/// its conversation (so the first run after the handoff starts one of its
/// own, from the summary), journal and choices for the sessions it starts,
/// and `agent`'s mode and model are kept in its place. Run before the
/// handoff's node is saved, and again by a switch run again after a
/// restart, it leaves the same folder.
pub(in crate::app::daemon_host::sessions) fn reset(
    artifacts: &Path,
    agent: &ExternalAgent,
) -> anyhow::Result<()> {
    match std::fs::remove_dir_all(artifacts) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => anyhow::bail!("could not clear {}: {error}", artifacts.display()),
    }
    write(artifacts, agent)
}

/// Saves `agent`'s mode, model and runtime options in the session folder
/// `artifacts`.
pub(super) fn write(artifacts: &Path, agent: &ExternalAgent) -> anyhow::Result<()> {
    let settings = AgentSettings {
        permission_mode: Some(agent.permission_mode().as_str().to_owned()),
        model: agent.agent().artifact_identity().model,
        options: Some(agent.runtime_options().clone()),
    };
    subagent::ensure_private_directory(artifacts)?;
    let path = artifacts.join(AGENT_SETTINGS_FILE);
    crate::config_writer::write_bytes_atomically(&path, &serde_json::to_vec(&settings)?)
        .map_err(|error| anyhow::anyhow!("could not save {}: {error}", path.display()))
}

/// Takes back into `agent` the settings the session's folder `artifacts`
/// keeps. It fails closed: a mode the session keeps that the agent's
/// runtime refuses now, as when nobody attends a session a person set to
/// Supervised, fails the open rather than run in a looser one, as does a
/// file that cannot be read. With no mode kept, a session a handoff moved
/// from Rho's loop runs in `handed_off_mode`, and another in the agent's
/// bound mode, which must pass its fence.
pub(super) fn restore(
    agent: &mut ExternalAgent,
    artifacts: &Path,
    handed_off_mode: Option<PermissionMode>,
) -> anyhow::Result<()> {
    let Kept {
        permission_mode,
        model,
        options,
    } = read(artifacts)?;
    if let Some(model) = model {
        agent.set_model(model);
    }
    if let Some(options) = options {
        agent.set_runtime_options(options);
    }
    match permission_mode.or(handed_off_mode) {
        Some(mode) => agent.set_permission_mode(mode).map_err(|error| {
            anyhow::anyhow!(
                "the session runs in the {} mode, which its agent cannot run in now: {error:#}",
                mode.as_str()
            )
        }),
        None => agent.admits(agent.permission_mode()),
    }
}

/// The permission mode the session folder `artifacts` keeps, as a client
/// reading the session unloaded sees it; `None` when it keeps none, or
/// none that reads.
pub(in crate::app::daemon_host::sessions) fn kept_permission_mode(
    artifacts: &Path,
) -> Option<wire::PermissionMode> {
    Some(read(artifacts).ok()?.permission_mode?.into())
}

/// The settings the session folder `artifacts` keeps, read.
struct Kept {
    permission_mode: Option<PermissionMode>,
    model: Option<String>,
    options: Option<RuntimeOptions>,
}

/// What the session folder `artifacts` keeps: nothing without its file, and
/// an error for one that does not read.
fn read(artifacts: &Path) -> anyhow::Result<Kept> {
    let path = artifacts.join(AGENT_SETTINGS_FILE);
    let unreadable = |error: &dyn std::fmt::Display| {
        anyhow::anyhow!("could not read {}: {error}", path.display())
    };
    let AgentSettings {
        permission_mode,
        model,
        options,
    } = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| unreadable(&error))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => AgentSettings::default(),
        Err(error) => return Err(unreadable(&error)),
    };
    let permission_mode = permission_mode
        .map(|mode| mode.parse::<PermissionMode>())
        .transpose()
        .map_err(|error| unreadable(&error))?;
    Ok(Kept {
        permission_mode,
        model,
        options,
    })
}

/// The settings a client changes on the session, each kept in its folder
/// before later turns run with it.
impl super::AcpTurns {
    /// Runs later turns in `mode`, kept with the session; one the agent's
    /// runtime refuses, or one the session could not keep, is refused, and
    /// the mode stays as it was.
    pub(in crate::app::daemon_host::sessions) fn set_permission_mode(
        &mut self,
        mode: PermissionMode,
    ) -> anyhow::Result<()> {
        let mut next = self.agent.clone();
        next.set_permission_mode(mode)?;
        self.keep(next)
    }

    /// Runs later turns on `model`, kept with the session; one the session
    /// could not keep is refused. The agent refuses a model it does not
    /// offer as the next turn starts.
    pub(in crate::app::daemon_host::sessions) fn set_model(
        &mut self,
        model: String,
    ) -> anyhow::Result<()> {
        let mut next = self.agent.clone();
        next.set_model(model);
        self.keep(next)
    }

    /// The options the agent opens its session with.
    pub(in crate::app::daemon_host::sessions) fn runtime_options(&self) -> &RuntimeOptions {
        self.agent.runtime_options()
    }

    /// Opens the agent's session with `options`, kept with the session;
    /// refused when the session could not keep them. Only a session whose
    /// turn has not started ([`Self::turn_started`]) takes them: its
    /// caller refuses the rest. Its agent refuses one it does not offer as
    /// the first turn starts.
    pub(in crate::app::daemon_host::sessions) fn set_runtime_options(
        &mut self,
        options: RuntimeOptions,
    ) -> anyhow::Result<()> {
        let mut next = self.agent.clone();
        next.set_runtime_options(options);
        self.keep(next)
    }

    /// Keeps the settings the session runs with now in its folder, as a
    /// new session that opened in a mode its client asked for does, so a
    /// reopen runs in it.
    pub(in crate::app::daemon_host::sessions) fn keep_settings(&mut self) -> anyhow::Result<()> {
        self.keep(self.agent.clone())
    }

    /// Saves `agent`'s mode, model and runtime options in the session's
    /// folder, then runs later turns as it: a setting the folder did not
    /// take never runs.
    fn keep(&mut self, agent: ExternalAgent) -> anyhow::Result<()> {
        write(&self.artifacts, &agent)?;
        self.model = super::model_of(&agent);
        self.agent = agent;
        Ok(())
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
