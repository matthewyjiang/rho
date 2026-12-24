use std::borrow::Cow;

use rho_protocol::methods::{
    AgentRuntime, ModelChoice, ModelRef, PermissionMode, ReasoningLevel, RuntimeInfo,
    RuntimeModels, StartedSessionDefaults,
};

use crate::{agent::AgentRuntime as Runtime, app::reasoning_from_wire};

pub(super) struct Catalog<'a> {
    pub(super) models: Option<&'a [ModelChoice]>,
    pub(super) runtimes: &'a [RuntimeInfo],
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

/// The runtime's name for a person, marked while it's a preview.
pub(super) fn runtime_label(runtime: AgentRuntime) -> Cow<'static, str> {
    Runtime::try_from(runtime).map_or("Unknown runtime".into(), Runtime::display_label)
}

impl Catalog<'_> {
    /// Default first, then rho's models, then each other runnable runtime.
    pub(super) fn options(&self) -> Vec<ModelOption> {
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
        for info in self.runtimes {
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
        options
    }

    /// Whether the chosen runtime takes `mode`, as far as the daemon tells.
    pub(super) fn takes(&self, saved: &StartedSessionDefaults, mode: PermissionMode) -> bool {
        let runtime = saved.runtime.unwrap_or(AgentRuntime::Rho);
        self.runtimes
            .iter()
            .find(|r| r.runtime == runtime)
            .and_then(|r| r.permission_modes.as_ref())
            .is_none_or(|modes| modes.contains(&mode))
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
        let info = self.runtimes.iter().find(|r| r.runtime == runtime);
        let offered = if runtime == AgentRuntime::Rho {
            self.models
        } else {
            info.and_then(|r| self.offered(r))
        };
        let model = if runtime == AgentRuntime::Rho {
            saved.model.as_ref().or(self.default_model)
        } else {
            saved.model.as_ref()
        };
        let choice = model.and_then(|model| {
            let list = offered?;
            if runtime != AgentRuntime::Rho {
                return list.iter().find(|c| c.model == *model);
            }
            let ids = crate::app::ModelIds::new(&model.provider, &model.model);
            list.iter()
                .find(|c| ids.is(&c.model.provider, &c.model.model))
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
        let unavailable = match (runtime, info) {
            (AgentRuntime::Unknown, _) => Some("Rho can't read the saved runtime.".into()),
            (_, Some(info)) => info.unavailable.clone(),
            (AgentRuntime::Rho, None) => None,
            (_, None) => Some(format!(
                "{} isn't listed on this machine.",
                runtime_label(runtime)
            )),
        }
        .or_else(|| {
            (offered.is_some() && saved.model.is_some() && choice.is_none())
                .then(|| "The saved model isn't listed on this machine.".into())
        });
        if runtime != AgentRuntime::Rho || (model.is_some() && choice.is_none()) {
            return Active {
                label,
                unavailable,
                levels: Vec::new(),
            };
        }

        // Missing metadata means rho picks the nearest supported level. An
        // explicitly empty list means there's no choice to make.
        let levels = choice
            .and_then(|c| c.reasoning.as_deref())
            .unwrap_or(&[
                ReasoningLevel::Off,
                ReasoningLevel::Minimal,
                ReasoningLevel::Low,
                ReasoningLevel::Medium,
                ReasoningLevel::High,
                ReasoningLevel::Xhigh,
                ReasoningLevel::Max,
            ])
            .iter()
            .copied()
            .filter(|level| reasoning_from_wire(*level).is_some())
            .collect();
        Active {
            label,
            unavailable,
            levels,
        }
    }
}
