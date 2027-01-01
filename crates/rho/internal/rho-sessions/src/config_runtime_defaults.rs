//! The single listing used by discovery, edits and new sessions. A saved
//! choice outlives an installation or a change in what the program offers.
use crate::app::session_events::runtime_model;
use rho_other_agents::{
    acp_runtime::seen_options::SeenOptions, agent_runtime::AgentRuntime,
    claude_runtime::models::offered_models, runtime_options,
};
use rho_protocol::{self as wire, ModelChoice, ModelRef};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeDefaults {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<DefaultModel>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub options: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefaultModel {
    pub provider: String,
    pub model: String,
}

impl RuntimeDefaults {
    pub(super) fn check_edit(&self, key: &str) -> Result<(), String> {
        let runtime: AgentRuntime = key
            .parse()
            .map_err(|_| format!(r#"unknown runtime "{key}""#))?;
        if !runtime.is_external_cli() {
            return Err("runtime defaults apply only to external runtimes".into());
        }
        let choices = RuntimeChoices::listed(runtime);
        let name = runtime.display_name();
        if let Some(model) = &self.model {
            if choices.offers_model(model) != Some(true) {
                return Err(format!(
                    r#"model "{}/{}" is not offered by {name}"#,
                    model.provider, model.model
                ));
            }
        }
        for (id, value) in &self.options {
            let Some(option) = choices.option(id) else {
                return Err(format!(r#"unknown option "{id}" for {name}"#));
            };
            if !option.values.iter().any(|v| v.value == *value) {
                return Err(format!(
                    r#"value "{value}" is not offered for {name} option "{id}""#
                ));
            }
        }
        Ok(())
    }
}

pub struct RuntimeChoices {
    runtime: AgentRuntime,
    pub models: wire::RuntimeModels,
    pub options: Option<wire::SeenRuntimeOptions>,
}

impl RuntimeChoices {
    pub fn listed(runtime: AgentRuntime) -> Self {
        let seen = runtime_options::seen(runtime).and_then(|cache| cache.last_seen());
        Self {
            runtime,
            models: models(runtime, seen.as_ref()),
            options: seen.as_ref().map(|seen| options(runtime, seen)),
        }
    }

    /// No list yet is not evidence that a saved choice disappeared.
    pub fn offers_model(&self, model: &DefaultModel) -> Option<bool> {
        if self.runtime.model_provider() != Some(model.provider.as_str()) {
            return Some(false);
        }
        match &self.models {
            wire::RuntimeModels::Static { models, .. }
            | wire::RuntimeModels::LastSeen { models, .. } => {
                Some(models.iter().any(|m| m.model.model == model.model))
            }
            wire::RuntimeModels::Unlisted => None,
            _ => Some(false),
        }
    }

    fn option(&self, id: &str) -> Option<&wire::RuntimeOption> {
        self.options
            .as_ref()?
            .options
            .iter()
            .find(|opt| opt.id == id)
    }

    pub fn accepts_saved_option(&self, id: &str, value: &str) -> bool {
        match &self.options {
            None => runtime_options::person_option(self.runtime, id),
            Some(_) => self
                .option(id)
                .is_some_and(|opt| opt.values.iter().any(|v| v.value == value)),
        }
    }
}

/// The models a session on `runtime` may run, as the daemon knows them
/// before one runs.
fn models(runtime: AgentRuntime, seen: Option<&SeenOptions>) -> wire::RuntimeModels {
    match runtime {
        AgentRuntime::Rho => wire::RuntimeModels::ModelList,
        AgentRuntime::ClaudeCli => {
            // Named as the session's options name them, the CLI's default
            // included.
            let models = offered_models()
                .map(|(model, _)| {
                    let model = runtime_model(model);
                    ModelChoice {
                        model: runtime_ref(runtime, model),
                        label: model.to_owned(),
                        reasoning: None,
                    }
                })
                .collect();
            wire::RuntimeModels::Static {
                models,
                default: runtime_ref(runtime, runtime_model(None)),
            }
        }
        AgentRuntime::Antigravity => last_seen_models(
            runtime,
            seen,
            rho_other_agents::antigravity_runtime::models::MODEL_CONFIG_ID,
        ),
        AgentRuntime::Devin => last_seen_models(
            runtime,
            seen,
            rho_other_agents::devin_runtime::models::MODEL_CONFIG_ID,
        ),
        AgentRuntime::Kiro => last_seen_models(
            runtime,
            seen,
            rho_other_agents::kiro_runtime::models::MODEL_CONFIG_ID,
        ),
    }
}

/// The models `runtime`'s agent offered the last new session in its select
/// `option`, kept in `cache`, or unlisted before one did.
fn last_seen_models(
    runtime: AgentRuntime,
    seen: Option<&SeenOptions>,
    option: &str,
) -> wire::RuntimeModels {
    match seen.and_then(|seen| seen.models(option)) {
        Some(seen) => wire::RuntimeModels::LastSeen {
            models: seen
                .models
                .into_iter()
                .map(|model| ModelChoice {
                    model: runtime_ref(runtime, &model.model),
                    label: model.name,
                    reasoning: None,
                })
                .collect(),
            default: runtime_ref(runtime, &seen.default),
            seen_at: seen.seen_at,
        },
        None => wire::RuntimeModels::Unlisted,
    }
}

/// The options a person chooses for a session on `runtime`, as its agent
/// offered them the last new session; `None` for rho's own loop, and
/// before any session showed them.
fn options(runtime: AgentRuntime, seen: &SeenOptions) -> wire::SeenRuntimeOptions {
    let options = rho_other_agents::runtime_options::person_options(runtime, &seen.options)
        .map(|option| {
            let values = option
                .values
                .into_iter()
                .map(|value| {
                    let wire = wire::RuntimeOptionValue::new(value.value, value.name);
                    match value.description {
                        Some(description) => wire.with_description(description),
                        None => wire,
                    }
                })
                .collect();
            let wire = wire::RuntimeOption::new(option.id, option.name, values, option.current);
            match option.description {
                Some(description) => wire.with_description(description),
                None => wire,
            }
        })
        .collect();
    wire::SeenRuntimeOptions::new(options, seen.seen_at)
}

/// `model` of `runtime` as a session on it names it.
fn runtime_ref(runtime: AgentRuntime, model: &str) -> ModelRef {
    ModelRef {
        provider: runtime
            .model_provider()
            .expect("only an agent's runtime lists its models here")
            .to_owned(),
        model: model.to_owned(),
    }
}
