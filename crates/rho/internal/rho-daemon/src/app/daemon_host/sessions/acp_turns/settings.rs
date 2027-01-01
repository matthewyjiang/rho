//! The settings a daemon session an agent runs keeps in its folder, which
//! its turns take over the agent's bound ones: the permission mode, model
//! and runtime options a client set, or the mode a handoff to the agent
//! moved it to.

use std::{collections::BTreeMap, path::Path};

use rho_protocol as wire;
use rho_sdk::{model::ModelIdentity, ReasoningLevel};

use super::{
    super::{held_context, LoadedSession},
    unsent::UnsentPrompt,
};
use rho_other_agents::{
    agent_runtime::AgentRuntime,
    claude_runtime::models::EFFORT_CONFIG_ID,
    cli_runtime::CliPrompt,
    permission::PermissionMode,
    runtime_options::RuntimeOptions,
    subagent::{self, ATTACHMENT_FILE_NAME},
};
use rho_sessions::app::{
    agent_binding::{ExternalAgent, ExternalModel},
    session_events::{external_options, runtime_model},
};

/// The settings a session an agent runs keeps in its folder, which its
/// turns take over the agent's bound ones.
const AGENT_SETTINGS_FILE: &str = "settings.json";

/// The effort option that leaves the level to Claude.
const CLAUDES_OWN: &str = "default";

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
    /// The effort the session took from its starter, for an agent on its
    /// starter's model that names none of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    starters_effort: Option<ReasoningLevel>,
}

/// Readies the session folder `artifacts` for `agent`, which a handoff
/// moves the session to, with `agent`'s mode and model and `unanswered`, the
/// prompt the session's model has yet to answer. What an agent that ran it
/// before left there would have the first run resume that conversation
/// instead of starting from the summary, so it moves to the first free
/// `agent-<n>` beside it, which nothing else touches: its journal is the only
/// record of all that agent showed. A folder without a journal is no such
/// record, and goes. The context that waits for the next model turn stays in
/// the folder, for the agent's first. Run before the handoff's node is saved, and again by a
/// switch run again after a restart, it leaves the same folder.
pub(in crate::app::daemon_host::sessions) fn reset(
    artifacts: &Path,
    agent: &ExternalAgent,
    unanswered: Option<&CliPrompt>,
) -> anyhow::Result<()> {
    held_context::move_out_of(artifacts)?;
    let cleared = match artifacts.join(ATTACHMENT_FILE_NAME).exists() {
        true => set_aside(artifacts),
        false => std::fs::remove_dir_all(artifacts),
    };
    match cleared {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => anyhow::bail!("could not clear {}: {error}", artifacts.display()),
    }
    write(artifacts, agent)?;
    held_context::kept_in(artifacts);
    if let Some(prompt) = unanswered {
        UnsentPrompt::in_folder(artifacts).keep(prompt)?;
    }
    Ok(())
}

/// Renames `folder` to the first `<folder>-<n>` that is free.
fn set_aside(folder: &Path) -> std::io::Result<()> {
    let numbered = |number: u32| {
        let mut name = folder.as_os_str().to_owned();
        name.push(format!("-{number}"));
        std::path::PathBuf::from(name)
    };
    let free = (1..)
        .map(numbered)
        .find(|path| !path.exists())
        .expect("a folder holds fewer than u32::MAX others");
    std::fs::rename(folder, free)
}

/// Saves `agent`'s mode, model, runtime options and its starter's effort in
/// the session folder `artifacts`.
pub(super) fn write(artifacts: &Path, agent: &ExternalAgent) -> anyhow::Result<()> {
    let settings = AgentSettings {
        permission_mode: Some(agent.permission_mode().as_str().to_owned()),
        model: agent.agent().artifact_identity().model,
        options: Some(agent.runtime_options().clone()),
        starters_effort: agent.starters_effort(),
    };
    subagent::ensure_private_directory(artifacts)?;
    let path = artifacts.join(AGENT_SETTINGS_FILE);
    rho_atomic_file::write_bytes_atomically(&path, &serde_json::to_vec(&settings)?)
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
        starters_effort,
    } = read(artifacts)?;
    if let Some(effort) = starters_effort {
        agent.follow_effort(effort);
    }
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
    starters_effort: Option<ReasoningLevel>,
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
        starters_effort,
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
        starters_effort,
    })
}

/// The model the session's file records its turns on.
pub(super) fn model_of(agent: &ExternalAgent) -> ModelIdentity {
    let identity = agent.agent().artifact_identity();
    ModelIdentity::new(
        identity.provider.clone(),
        identity.runtime.as_str(),
        runtime_model(identity.model.as_deref()),
    )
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

    /// Runs later turns in `mode`, which the agent left plan mode for as the
    /// person approved, and shows clients of `session` the mode they run in:
    /// plan mode still, should the session fail to keep `mode`.
    pub(super) fn keep_left_plan_for(&mut self, mode: PermissionMode, session: &LoadedSession) {
        if let Err(error) = self.set_permission_mode(mode) {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::acp_turns::settings",
                session = %self.id,
                error = format!("{error:#}"),
                "could not keep the mode an approved plan moved the agent to"
            );
        }
        session.update_options(self.options());
    }

    /// Runs the session just opened in `mode`, without keeping it: its
    /// folder still holds the one a person chose.
    pub(in crate::app::daemon_host::sessions) fn open_in(
        &mut self,
        mode: PermissionMode,
    ) -> anyhow::Result<()> {
        self.agent.set_permission_mode(mode)
    }

    /// The agent already carries its definition and any choice from its starter.
    /// Resolve only the fields still unset, then persist the result as one edit.
    pub(in crate::app::daemon_host::sessions) fn open_with(
        &mut self,
        model: Option<&wire::ModelRef>,
        options: RuntimeOptions,
        asked: Option<PermissionMode>,
        defaults: Option<&rho_sessions::config::RuntimeDefaults>,
        notices: &mut Vec<wire::SessionEvent>,
    ) -> Result<(), wire::RpcError> {
        if model.is_none() && options.is_empty() && asked.is_none() && defaults.is_none() {
            return Ok(());
        }
        let mut next = self.agent.clone();
        if let Some(model) = model {
            next.set_model(model.model.clone());
        }
        let mut chosen: BTreeMap<_, _> = next.runtime_options().clone().into();
        chosen.extend(BTreeMap::from(options));
        if let Some(defaults) = defaults {
            let runtime = next.runtime();
            let name = runtime.display_name();
            let choices = rho_other_agents::runtime_choices::RuntimeChoices::listed(runtime);
            if let Some(model) = defaults
                .model
                .as_ref()
                .filter(|_| next.agent().artifact_identity().model.is_none())
            {
                if choices.offers_model(&model.provider, &model.model) == Some(false) {
                    let text = format!("Saved {name} default model {} is no longer available; using {name}'s default.", model.model);
                    notices.push(wire::SessionEvent::Notice { text });
                } else {
                    next.set_model(model.model.clone());
                }
            }
            for (id, value) in &defaults.options {
                if chosen.contains_key(id) || (id == EFFORT_CONFIG_ID && next.reasoning().is_some())
                {
                    continue;
                }
                if choices.accepts_saved_option(id, value) {
                    chosen.insert(id.clone(), value.clone());
                } else {
                    let text = format!("Saved {name} option {id} ({value}) is no longer available; using {name}'s default.");
                    notices.push(wire::SessionEvent::Notice { text });
                }
            }
        }
        next.set_runtime_options(chosen.into());
        self.keep(next).map_err(|error| {
            wire::RpcError::new(
                wire::ErrorCode::InternalError,
                format!("could not keep the session's settings: {error:#}"),
            )
        })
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

    /// Runs its turns on what `starter`, the session that started it, runs
    /// on: its model, and its effort unless the agent names its own. Kept
    /// with the session.
    pub(in crate::app::daemon_host::sessions) fn follow_starter(
        &mut self,
        starter: &ExternalModel,
    ) -> anyhow::Result<()> {
        let mut next = self.agent.clone();
        if let Some(model) = &starter.model {
            next.set_model(model.clone());
        }
        if let Some(effort) = starter.effort {
            next.follow_effort(effort);
        }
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

    /// The options the session shows: the agent's model, its mode among
    /// those its runtime's fence takes, its commands, and its added
    /// directories.
    pub(in crate::app::daemon_host::sessions) fn options(&self) -> wire::SessionOptions {
        let identity = self.agent.agent().artifact_identity();
        let mut options = external_options(
            &identity.provider,
            identity.model.as_deref(),
            self.agent.permission_mode().into(),
        );
        options.permission_mode.available = self
            .agent
            .permission_modes()
            .into_iter()
            .map(wire::PermissionMode::from)
            .collect();
        options.commands = self.commands.listed();
        options.added_dirs = self.added_dirs.as_slice().to_vec();
        options
    }

    /// What its agent runs on, for a session it starts on the same; `None`
    /// on another runtime than Claude Code.
    pub(in crate::app::daemon_host::sessions) fn claude_model(&self) -> Option<ExternalModel> {
        let identity = self.agent.agent().artifact_identity();
        if identity.runtime != AgentRuntime::ClaudeCli {
            return None;
        }
        let chosen = self
            .agent
            .runtime_options()
            .iter()
            .find_map(|(id, value)| (id == EFFORT_CONFIG_ID).then_some(value));
        let effort = match chosen {
            // The person's choice, in place of the agent's own level.
            Some(CLAUDES_OWN) => None,
            Some(chosen) => chosen
                .parse()
                .inspect_err(|_| {
                    tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::acp_turns::settings",
                        effort = chosen,
                        "rho knows no such effort; a session on its starter's model runs at its own"
                    );
                })
                .ok(),
            None => self.agent.reasoning(),
        };
        Some(ExternalModel {
            model: identity.model,
            effort,
        })
    }

    /// Saves `agent`'s mode, model and runtime options in the session's
    /// folder, then runs later turns as it: a setting the folder did not
    /// take never runs.
    fn keep(&mut self, agent: ExternalAgent) -> anyhow::Result<()> {
        write(&self.artifacts, &agent)?;
        self.model = model_of(&agent);
        self.agent = agent;
        Ok(())
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
pub(in crate::app::daemon_host::sessions) mod tests;
