//! `rho/agents/list` and `rho/agents/model/set`: the agents a session would
//! load, as the TUI's `/agents` shows them, and their model overrides.
//! `agents_file.rs` serves `rho/agents/file/*` on the same lookup.
//!
//! What an agent allows ([`AgentAccess`]), what it runs on
//! ([`configured_model::model_state`]), and which override changes `/agents`
//! offers ([`configured_model::check_override_change`]) all come from the
//! agent module the TUI reads, so the two never disagree. As for
//! `rho/plugins/*`, the params' workspace picks the project and the client's
//! environment its trust; the daemon user's home stands in for an absent
//! workspace.

use rho_sessions::config::agent_keys::{
    internal_agent_accepts_claude_runtime, internal_agent_requires_model,
};
use std::{
    cmp::Reverse,
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use rho_protocol::{
    self as wire, AgentInfo, AgentModel, AgentModelOverride, AgentPrompt, AgentTools,
    AgentsListParams, AgentsListResponse, AgentsModelSetParams, AgentsModelSetResponse,
    ClientEnvironment, ErrorCode, RpcError, SkippedAgentFile,
};

use super::{configured::Place, settings::ConfigStore};
use rho_other_agents::prompt_policy::PromptPolicy;
use rho_sessions::{
    agent::{
        configured_model::{self, OverrideChange, OverrideRefusal, OverrideState},
        session_runtimes, AgentAccess, AgentCatalog, AgentCatalogEntry, AgentOrigin,
        AgentRuntimeSpec, ModelPolicy,
    },
    app::session_options::{reasoning_from_wire, reasoning_to_wire},
    config::Config,
    workspace::ProjectTrust,
};

/// Answers `rho/agents/list`.
pub(super) async fn list(
    params: AgentsListParams,
    settings: &ConfigStore,
) -> Result<AgentsListResponse, RpcError> {
    let place = place(params.workspace.as_deref(), &params.environment)?;
    let found = blocking(move || place.agents()).await?;
    let config = config(settings).await?;
    let mut entries: Vec<_> = found.catalog.iter_with_internal().collect();
    // Stable, so the catalog's id order holds within an origin.
    entries.sort_by_key(|entry| Reverse(entry.metadata.origin));
    let agents = entries
        .into_iter()
        .map(|entry| found.wire_agent(entry, &config))
        .collect();
    let skipped = found
        .catalog
        .skipped()
        .iter()
        .map(|error| {
            SkippedAgentFile::new(
                rho_other_agents::paths::without_verbatim_prefix(error.path.clone()),
                error.field.clone(),
                error.message.clone(),
            )
        })
        .collect();
    Ok(AgentsListResponse::new(agents, skipped))
}

/// Handles `rho/agents/model/set`.
pub(super) async fn set_model(
    params: AgentsModelSetParams,
    settings: &ConfigStore,
) -> Result<AgentsModelSetResponse, RpcError> {
    let place = place(params.workspace.as_deref(), &params.environment)?;
    let found = blocking(move || place.agents()).await?;
    let entry = found.entry(&params.id)?;
    let change = match &params.model {
        None => OverrideChange::Clear,
        Some(wire::ModelSelection::Rho { .. }) => OverrideChange::Rho,
        Some(wire::ModelSelection::ClaudeCli { .. }) => OverrideChange::ClaudeCli,
    };
    configured_model::check_override_change(AgentAccess::of(entry), &params.id, change).map_err(
        |refusal| {
            let code = match refusal {
                OverrideRefusal::NotConfigurable { .. } => ErrorCode::AgentNotEditable,
                OverrideRefusal::ClaudeCli { .. } | OverrideRefusal::Required { .. } => {
                    ErrorCode::InvalidParams
                }
            };
            RpcError::new(code, refusal.to_string())
        },
    )?;
    let reasoning = match (params.reasoning, &params.model) {
        (None, _) => None,
        (Some(_), None) => {
            return Err(invalid_params(
                "a reasoning level needs a model to go with it".to_owned(),
            ))
        }
        (Some(level), Some(_)) => Some(
            reasoning_from_wire(level)
                .ok_or_else(|| invalid_params("unknown reasoning level".to_owned()))?,
        ),
    };
    let id = params.id.as_str();
    let config = settings
        .edit_agent(|config| {
            rho_sessions::config::set_internal_agent_override(
                config,
                id,
                params.model.as_ref(),
                reasoning,
            );
        })
        .await?;
    Ok(AgentsModelSetResponse::new(
        found.wire_agent(entry, &config),
    ))
}

/// The config a settings page shows agents and prompt templates from: the
/// last `config.toml` that loaded, so a hand edit that breaks the file leaves
/// the page as it was.
pub(super) async fn config(settings: &ConfigStore) -> Result<std::sync::Arc<Config>, RpcError> {
    settings
        .agent_config()
        .await
        .map_err(|error| RpcError::new(ErrorCode::ConfigInvalid, error.to_string()))
}

/// Where a `rho/agents/*` request acts. Without a workspace the daemon
/// user's home stands in, and its `.agents/agents` is the user's shared
/// directory, not a project's, so no project agents load whatever trust
/// the client grants.
pub(super) fn place(
    workspace: Option<&Path>,
    environment: &ClientEnvironment,
) -> Result<Place, RpcError> {
    let mut place = Place::parse(workspace, environment)?;
    if !place.workspace {
        place.trusts.agents = ProjectTrust::Untrusted;
    }
    Ok(place)
}

/// Runs `work`, which reads or writes agent files, on a blocking thread.
pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, RpcError> + Send + 'static,
) -> Result<T, RpcError> {
    rho_sessions::blocking::host_work(work).await?
}

/// What an agent request finds where it acts.
impl Place {
    /// The agents a session here loads, as [`AgentCatalog::discover`] finds
    /// them, with the plugin that ships each plugin agent's file.
    pub(super) fn agents(&self) -> Result<Found, RpcError> {
        let plugins =
            rho_sessions::plugins::agent_tiers(&self.cwd, self.home.as_deref(), self.trusts);
        let shipped_by = plugins
            .user
            .iter()
            .chain(&plugins.project)
            .flat_map(|tier| {
                tier.files
                    .iter()
                    .map(|file| (file.clone(), tier.plugin.clone()))
            })
            .collect();
        let catalog = AgentCatalog::discover_with_home_and_trust(
            &self.cwd,
            self.home.as_deref(),
            self.trusts.agents,
            &plugins,
        )
        .map_err(|error| RpcError::new(ErrorCode::InternalError, error.to_string()))?;
        Ok(Found {
            catalog,
            shipped_by,
        })
    }
}

/// The agents found for a [`Place`].
pub(super) struct Found {
    pub(super) catalog: AgentCatalog,
    /// The plugin that ships each plugin agent file, by its path.
    shipped_by: BTreeMap<PathBuf, String>,
}

impl Found {
    /// The agent `id` names, internal ones included.
    pub(super) fn entry(&self, id: &str) -> Result<&AgentCatalogEntry, RpcError> {
        let internal = self.catalog.iter_with_internal().find(|entry| {
            entry.metadata.origin == AgentOrigin::Internal && entry.definition.id.as_str() == id
        });
        match internal {
            Some(entry) => Ok(entry),
            None => self
                .catalog
                .find(id)
                .map_err(|error| RpcError::new(ErrorCode::AgentNotFound, error.to_string())),
        }
    }

    /// `entry` as `rho/agents/list` lists it under `config`'s overrides.
    fn wire_agent(&self, entry: &AgentCatalogEntry, config: &Config) -> AgentInfo {
        let definition = &entry.definition;
        let id = definition.id.as_str();
        let state = configured_model::model_state(entry, &config.internal_agents);
        let (configured, problem) = match &state.entry {
            OverrideState::Internal(None) | OverrideState::Declared => (None, None),
            OverrideState::Internal(Some(entry)) | OverrideState::Applies { entry, .. } => {
                (Some(*entry), None)
            }
            OverrideState::Refused { entry, error } => (Some(*entry), Some(error.to_string())),
        };
        let model_override = configured.and_then(|configured| {
            Some(AgentModelOverride::new(
                rho_sessions::config::internal_agent_selection(config, id)?,
                configured.reasoning.map(reasoning_to_wire),
                problem,
            ))
        });
        let tools = match definition.runs_every_tool() {
            true => AgentTools::All,
            false => AgentTools::Only {
                names: definition.tool_names(),
            },
        };
        let inherits_claude_config = match &definition.runtime {
            AgentRuntimeSpec::ClaudeCli(config) => config.inherit_claude_config,
            AgentRuntimeSpec::Rho { .. }
            | AgentRuntimeSpec::Antigravity(_)
            | AgentRuntimeSpec::Devin(_)
            | AgentRuntimeSpec::Kiro(_) => false,
        };
        let path = entry.metadata.path.clone();
        AgentInfo::new(
            id.to_owned(),
            wire_origin(entry.metadata.origin),
            path.clone()
                .map(rho_other_agents::paths::without_verbatim_prefix),
            path.and_then(|path| self.shipped_by.get(&path).cloned()),
            wire_access(AgentAccess::of(entry)),
            definition.runtime.runtime().into(),
            definition.description.clone(),
            wire_model(&definition.model_policy()),
            model_override,
            internal_agent_requires_model(id),
            internal_agent_accepts_claude_runtime(id),
            state.reasoning.map(reasoning_to_wire),
            tools,
            state.fast,
            inherits_claude_config,
            wire_prompt(&definition.prompt),
        )
        .with_runtimes(
            session_runtimes(entry, &config.internal_agents)
                .into_iter()
                .map(Into::into)
                .collect(),
        )
    }
}

pub(super) fn wire_origin(origin: AgentOrigin) -> wire::AgentOrigin {
    match origin {
        AgentOrigin::Internal => wire::AgentOrigin::Internal,
        AgentOrigin::BuiltIn => wire::AgentOrigin::BuiltIn,
        AgentOrigin::UserPlugin => wire::AgentOrigin::UserPlugin,
        AgentOrigin::ProjectPlugin => wire::AgentOrigin::ProjectPlugin,
        AgentOrigin::AgentsHome => wire::AgentOrigin::AgentsHome,
        AgentOrigin::RhoHome => wire::AgentOrigin::RhoHome,
        AgentOrigin::Project => wire::AgentOrigin::Project,
        AgentOrigin::Workflow => wire::AgentOrigin::Workflow,
    }
}

fn wire_access(access: AgentAccess) -> wire::AgentAccess {
    match access {
        AgentAccess::Editable => wire::AgentAccess::Editable,
        AgentAccess::Internal => wire::AgentAccess::Internal,
        AgentAccess::ModelOnly => wire::AgentAccess::ModelOnly,
        AgentAccess::ReadOnly => wire::AgentAccess::ReadOnly,
    }
}

fn wire_model(policy: &ModelPolicy) -> AgentModel {
    let (kind, selection) = match policy {
        ModelPolicy::Inherit => {
            return AgentModel::new(wire::AgentModelPolicy::Inherit, None, None, None)
        }
        ModelPolicy::Prefer(selection) => (wire::AgentModelPolicy::Prefer, selection),
        ModelPolicy::Require(selection) => (wire::AgentModelPolicy::Require, selection),
        ModelPolicy::Select(selection) => (wire::AgentModelPolicy::Select, selection),
    };
    AgentModel::new(
        kind,
        selection.provider.clone(),
        Some(selection.model.clone()),
        selection.auth.clone(),
    )
}

fn wire_prompt(prompt: &PromptPolicy) -> AgentPrompt {
    match prompt {
        PromptPolicy::Extend(text) => {
            AgentPrompt::new(wire::AgentPromptPolicy::Extend, text.clone())
        }
        PromptPolicy::Replace(text) => {
            AgentPrompt::new(wire::AgentPromptPolicy::Replace, text.clone())
        }
    }
}

fn invalid_params(message: String) -> RpcError {
    RpcError::new(ErrorCode::InvalidParams, message)
}
