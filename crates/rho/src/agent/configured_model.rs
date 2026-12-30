//! The configured model of a catalog agent: its `[internal_agents.<id>]`
//! entry, which overrides the file's model. Distinct from a per-call model
//! selection on an `agent` call (`app::agent_binding::ModelOverride`), which
//! replaces only provider, model, and auth for that call; the entry's
//! reasoning and fast still apply.
//!
//! An entry applies to any Rho catalog agent whose id Rho does not reserve,
//! whatever tier its file comes from (user files included). It exists for
//! agents whose files the user cannot edit, so `/agents` and
//! `rho/agents/model/set` set or clear it only for plugin agents (and
//! internal ones); for the others the detail pane names the entry. Bind,
//! relaunch, the detail pane, and `rho/agents/*` all ask this module, so
//! they agree on which agents take an entry and how it combines with the
//! file.

use crate::config::agent_keys::{
    internal_agent_accepts_claude_runtime, internal_agent_requires_model,
};
use std::collections::BTreeMap;

use rho_providers::CredentialStore;
use thiserror::Error;

use crate::config::{Config, InternalAgentModelConfig, InternalAgentTarget};

use super::{
    effective_internal_agent_reasoning, is_reserved_agent_id, AgentAccess, AgentCatalogEntry,
    AgentDefinition, AgentId, AgentOrigin, AgentRuntimeSpec, ModelPolicy, ModelSelection,
    ReasoningLevel,
};

/// A catalog agent's model as its config entry sets it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConfiguredModel {
    /// Replaces the file's model policy, including its `fast` flag.
    pub(crate) model: ModelPolicy,
    /// Replaces the file's reasoning when set.
    pub(crate) reasoning: Option<ReasoningLevel>,
}

/// An entry that cannot apply, because it would switch the agent's runtime.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub(crate) enum ConfiguredModelError {
    #[error(
        "agent '{id}' runs on {runtime}, so [internal_agents.{id}] cannot set its model; remove the entry"
    )]
    ExternalRuntime { id: AgentId, runtime: String },
    #[error(
        "agent '{id}': [internal_agents.{id}] selects Claude Code, but only internal agents can switch runtime; name a Rho provider and model"
    )]
    ClaudeCodeTarget { id: AgentId },
}

/// The configured model `entries` hold for `definition`, if any.
///
/// Ids Rho owns never take one: internal agents and host ids read their
/// entries where they run, and built-ins keep the model they ship with
/// (plugins cannot claim any of these ids). Every other id does, so an entry
/// written for a plugin agent also applies to a user file that takes over the
/// same id.
pub(crate) fn configured_model(
    definition: &AgentDefinition,
    entries: &BTreeMap<String, InternalAgentModelConfig>,
) -> Result<Option<ConfiguredModel>, ConfiguredModelError> {
    let id = &definition.id;
    if is_reserved_agent_id(id) {
        return Ok(None);
    }
    let Some(entry) = entries.get(id.as_str()) else {
        return Ok(None);
    };
    match &definition.runtime {
        AgentRuntimeSpec::Rho { .. } => {}
        AgentRuntimeSpec::ClaudeCli(_)
        | AgentRuntimeSpec::Antigravity(_)
        | AgentRuntimeSpec::Devin(_)
        | AgentRuntimeSpec::Kiro(_) => {
            return Err(ConfiguredModelError::ExternalRuntime {
                id: id.clone(),
                runtime: definition.runtime.runtime().to_string(),
            })
        }
    }
    match &entry.target {
        InternalAgentTarget::Rho(rho) => Ok(Some(ConfiguredModel {
            model: ModelPolicy::Select(ModelSelection {
                provider: Some(rho.provider.clone()),
                model: rho.model.clone(),
                auth: Some(rho.auth.clone()),
                fast: false,
            }),
            reasoning: entry.reasoning,
        })),
        InternalAgentTarget::ClaudeCli { .. } => {
            Err(ConfiguredModelError::ClaudeCodeTarget { id: id.clone() })
        }
    }
}

/// [`configured_model`] in `config`, for a run signed in with `store`: an auth the entry
/// left out is settled here. Left to the binder, it would take the host's,
/// which can belong to another provider of the same family and so to another
/// account.
pub(crate) fn configured_model_to_run(
    definition: &AgentDefinition,
    config: &Config,
    store: &dyn CredentialStore,
) -> Result<Option<ConfiguredModel>, ConfiguredModelError> {
    let entries = &config.internal_agents;
    let mut configured = configured_model(definition, entries)?;
    let rho = entries
        .get(definition.id.as_str())
        .and_then(InternalAgentModelConfig::rho);
    if let (Some(ModelPolicy::Select(selection)), Some(rho)) =
        (configured.as_mut().map(|chosen| &mut chosen.model), rho)
    {
        selection.auth = Some(rho.auth_for(&config.providers, store));
    }
    Ok(configured)
}

/// The model policy and reasoning a Rho agent runs with: the entry's when
/// there is one, keeping the file's reasoning unless the entry sets its own.
pub(crate) fn effective_rho_model<'a>(
    model: &'a ModelPolicy,
    reasoning: Option<ReasoningLevel>,
    configured: Option<&'a ConfiguredModel>,
) -> (&'a ModelPolicy, Option<ReasoningLevel>) {
    match configured {
        Some(chosen) => (&chosen.model, chosen.reasoning.or(reasoning)),
        None => (model, reasoning),
    }
}

/// What an agent runs on as `entries` configure it: its entry and the
/// reasoning and fast mode the `/agents` detail pane and `rho/agents/list`
/// show, so both read bind's rules from one place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ModelState<'a> {
    pub(crate) entry: OverrideState<'a>,
    pub(crate) reasoning: Option<ReasoningLevel>,
    pub(crate) fast: bool,
}

/// How an agent's `[internal_agents.<id>]` entry bears on it. An entry for
/// an id rho reserves from catalog files never applies, so such an agent
/// is [`Self::Declared`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OverrideState<'a> {
    /// An internal agent, and its entry, which stands in for the
    /// conversation model.
    Internal(Option<&'a InternalAgentModelConfig>),
    /// A catalog agent with no entry: it runs on its file's model.
    Declared,
    /// A catalog agent whose entry bind applies, so it runs with `policy`.
    Applies {
        entry: &'a InternalAgentModelConfig,
        policy: ModelPolicy,
    },
    /// A catalog agent bind refuses until its entry goes.
    Refused {
        entry: &'a InternalAgentModelConfig,
        error: ConfiguredModelError,
    },
}

/// [`ModelState`] of `agent` under `entries`.
pub(crate) fn model_state<'a>(
    agent: &AgentCatalogEntry,
    entries: &'a BTreeMap<String, InternalAgentModelConfig>,
) -> ModelState<'a> {
    let definition = &agent.definition;
    let id = definition.id.as_str();
    let declared = |entry| ModelState {
        entry,
        reasoning: definition.reasoning(),
        fast: definition.fast(),
    };
    if agent.metadata.origin == AgentOrigin::Internal {
        let entry = entries.get(id);
        return ModelState {
            reasoning: entry
                .map(|entry| Some(effective_internal_agent_reasoning(id, entry)))
                .unwrap_or_else(|| definition.reasoning()),
            ..declared(OverrideState::Internal(entry))
        };
    }
    let Some(entry) = entries.get(id) else {
        return declared(OverrideState::Declared);
    };
    match configured_model(definition, entries) {
        // The id is one rho reserves.
        Ok(None) => declared(OverrideState::Declared),
        Err(error) => declared(OverrideState::Refused { entry, error }),
        Ok(Some(configured)) => {
            let file_policy = definition.model_policy();
            let (policy, reasoning) =
                effective_rho_model(&file_policy, definition.reasoning(), Some(&configured));
            ModelState {
                fast: policy.selection().is_some_and(|selection| selection.fast),
                entry: OverrideState::Applies {
                    entry,
                    policy: policy.clone(),
                },
                reasoning,
            }
        }
    }
}

/// A change of an agent's `[internal_agents.<id>]` entry, by what it
/// would run the agent on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OverrideChange {
    /// Remove the entry.
    Clear,
    /// A model on Rho's own stack.
    Rho,
    /// The Claude Code CLI.
    ClaudeCli,
}

/// Why `/agents` offers no such change of an agent's entry.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub(crate) enum OverrideRefusal {
    #[error("agent '{id}' takes no model override; only internal agents and plugin agents on rho's runtime do")]
    NotConfigurable { id: String },
    #[error("agent '{id}' cannot run on Claude Code; choose a Rho provider and model")]
    ClaudeCli { id: String },
    #[error("agent '{id}' runs only on a model of its own, so its override cannot be cleared; choose another model")]
    Required { id: String },
}

/// Checks `change` of agent `id`'s entry, given its `access`, against what
/// `/agents` offers. The `/agents` model picker builds its rows from this
/// and `rho/agents/model/set` refuses by it: only an internal agent or a
/// plugin agent on rho's runtime takes an entry, only an internal agent
/// that accepts it runs on Claude Code, and the entry of an internal agent
/// that requires its own model is replaced, never cleared.
pub(crate) fn check_override_change(
    access: AgentAccess,
    id: &str,
    change: OverrideChange,
) -> Result<(), OverrideRefusal> {
    let internal = match access {
        AgentAccess::Internal => true,
        AgentAccess::ModelOnly => false,
        AgentAccess::Editable | AgentAccess::ReadOnly => {
            return Err(OverrideRefusal::NotConfigurable { id: id.to_owned() })
        }
    };
    match change {
        OverrideChange::Rho => Ok(()),
        OverrideChange::ClaudeCli if internal && internal_agent_accepts_claude_runtime(id) => {
            Ok(())
        }
        OverrideChange::ClaudeCli => Err(OverrideRefusal::ClaudeCli { id: id.to_owned() }),
        OverrideChange::Clear if internal && internal_agent_requires_model(id) => {
            Err(OverrideRefusal::Required { id: id.to_owned() })
        }
        OverrideChange::Clear => Ok(()),
    }
}
