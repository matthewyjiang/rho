use std::{
    collections::BTreeMap,
    num::NonZeroUsize,
    sync::{Arc, RwLock},
};

use rho_protocol::{SettingEntry, SettingKey};
use serde::{Serialize, Serializer};

#[path = "diagnostics_compaction.rs"]
mod compaction;
pub(crate) use compaction::{CompactionContext, CompactionDiagnostics};

#[path = "diagnostics_settings.rs"]
mod settings;

use crate::compaction_metrics::{CompactionMetrics, CompactionRecord, ToolFingerprint};

use {
    crate::compaction::CompactionConfig, crate::config::Config, rho_providers::model::ContextUsage,
    rho_providers::reasoning::ReasoningLevel,
};

/// Actions the `rho` tool advertises. All but [`AGENTS_ACTION`] read the
/// [`RuntimeDiagnostics`] snapshot.
pub(crate) const ACTIONS: &[&str] = &[
    "info",
    "context",
    "compaction",
    "prompt_sources",
    "tools",
    "hooks",
    "config",
    SETTINGS_ACTION,
    AGENTS_ACTION,
];

/// Full agent settings schema paired with live values, optionally filtered by
/// category or search query.
pub(crate) const SETTINGS_ACTION: &str = "settings";

/// Rediscovers agent definitions from disk for the session workspace, so the
/// `rho` tool answers it with the workspace instead of the snapshot.
pub(crate) const AGENTS_ACTION: &str = "agents";

pub(crate) fn supports_action(action: &str) -> bool {
    ACTIONS.contains(&action)
}

pub(crate) fn unsupported_action_error(action: &str) -> String {
    format!(
        "unknown rho diagnostics action '{action}'; expected one of: {}",
        ACTIONS.join(", ")
    )
}

#[cfg(any(test, feature = "test-support"))]
pub fn test_diagnostics(provider: &str, model: &str) -> RuntimeDiagnostics {
    RuntimeDiagnostics::new(
        &Config::with_model(
            provider,
            model,
            crate::config::provider_default_auth(provider),
        ),
        crate::usage::Ledger::Disabled,
    )
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RuntimeIdentity {
    pub rho_version: String,
    pub provider: String,
    pub model: String,
    pub reasoning: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_fingerprint: Option<String>,
}

impl RuntimeIdentity {
    pub fn new(provider: &str, model: &str, reasoning: ReasoningLevel) -> Self {
        Self {
            rho_version: env!("RHO_APP_VERSION").into(),
            provider: provider.into(),
            model: model.into(),
            reasoning: reasoning.to_string(),
            agent_id: None,
            agent_fingerprint: None,
        }
    }

    fn run_on(&mut self, provider: &str, model: &str, reasoning: ReasoningLevel) {
        self.provider = provider.into();
        self.model = model.into();
        self.reasoning = reasoning.to_string();
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SanitizedConfig {
    pub max_output_bytes: usize,
    pub auto_compact: bool,
    #[serde(serialize_with = "own_or_automatic")]
    pub compact_threshold_percent: Option<u8>,
    #[serde(serialize_with = "own_or_automatic")]
    pub compact_target_percent: Option<u8>,
    pub web_search_mode: String,
    pub web_search_backend: String,
    pub xai_image_generation: bool,
    pub edit_tool: String,
    pub enable_subagents: bool,
    /// `None`, for no cap, serializes as the config file spells it.
    #[serde(serialize_with = "cap_or_unlimited")]
    pub agent_concurrency: Option<NonZeroUsize>,
    pub advisor_mode: bool,
    pub codemode_mode: String,
    pub rtk: bool,
    pub source: String,
}

fn cap_or_unlimited<S: Serializer>(
    cap: &Option<NonZeroUsize>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match cap {
        Some(cap) => cap.serialize(serializer),
        None => serializer.serialize_str(rho_protocol::SettingValue::UNLIMITED),
    }
}

fn own_or_automatic<S: Serializer>(percent: &Option<u8>, serializer: S) -> Result<S::Ok, S::Error> {
    match percent {
        Some(percent) => percent.serialize(serializer),
        None => serializer.serialize_str("automatic"),
    }
}

impl From<&Config> for SanitizedConfig {
    fn from(config: &Config) -> Self {
        let compaction = config.compaction_levels().own();
        Self {
            max_output_bytes: config.max_output_bytes,
            auto_compact: config.auto_compact,
            compact_threshold_percent: compaction.map(|percents| percents.threshold),
            compact_target_percent: compaction.map(|percents| percents.target),
            web_search_mode: config.web_search.mode.as_str().into(),
            web_search_backend: config.web_search.backend.as_str().into(),
            xai_image_generation: config.xai_image_generation,
            edit_tool: config.edit_tool.as_str().into(),
            enable_subagents: config.enable_subagents,
            agent_concurrency: config.agent_concurrency,
            advisor_mode: config.advisor_mode,
            codemode_mode: config.codemode.mode.as_str().into(),
            rtk: config.rtk,
            source: "live values used by this process; restart-only settings may differ from saved config"
                .into(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
struct RuntimeState {
    identity: RuntimeIdentity,
    context: Option<ContextUsage>,
    compaction: Option<CompactionDiagnostics>,
    /// Latest compaction record, kept apart so context refreshes do not drop it.
    #[serde(skip)]
    compaction_metrics: CompactionMetrics,
    prompt_sources: Vec<crate::prompt::PromptSource>,
    tools: Vec<String>,
    config: SanitizedConfig,
    /// Live setting values from `config_wire::agent_values`.
    #[serde(skip)]
    settings: BTreeMap<SettingKey, SettingEntry>,
    /// Live hook state, absent until a session installs a hook runtime.
    #[serde(skip)]
    hooks: Option<crate::hooks::HookInspector>,
}

impl RuntimeState {
    /// Context refreshes rebuild `compaction`; the record lives apart and is
    /// joined only on read so it has one source of truth.
    fn compaction_with_metrics(&self) -> Option<CompactionDiagnostics> {
        self.compaction.clone().map(|mut compaction| {
            compaction.last_compaction = self.compaction_metrics.last().cloned();
            compaction
        })
    }
}

#[derive(Clone, Debug)]
pub struct RuntimeDiagnostics {
    ledger: crate::usage::Ledger,
    state: Arc<RwLock<RuntimeState>>,
}

impl RuntimeDiagnostics {
    pub fn new(config: &Config, ledger: crate::usage::Ledger) -> Self {
        Self {
            ledger,
            state: Arc::new(RwLock::new(RuntimeState {
                identity: {
                    // Diagnostics name no model while none is set up.
                    let (provider, model) = config
                        .conversation_model
                        .as_ref()
                        .map_or(("", ""), |chosen| (&*chosen.provider, &*chosen.model));
                    RuntimeIdentity::new(provider, model, config.reasoning)
                },
                context: None,
                compaction: None,
                compaction_metrics: CompactionMetrics::default(),
                prompt_sources: Vec::new(),
                tools: Vec::new(),
                config: config.into(),
                settings: settings::snapshot(config),
                hooks: None,
            })),
        }
    }

    pub fn identity(&self) -> RuntimeIdentity {
        self.read().identity.clone()
    }

    /// Moves `info` to another model and starts its records fresh: drops the
    /// context and compaction diagnostics and saves an unfinished compaction
    /// follow-up. [`Self::record_running_on`] keeps them.
    pub fn update_identity(&self, provider: &str, model: &str, reasoning: ReasoningLevel) {
        let mut state = self.write();
        state.identity.run_on(provider, model, reasoning);
        state.context = None;
        state.compaction = None;
        let unfinished = std::mem::take(&mut state.compaction_metrics).take_unfinished();
        drop(state);
        crate::usage::save_compaction(self.ledger, unfinished);
    }

    /// Records the model and reasoning level the session's turns run on,
    /// which `info` reports. A session calls it whenever either changes,
    /// keeping its context and compaction records.
    pub(crate) fn record_running_on(&self, provider: &str, model: &str, reasoning: ReasoningLevel) {
        self.write().identity.run_on(provider, model, reasoning);
    }

    pub fn update_agent(&self, id: &str, fingerprint: &str) {
        let mut state = self.write();
        state.identity.agent_id = Some(id.to_string());
        state.identity.agent_fingerprint = Some(fingerprint.to_string());
    }

    pub fn record_context(&self, context: ContextUsage) {
        self.write().context = Some(context);
    }

    /// Records one compactor call and saves it to the usage ledger.
    /// Compactors call this, so it covers automatic, manual, and
    /// overflow-recovery compactions alike, whether they succeed or fail.
    /// `removed` identifies the tool calls whose results the replacement drops.
    pub(crate) fn record_compaction(
        &self,
        record: CompactionRecord,
        removed: std::collections::HashSet<ToolFingerprint>,
    ) {
        let saved = record.clone();
        let superseded = self.write().compaction_metrics.record(record, removed);
        crate::usage::save_compaction(self.ledger, superseded);
        crate::usage::save_compaction(self.ledger, Some(saved));
    }

    /// The latest compactor call's record.
    pub(crate) fn last_compaction(&self) -> Option<CompactionRecord> {
        self.read().compaction_metrics.last().cloned()
    }

    /// Feeds one of the session's run events to the latest compaction's
    /// follow-up (see [`CompactionMetrics::observe_run_event`]).
    pub(crate) fn observe_run_event(&self, event: &rho_sdk::RunEvent) {
        let finished = self.write().compaction_metrics.observe_run_event(event);
        crate::usage::save_compaction(self.ledger, finished);
    }

    /// The latest compactor result is committed outside a run, as `/compact`
    /// commits it; start its follow-up.
    pub(crate) fn compaction_committed(&self) {
        self.write().compaction_metrics.committed();
    }

    /// Feeds the latest provider-reported prompt size to the follow-up.
    pub(crate) fn observe_prompt_tokens(&self, tokens: Option<u64>) {
        let finished = self
            .write()
            .compaction_metrics
            .observe_prompt_tokens(tokens);
        crate::usage::save_compaction(self.ledger, finished);
    }

    /// Ends a follow-up still in progress and saves its partial numbers,
    /// because what comes next no longer follows that compaction: the
    /// conversation moved to another node, or the model changed.
    pub(crate) fn end_compaction_follow_up(&self) {
        let unfinished = self.write().compaction_metrics.take_unfinished();
        crate::usage::save_compaction(self.ledger, unfinished);
    }

    /// [`Self::end_compaction_follow_up`] for a session that is closing:
    /// returns once the save is written, since the process may exit next.
    pub(crate) async fn flush_unfinished_compaction(&self) {
        let unfinished = self.write().compaction_metrics.take_unfinished();
        crate::usage::save_compaction_and_wait(self.ledger, unfinished).await;
    }

    pub fn update_compaction_config(&self, config: &CompactionConfig) {
        let mut state = self.write();
        state.config.auto_compact = config.auto_compact;
        let levels = config.levels.own();
        state.config.compact_threshold_percent = levels.map(|percents| percents.threshold);
        state.config.compact_target_percent = levels.map(|percents| percents.target);
        settings::update_compaction(&mut state.settings, config);
    }

    pub fn update_prompt_sources(&self, sources: Vec<crate::prompt::PromptSource>) {
        self.write().prompt_sources = sources;
    }

    pub(crate) fn prompt_sources(&self) -> Vec<crate::prompt::PromptSource> {
        self.read().prompt_sources.clone()
    }

    /// Publishes the hook runtime so `rho(action="hooks")` can read live state.
    pub fn attach_hooks(&self, hooks: &crate::hooks::HookPipeline) {
        self.write().hooks = Some(crate::hooks::HookInspector::new(hooks));
    }

    pub fn update_tools(&self, tools: &[rho_tools::tool::ToolSpec]) {
        let mut tools = tools
            .iter()
            .map(|tool| tool.name.clone())
            .collect::<Vec<_>>();
        tools.sort();
        self.write().tools = tools;
    }

    pub fn settings_report(
        &self,
        category: Option<&str>,
        query: Option<&str>,
    ) -> Result<String, String> {
        let state = self.read();
        settings::render(&state.settings, category, query)
    }

    pub fn response(&self, action: &str) -> Result<String, String> {
        if action == SETTINGS_ACTION {
            return self.settings_report(None, None);
        }
        let state = self.read();
        let value = match action {
            "info" => serde_json::to_value(&state.identity),
            "context" => serde_json::to_value(&state.context),
            "compaction" => serde_json::to_value(state.compaction_with_metrics()),
            "prompt_sources" => serde_json::to_value(&state.prompt_sources),
            "tools" => serde_json::to_value(&state.tools),
            "config" => serde_json::to_value(&state.config),
            "hooks" => serde_json::to_value(
                state
                    .hooks
                    .as_ref()
                    .map(crate::hooks::HookInspector::report)
                    .unwrap_or_else(|| crate::hooks::HookSnapshot::disabled().report()),
            ),
            _ => return Err(unsupported_action_error(action)),
        }
        .map_err(|error| error.to_string())?;
        serde_json::to_string_pretty(&value).map_err(|error| error.to_string())
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, RuntimeState> {
        self.state.read().unwrap_or_else(|error| error.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, RuntimeState> {
        self.state
            .write()
            .unwrap_or_else(|error| error.into_inner())
    }
}

#[cfg(test)]
#[path = "diagnostics_tests.rs"]
mod tests;
