use std::borrow::Cow;

use rho_protocol::methods::{
    AgentRuntime, ModelChoice, ModelRef, PermissionMode, ReasoningLevel, RuntimeInfo,
    RuntimeModels, StartedSessionDefaults,
};
use rho_providers::reasoning::ReasoningLevel as Level;

use rho_other_agents::agent_runtime::AgentRuntime as Runtime;
use rho_sessions::app::{reasoning_from_wire, reasoning_to_wire, ModelIds};

pub(super) struct Catalog<'a> {
    pub(super) models: Option<&'a [ModelChoice]>,
    /// None until the daemon listed them.
    pub(super) runtimes: Option<&'a [RuntimeInfo]>,
    pub(super) default_model: Option<&'a ModelRef>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ModelOption {
    /// None is rho's own loop, as in StartedSessionDefaults.
    pub(super) runtime: Option<AgentRuntime>,
    pub(super) model: Option<ModelRef>,
    pub(super) label: String,
}

pub(super) struct Active {
    pub(super) label: String,
    pub(super) unavailable: Option<String>,
    /// Empty when the runtime or model sets its own reasoning.
    pub(super) levels: Vec<ReasoningLevel>,
}

/// A chosen runtime and model, and the rows that stand for them. On rho's own
/// loop a floating alias also answers to the id it's listed under.
pub(super) struct Chosen<'a> {
    runtime: AgentRuntime,
    model: Option<&'a ModelRef>,
    ids: Option<ModelIds<'a>>,
}

impl<'a> Chosen<'a> {
    pub(super) fn saved(saved: &'a StartedSessionDefaults) -> Self {
        Self::new(
            saved.runtime.unwrap_or(AgentRuntime::Rho),
            saved.model.as_ref(),
        )
    }

    fn new(runtime: AgentRuntime, model: Option<&'a ModelRef>) -> Self {
        Self {
            runtime,
            model,
            ids: model
                .filter(|_| runtime == AgentRuntime::Rho)
                .map(|m| ModelIds::new(&m.provider, &m.model)),
        }
    }

    pub(super) fn is(&self, runtime: Option<AgentRuntime>, model: Option<&ModelRef>) -> bool {
        runtime.unwrap_or(AgentRuntime::Rho) == self.runtime
            && match (&self.ids, model) {
                (Some(ids), Some(model)) => ids.is(&model.provider, &model.model),
                _ => self.model == model,
            }
    }
}

/// The runtime's name for a person, marked while it's a preview.
pub(super) fn runtime_label(runtime: AgentRuntime) -> Cow<'static, str> {
    Runtime::try_from(runtime).map_or("Unknown runtime".into(), Runtime::display_label)
}

impl Catalog<'_> {
    /// Default first, then rho's models, then each other runnable runtime.
    /// A saved choice that none of them offers leads its runtime's.
    pub(super) fn options(&self, saved: &StartedSessionDefaults) -> Vec<ModelOption> {
        let mut options = vec![ModelOption {
            runtime: None,
            model: None,
            label: "Default".into(),
        }];
        // Rho's own loop runs wherever its daemon does.
        options.extend(
            self.models
                .unwrap_or_default()
                .iter()
                .map(|choice| ModelOption {
                    runtime: None,
                    model: Some(choice.model.clone()),
                    label: choice.label.clone(),
                }),
        );
        for info in self.runtimes.unwrap_or_default() {
            if info.unavailable.is_some()
                || matches!(info.runtime, AgentRuntime::Rho | AgentRuntime::Unknown)
            {
                continue;
            }
            let runtime = Some(info.runtime);
            match self.offered(info) {
                Some(models) => options.extend(models.iter().map(|choice| ModelOption {
                    runtime,
                    model: Some(choice.model.clone()),
                    label: choice.label.clone(),
                })),
                None => options.push(ModelOption {
                    runtime,
                    model: None,
                    label: "Default".into(),
                }),
            }
        }
        let chosen = Chosen::saved(saved);
        if !options
            .iter()
            .any(|o| chosen.is(o.runtime, o.model.as_ref()))
        {
            let runtime = saved.runtime.filter(|r| *r != AgentRuntime::Rho);
            // After rho's own "Default", which has no runtime of its own.
            let at = options
                .iter()
                .skip(1)
                .position(|o| o.runtime == runtime)
                .map_or(options.len(), |i| i + 1);
            options.insert(
                at,
                ModelOption {
                    runtime,
                    model: saved.model.clone(),
                    label: self.active(saved).label,
                },
            );
        }
        options
    }

    /// Whether the chosen runtime takes `mode`, as far as the daemon tells.
    pub(super) fn takes(&self, saved: &StartedSessionDefaults, mode: PermissionMode) -> bool {
        self.info(saved.runtime.unwrap_or(AgentRuntime::Rho))
            .and_then(|r| r.permission_modes.as_ref())
            .is_none_or(|modes| modes.contains(&mode))
    }

    fn info(&self, runtime: AgentRuntime) -> Option<&RuntimeInfo> {
        self.runtimes?.iter().find(|r| r.runtime == runtime)
    }

    fn offered<'a>(&'a self, info: &'a RuntimeInfo) -> Option<&'a [ModelChoice]> {
        match &info.models {
            RuntimeModels::ModelList => self.models,
            RuntimeModels::Static { models, .. } | RuntimeModels::LastSeen { models, .. } => {
                Some(models)
            }
            _ => None,
        }
    }

    pub(super) fn active(&self, saved: &StartedSessionDefaults) -> Active {
        let runtime = saved.runtime.unwrap_or(AgentRuntime::Rho);
        let info = self.info(runtime);
        let (offered, model) = if runtime == AgentRuntime::Rho {
            (self.models, saved.model.as_ref().or(self.default_model))
        } else {
            (info.and_then(|r| self.offered(r)), saved.model.as_ref())
        };
        let chosen = Chosen::new(runtime, model);
        let choice = model.and(offered).and_then(|list| {
            list.iter()
                .find(|c| chosen.is(Some(runtime), Some(&c.model)))
        });
        let label = saved.model.as_ref().map_or_else(
            || "Default".to_owned(),
            |model| {
                choice.map_or_else(
                    || format!("{}/{}", model.provider, model.model),
                    |c| c.label.clone(),
                )
            },
        );
        let unlisted = offered.is_some() && saved.model.is_some() && choice.is_none();
        let unavailable = match (runtime, info) {
            (AgentRuntime::Unknown, _) => Some("Rho can't read the saved runtime.".into()),
            (_, Some(info)) => info.unavailable.as_ref().map(|why| why.reason.clone()),
            (AgentRuntime::Rho, None) => None,
            (_, None) => self
                .runtimes
                .map(|_| format!("{} isn't listed on this machine.", runtime_label(runtime))),
        }
        .or_else(|| unlisted.then(|| "The saved model isn't listed on this machine.".into()));
        let levels = if runtime != AgentRuntime::Rho || unlisted {
            Vec::new()
        } else {
            // Missing metadata means rho picks the nearest supported level. An
            // explicitly empty list means there's no choice to make.
            choice.and_then(|c| c.reasoning.as_ref()).map_or_else(
                || Level::ALL.map(reasoning_to_wire).to_vec(),
                |levels| {
                    levels
                        .iter()
                        .copied()
                        .filter(|level| reasoning_from_wire(*level).is_some())
                        .collect()
                },
            )
        };
        Active {
            label,
            unavailable,
            levels,
        }
    }
}
