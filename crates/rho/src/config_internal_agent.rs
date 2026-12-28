//! Runtime selection model for internal agents: which harness runs an agent,
//! and the settings only that harness understands.
//!
//! The on-disk shape of these selections is read and written by `config_load`.

use std::sync::LazyLock;

use {
    crate::{
        config::{AuthOrigin, ProviderConfigs},
        model_aliases::ModelAliases,
    },
    rho_providers::{
        model::{models_dev, ReasoningCapabilities, ReasoningLevelSet, ReasoningRequestSource},
        reasoning::ReasoningLevel,
        CredentialStore,
    },
};

/// How a decision-model entry, such as the permission screen, asks its model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModelKind {
    /// Over a decision API (System One or OpenAI's Decisions), on a host
    /// that serves decision models.
    Decision,
    /// As a chat model, through the text adapter.
    Text,
}

/// Where an entry's auth came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AuthSource {
    /// The entry names it.
    Entry,
    /// The one chosen for the conversation, on the same provider.
    Conversation,
    /// The provider's default: nobody chose one.
    Provider,
}

impl AuthSource {
    /// Whether someone chose it, so a run keeps it (but see
    /// [`crate::config::auth_to_run`] on a custom host's `none`).
    pub(crate) fn origin(self) -> AuthOrigin {
        match self {
            Self::Entry | Self::Conversation => AuthOrigin::Configured,
            Self::Provider => AuthOrigin::Inferred,
        }
    }
}

/// Provider selection for an internal agent that runs on Rho's own stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RhoInternalAgentModel {
    pub provider: String,
    pub model: String,
    /// The auth profile, which a run reads through [`Self::auth_for`].
    pub auth: String,
    pub(crate) auth_source: AuthSource,
    /// The `kind` key. Only decision-model entries read it; `None` takes the
    /// entry's default.
    pub kind: Option<ModelKind>,
    /// The `allow_threshold_percent` key. Only a decision-model permission
    /// screen reads it; `None` takes the screen's default.
    pub allow_threshold_percent: Option<u8>,
    pub(super) model_alias: Option<String>,
}

impl RhoInternalAgentModel {
    /// The auth a run on `providers` signed in with `store` uses (see
    /// [`crate::config::auth_to_run`]).
    pub(crate) fn auth_for(
        &self,
        providers: &ProviderConfigs,
        store: &dyn CredentialStore,
    ) -> String {
        crate::config::auth_to_run(
            providers,
            &self.provider,
            &self.model,
            &self.auth,
            self.auth_source.origin(),
            store,
        )
    }

    /// The auth the entry names; `None` when it was filled in, so a write
    /// never pins an auth nobody chose.
    pub(crate) fn configured_auth(&self) -> Option<&str> {
        match self.auth_source {
            AuthSource::Entry => Some(&self.auth),
            AuthSource::Conversation | AuthSource::Provider => None,
        }
    }
}

/// Which harness runs an internal agent, together with the settings only that
/// harness understands.
///
/// The runtime axis travels as one value, mirroring `AgentRuntimeSpec`, so a
/// stored selection cannot pair one harness with another harness's model
/// vocabulary or auth.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InternalAgentTarget {
    /// Rho's own provider stack, with an explicit provider, model, and auth.
    Rho(RhoInternalAgentModel),
    /// Claude Code through `claude-agent-acp`, under the user's Claude Code
    /// sign-in. Rho holds no credential for it and resolves no model name.
    ClaudeCli {
        /// Pass-through Claude model. `None` lets Claude Code pick.
        model: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InternalAgentModelConfig {
    pub target: InternalAgentTarget,
    /// Per-agent reasoning override. `None` keeps the agent definition default.
    pub reasoning: Option<ReasoningLevel>,
}

impl InternalAgentModelConfig {
    /// A selection on Rho's own runtime, on an auth someone chose.
    pub fn new(provider: String, model: String, auth: String) -> Self {
        Self::on_rho(provider, model, auth, AuthSource::Entry)
    }

    /// A selection on Rho's own runtime, on an auth from `auth_source`.
    pub(crate) fn on_rho(
        provider: String,
        model: String,
        auth: String,
        auth_source: AuthSource,
    ) -> Self {
        Self {
            target: InternalAgentTarget::Rho(RhoInternalAgentModel {
                provider,
                model,
                auth,
                auth_source,
                kind: None,
                allow_threshold_percent: None,
                model_alias: None,
            }),
            reasoning: None,
        }
    }

    /// A selection that delegates to the Claude Code CLI. `model` is passed
    /// through as the Claude session `model`; `None` lets Claude Code choose.
    pub fn claude_cli(model: Option<String>) -> Self {
        Self {
            target: InternalAgentTarget::ClaudeCli { model },
            reasoning: None,
        }
    }

    /// The Rho provider selection, or `None` when this agent delegates.
    pub fn rho(&self) -> Option<&RhoInternalAgentModel> {
        match &self.target {
            InternalAgentTarget::Rho(model) => Some(model),
            InternalAgentTarget::ClaudeCli { .. } => None,
        }
    }

    /// Reasoning levels this selection can take.
    ///
    /// Rho selections read the model's advertised controls. Claude Code
    /// resolves the model itself and never appears in the models.dev catalog,
    /// so a delegating selection uses Claude's fixed effort ladder instead.
    pub(crate) fn reasoning_capabilities(&self) -> ReasoningCapabilities {
        match &self.target {
            InternalAgentTarget::Rho(rho) => {
                models_dev::current_reasoning_capabilities(&rho.provider, &rho.model)
            }
            InternalAgentTarget::ClaudeCli { .. } => CLAUDE_REASONING_CAPABILITIES.clone(),
        }
    }

    /// Reasoning override to store for this selection when `requested` is
    /// asked for: fitted to the levels the selection takes, and `None` when it
    /// takes none or nothing was asked.
    pub(crate) fn fit_reasoning(
        &self,
        requested: Option<ReasoningLevel>,
    ) -> Option<ReasoningLevel> {
        let capabilities = self.reasoning_capabilities();
        if capabilities == ReasoningCapabilities::NotConfigurable {
            return None;
        }
        capabilities
            .resolve(requested?, ReasoningRequestSource::PersistedOrDefault)
            .effective()
    }

    /// How the selection reads on a status line, badge, or picker row.
    ///
    /// Both runtimes render as `<source>/<model>` so one row format covers the
    /// whole list.
    pub fn display_reference(&self) -> String {
        match &self.target {
            InternalAgentTarget::Rho(selection) => {
                rho_providers::provider::model_reference(&selection.provider, &selection.model)
            }
            InternalAgentTarget::ClaudeCli { model } => rho_providers::provider::model_reference(
                crate::claude_runtime::models::CLAUDE_CODE_SOURCE_LABEL,
                model
                    .as_deref()
                    .unwrap_or(crate::claude_runtime::models::CLAUDE_DEFAULT_MODEL_BADGE),
            ),
        }
    }

    /// The Rho selection, for assertions that only make sense on Rho's stack.
    #[cfg(test)]
    pub fn expect_rho(&self) -> &RhoInternalAgentModel {
        self.rho().expect("selection runs on the rho runtime")
    }

    /// The Rho selection for mutation in tests.
    #[cfg(test)]
    pub fn expect_rho_mut(&mut self) -> &mut RhoInternalAgentModel {
        match &mut self.target {
            InternalAgentTarget::Rho(model) => model,
            InternalAgentTarget::ClaudeCli { .. } => {
                panic!("selection runs on the rho runtime")
            }
        }
    }

    pub(super) fn current_alias<'a>(&'a self, aliases: &'a ModelAliases) -> Option<&'a str> {
        let selection = self.rho()?;
        let name = selection.model_alias.as_deref()?;
        let target = aliases.get(name)?;
        (target.model == selection.model
            && target.provider.as_deref().unwrap_or(&selection.provider) == selection.provider)
            .then_some(name)
    }
}

/// Claude effort for a Rho `reasoning:` level. Claude accepts `low`,
/// `medium`, `high`, `xhigh`, and `max`; `off` and `minimal` have none.
pub(crate) fn claude_effort(level: ReasoningLevel) -> Option<&'static str> {
    match level {
        ReasoningLevel::Off | ReasoningLevel::Minimal => None,
        ReasoningLevel::Low => Some("low"),
        ReasoningLevel::Medium => Some("medium"),
        ReasoningLevel::High => Some("high"),
        ReasoningLevel::Xhigh => Some("xhigh"),
        ReasoningLevel::Max => Some("max"),
    }
}

/// Reasoning levels a Claude run can actually be asked for, derived from
/// [`claude_effort`] so the mapping is stated once.
pub(crate) static CLAUDE_EFFORT_LEVELS: LazyLock<ReasoningLevelSet> = LazyLock::new(|| {
    ReasoningLevelSet::new(
        ReasoningLevel::ALL
            .into_iter()
            .filter(|level| claude_effort(*level).is_some())
            .collect(),
    )
});

/// Claude's fixed effort ladder as selection capabilities. Built once:
/// picker render paths ask for this on every frame.
static CLAUDE_REASONING_CAPABILITIES: LazyLock<ReasoningCapabilities> =
    LazyLock::new(|| ReasoningCapabilities::Levels(CLAUDE_EFFORT_LEVELS.clone()));

/// Whether every request to `provider`, as a config or a client names it,
/// comes with xAI's own search of X, whatever tools the session has.
pub(crate) fn searches_x(provider: &str) -> bool {
    let provider = provider.trim();
    let renamed = rho_providers::provider::legacy_provider_alias(provider);
    renamed.map_or(provider, |(provider, _)| provider) == "xai"
}

impl super::Config {
    /// Has the session's own model write its summaries rather than one of
    /// xAI, which searches X as it does: for a session that answers in a
    /// Discord channel.
    pub(crate) fn drop_xai_summarizer(&mut self) {
        let id = crate::agent::COMPACTION_AGENT_ID;
        let rho = self.internal_agent_model(id).and_then(|model| model.rho());
        if rho.is_some_and(|model| searches_x(&model.provider)) {
            self.clear_internal_agent_model(id);
        }
    }
}
