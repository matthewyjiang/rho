use rho_protocol::methods::{
    AgentRuntime, ModelChoice, ModelRef, ReasoningLevel, RuntimeInfo, RuntimeModels,
    StartedSessionDefaults,
};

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

fn runtime_label(runtime: AgentRuntime) -> &'static str {
    match runtime {
        AgentRuntime::Rho => "Rho",
        AgentRuntime::ClaudeCli => "Claude Code",
        AgentRuntime::Antigravity => "Antigravity",
        AgentRuntime::Devin => "Devin",
        _ => "Unknown runtime",
    }
}

impl Catalog<'_> {
    pub(super) fn runtime_label(&self, runtime: AgentRuntime) -> String {
        let label = runtime_label(runtime);
        if self
            .runtimes
            .iter()
            .any(|r| r.runtime == runtime && r.preview)
        {
            format!("{label} (preview)")
        } else {
            label.into()
        }
    }

    /// Default first, then rho's models, then each other runnable runtime.
    pub(super) fn options(&self) -> Vec<ModelOption> {
        let mut options = vec![ModelOption {
            runtime: None,
            model: None,
            label: "Default".into(),
        }];
        let rho = self
            .runtimes
            .iter()
            .find(|r| r.runtime == AgentRuntime::Rho);
        if rho.is_none_or(|r| r.unavailable.is_none()) {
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
        }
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
            .filter(|level| *level != ReasoningLevel::Unknown)
            .collect();
        Active {
            label,
            unavailable,
            levels,
        }
    }
}
