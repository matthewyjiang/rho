use rho_script::language::{Effort, EffortField};

use crate::{
    model::{
        models_dev::ReasoningControl, ModelMetadata, ReasoningCapabilities, ReasoningLevelSet,
        ReasoningRequestSource,
    },
    protocol::openai_chat::{HiddenReasoningRisk, OpenAiReasoning},
    provider::{DeclaredThinking, ThinkingLevels, UnknownEffortPolicy},
    reasoning::ReasoningLevel,
};

use crate::openai_compatible_dialect::OpenAiCompatibleDialect;
use serde_json::{Map, Value};

#[cfg(test)]
#[path = "reasoning_catalog_tests.rs"]
mod catalog_tests;

/// Wire controls and accounting policy from the same per-request decision.
pub(super) struct ReasoningDecision {
    pub(super) reasoning: Option<OpenAiReasoning>,
    pub(super) reasoning_effort: Option<String>,
    /// What a provider file adds for the level.
    pub(super) declared: Option<&'static Map<String, Value>>,
    pub(super) hidden_reasoning_risk: HiddenReasoningRisk,
}

impl Default for ReasoningDecision {
    fn default() -> Self {
        Self {
            reasoning: None,
            reasoning_effort: None,
            declared: None,
            hidden_reasoning_risk: HiddenReasoningRisk::Unlikely,
        }
    }
}

/// Per-dialect reasoning policy, paired with the profile that dialect needs.
///
/// Construction is keyed by [`OpenAiCompatibleDialect`], so a provider can
/// never hold a profile that does not match its dialect.
pub(super) enum DialectReasoning {
    /// Metadata-driven `reasoning_effort` for Ollama Cloud, Mistral, and other
    /// Standard dialect hosts. Ollama auto-enables thinking when the field is
    /// omitted, so Off must serialize as `"none"`.
    Standard(EffortProfile),
    /// The level picks the request fields a provider file lists for it.
    Declared(&'static ThinkingLevels),
    /// Catalog-driven effort inside a `reasoning` object.
    Object(EffortProfile),
    /// `reasoning_effort`, as a provider file describes it.
    Effort {
        profile: EffortProfile,
        config: &'static Effort,
    },
}

impl DialectReasoning {
    pub(super) fn new(
        dialect: OpenAiCompatibleDialect,
        provider: &'static str,
        model: &str,
    ) -> Self {
        let metadata = || crate::model::models_dev::current_model_metadata(provider, model);
        match dialect {
            OpenAiCompatibleDialect::Declared {
                thinking: Some(DeclaredThinking::Levels(levels)),
                ..
            } => Self::Declared(levels),
            OpenAiCompatibleDialect::Declared {
                thinking: Some(DeclaredThinking::Effort(effort)),
                ..
            } => {
                let profile = if effort.sends_unknown(model) {
                    EffortProfile::send_when_unknown(metadata())
                } else {
                    EffortProfile::omit_when_unknown(metadata())
                };
                match effort.field {
                    EffortField::ReasoningEffort => Self::Effort {
                        profile,
                        config: effort,
                    },
                    EffortField::ReasoningObject => Self::Object(profile),
                }
            }
            OpenAiCompatibleDialect::Standard
            | OpenAiCompatibleDialect::Custom
            | OpenAiCompatibleDialect::Declared { .. }
            | OpenAiCompatibleDialect::Mistral => {
                Self::Standard(standard_effort_profile(provider, metadata()))
            }
        }
    }

    pub(super) fn resolve(&self, reasoning: ReasoningLevel) -> ReasoningDecision {
        match self {
            Self::Standard(profile) => {
                let resolved = profile.resolve(reasoning);
                ReasoningDecision {
                    reasoning_effort: resolved.effort().map(str::to_string),
                    hidden_reasoning_risk: resolved.hidden_reasoning_risk(),
                    ..Default::default()
                }
            }
            Self::Declared(levels) => {
                let level = EffortProfile::constrained(levels.keys().copied()).effective(reasoning);
                ReasoningDecision {
                    declared: level.and_then(|level| levels.get(&level)),
                    hidden_reasoning_risk: match level {
                        None | Some(ReasoningLevel::Off) => HiddenReasoningRisk::Unlikely,
                        Some(_) => HiddenReasoningRisk::Possible,
                    },
                    ..Default::default()
                }
            }
            Self::Object(profile) => {
                let resolved = profile.resolve(reasoning);
                ReasoningDecision {
                    reasoning: match resolved {
                        ResolvedEffort::Omitted => None,
                        ResolvedEffort::ToggleOn => {
                            Some(OpenAiReasoning::Enabled { enabled: true })
                        }
                        ResolvedEffort::Named(level) => Some(OpenAiReasoning::Effort {
                            effort: effort_or_none(level).to_string(),
                        }),
                    },
                    hidden_reasoning_risk: resolved.hidden_reasoning_risk(),
                    ..Default::default()
                }
            }
            Self::Effort { profile, config } => {
                let off_as_none = config.off_as_none || profile.lists_none();
                let level = profile
                    .effective(reasoning)
                    .filter(|level| *level != ReasoningLevel::Off || off_as_none);
                ReasoningDecision {
                    reasoning_effort: level.map(|level| effort_or_none(level).to_string()),
                    hidden_reasoning_risk: match level {
                        None | Some(ReasoningLevel::Off) => HiddenReasoningRisk::Unlikely,
                        Some(_) => HiddenReasoningRisk::Possible,
                    },
                    ..Default::default()
                }
            }
        }
    }
}

/// Standard-dialect hosts take unknown-model effort from the descriptor.
/// Ollama constrains to the server's vocabulary; config-defined hosts send the
/// requested level so thinking can be turned off.
fn standard_effort_profile(
    provider: &'static str,
    metadata: Option<ModelMetadata>,
) -> EffortProfile {
    let Some(descriptor) = crate::provider::provider_descriptor(provider)
        .or_else(|| crate::provider::interned_custom_openai_compatible_provider(provider))
    else {
        return EffortProfile::omit_when_unknown(metadata);
    };
    match descriptor.unknown_effort() {
        UnknownEffortPolicy::Omit => EffortProfile::omit_when_unknown(metadata),
        UnknownEffortPolicy::SendRequested => EffortProfile::send_when_unknown(metadata),
        UnknownEffortPolicy::Constrain(levels) if metadata.is_none() => {
            EffortProfile::constrained(levels.iter().copied())
        }
        UnknownEffortPolicy::Constrain(_) => EffortProfile::send_when_unknown(metadata),
    }
}

/// Metadata-driven effort selection for dialects that speak level names on the
/// wire, with an explicit policy for models whose capabilities are unknown.
pub(super) struct EffortProfile {
    capabilities: ReasoningCapabilities,
    when_unknown: UnknownCapabilities,
    control: ReasoningControl,
}

/// What to serialize when a model's reasoning capabilities are unknown.
enum UnknownCapabilities {
    /// Omit the field so the host applies its own default.
    Omit,
    /// Send the requested level unchanged.
    SendRequested,
}

/// Preserve toggle-on intent even when the dialect enables it without an effort.
#[derive(Clone, Copy)]
enum ResolvedEffort {
    Omitted,
    ToggleOn,
    Named(ReasoningLevel),
}

impl ResolvedEffort {
    fn effort(self) -> Option<&'static str> {
        match self {
            Self::Omitted | Self::ToggleOn => None,
            Self::Named(level) => Some(effort_or_none(level)),
        }
    }

    fn hidden_reasoning_risk(self) -> HiddenReasoningRisk {
        match self {
            Self::Omitted | Self::Named(ReasoningLevel::Off) => HiddenReasoningRisk::Unlikely,
            Self::ToggleOn | Self::Named(_) => HiddenReasoningRisk::Possible,
        }
    }
}

impl EffortProfile {
    pub(super) fn omit_when_unknown(metadata: Option<ModelMetadata>) -> Self {
        Self::from_metadata(metadata, UnknownCapabilities::Omit)
    }

    pub(super) fn send_when_unknown(metadata: Option<ModelMetadata>) -> Self {
        Self::from_metadata(metadata, UnknownCapabilities::SendRequested)
    }

    fn constrained(levels: impl IntoIterator<Item = ReasoningLevel>) -> Self {
        Self {
            capabilities: ReasoningCapabilities::Levels(ReasoningLevelSet::new(
                levels.into_iter().collect(),
            )),
            when_unknown: UnknownCapabilities::Omit,
            control: ReasoningControl::Effort,
        }
    }

    fn from_metadata(metadata: Option<ModelMetadata>, when_unknown: UnknownCapabilities) -> Self {
        Self {
            control: metadata
                .as_ref()
                .map_or(ReasoningControl::Effort, |metadata| {
                    metadata.reasoning_control
                }),
            capabilities: metadata
                .map(|metadata| metadata.reasoning_capabilities())
                .unwrap_or_default(),
            when_unknown,
        }
    }

    #[cfg(test)]
    pub(super) fn levels(levels: impl IntoIterator<Item = ReasoningLevel>) -> Self {
        Self::constrained(levels)
    }

    #[cfg(test)]
    pub(super) fn not_configurable() -> Self {
        Self {
            capabilities: ReasoningCapabilities::NotConfigurable,
            when_unknown: UnknownCapabilities::Omit,
            control: ReasoningControl::Effort,
        }
    }

    fn resolve(&self, requested: ReasoningLevel) -> ResolvedEffort {
        let Some(effective) = self.effective(requested) else {
            return ResolvedEffort::Omitted;
        };
        match (self.control, effective) {
            // Toggle-on has no named effort; each dialect enables its default.
            (ReasoningControl::Toggle, ReasoningLevel::Off) => {
                ResolvedEffort::Named(ReasoningLevel::Off)
            }
            (ReasoningControl::Toggle, _) => ResolvedEffort::ToggleOn,
            (ReasoningControl::Effort, _) => ResolvedEffort::Named(effective),
        }
    }

    /// Whether models.dev lists `none` among the model's levels.
    fn lists_none(&self) -> bool {
        self.control == ReasoningControl::Effort
            && matches!(&self.capabilities, ReasoningCapabilities::Levels(levels)
                if levels.levels().contains(&ReasoningLevel::Off))
    }

    fn effective(&self, requested: ReasoningLevel) -> Option<ReasoningLevel> {
        match &self.capabilities {
            ReasoningCapabilities::NotConfigurable => None,
            ReasoningCapabilities::Unknown => match self.when_unknown {
                UnknownCapabilities::Omit => None,
                UnknownCapabilities::SendRequested => Some(requested),
            },
            ReasoningCapabilities::Levels(_) => self
                .capabilities
                .resolve(requested, ReasoningRequestSource::PersistedOrDefault)
                .effective(),
        }
    }
}

fn effort_or_none(reasoning: ReasoningLevel) -> &'static str {
    reasoning.effort().unwrap_or("none")
}
