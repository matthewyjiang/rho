//! The single listing used by discovery, edits and new sessions. Both lists
//! come from the same observation, without starting an agent.
use crate::{
    acp_runtime::seen_options::SeenOptions,
    agent_runtime::AgentRuntime,
    claude_runtime::models::{offered_models, DEFAULT_MODEL},
    runtime_options,
};
use rho_protocol::{self as wire, ModelChoice, ModelRef};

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
    pub fn offers_model(&self, provider: &str, model: &str) -> Option<bool> {
        if self.runtime.model_provider() != Some(provider) {
            return Some(false);
        }
        match &self.models {
            wire::RuntimeModels::Static { models, .. }
            | wire::RuntimeModels::LastSeen { models, .. } => {
                Some(models.iter().any(|m| m.model.model == model))
            }
            wire::RuntimeModels::Unlisted => None,
            _ => Some(false),
        }
    }

    pub fn option(&self, id: &str) -> Option<&wire::RuntimeOption> {
        self.options
            .as_ref()?
            .options
            .iter()
            .find(|opt| opt.id == id)
    }

    pub fn accepts_saved_option(&self, id: &str, value: &str) -> bool {
        match self.option(id) {
            Some(option) => option.values.iter().any(|v| v.value == value),
            None => {
                runtime_options::person_option(self.runtime, id)
                    && (self.options.is_none()
                        || runtime_options::depends_on_model(self.runtime, id))
            }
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
                    let model = model.unwrap_or(DEFAULT_MODEL);
                    ModelChoice {
                        model: runtime_ref(runtime, model),
                        label: model.to_owned(),
                        reasoning: None,
                    }
                })
                .collect();
            wire::RuntimeModels::Static {
                models,
                default: runtime_ref(runtime, DEFAULT_MODEL),
            }
        }
        AgentRuntime::Antigravity | AgentRuntime::Devin | AgentRuntime::Kiro => {
            let listed = seen.and_then(|seen| seen.models(runtime_options::model_option(runtime)?));
            match listed {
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
    }
}

/// Only the choices offered to a person.
fn options(runtime: AgentRuntime, seen: &SeenOptions) -> wire::SeenRuntimeOptions {
    let options = runtime_options::person_options(runtime, &seen.options)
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
