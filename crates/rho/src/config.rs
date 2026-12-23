use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fmt,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    str::FromStr,
};

use {
    crate::compaction::CompactionConfig, crate::model_aliases::ModelAliases, crate::paths,
    crate::permission::PermissionMode, crate::tools::mcp::config::McpConfig,
    rho_providers::credentials::CredentialStoreBackend, rho_providers::model::catalog,
    rho_providers::provider, rho_providers::reasoning::ReasoningLevel,
};

#[path = "provider_config.rs"]
mod provider_config;
pub(crate) use provider_config::ensure_serves_chat;

#[path = "config_auth.rs"]
mod auth;
pub(crate) use auth::{provider_auth_with_credentials, settled_inferred_auth, AuthOrigin};

#[path = "config_conversation_model.rs"]
mod conversation_model;
pub use conversation_model::ConversationModel;
pub(crate) use conversation_model::ModelRequired;

#[path = "config_streaming.rs"]
mod streaming;
pub use streaming::StreamingMode;

#[path = "config_icons.rs"]
mod icons;
pub use icons::IconMode;

#[path = "config_internal_agent.rs"]
mod internal_agent;
pub use internal_agent::{
    InternalAgentModelConfig, InternalAgentTarget, ModelKind, RhoInternalAgentModel,
};

#[path = "config_document.rs"]
mod document;
pub(crate) use document::ConfigDocument;

#[path = "config_entries.rs"]
pub(crate) mod entries;

#[path = "config_forges.rs"]
mod forges;
pub(crate) use forges::{AdapterConfig, ForgeConfig, ForgeHost, ForgeProgram, ForgesConfig};

#[path = "config_mcp_servers.rs"]
mod mcp_servers;
pub(crate) use mcp_servers::{
    apply_mcp_changes, mcp_secret, mcp_server, mcp_server_entries, mcp_server_from_json,
    mcp_servers_revision, restore_mcp_servers, SealedValues,
};

#[path = "config_tables.rs"]
mod tables;
pub(crate) use entries::ChangeError;
pub(crate) use tables::{apply_table_changes, read_table, table_revision, EditableTable};

#[path = "config_setting.rs"]
mod setting;
pub(crate) use setting::{
    any_value, load_settings, unknown_keys, AnySetting, Apply, ConfigError, IntegerSpec, Setting,
    SettingMeta,
};

#[path = "config_registry.rs"]
mod registry;

#[path = "config_wire.rs"]
mod wire;
#[cfg(test)]
pub(crate) use wire::default_fits_kind;
pub(crate) use wire::{
    agent_revision, agent_schema, agent_values, apply_agent_changes, apply_config_edit,
    client_specs_problem, internal_agent_selection, set_internal_agent_override, spec_values,
    write_changes,
};

#[path = "config_migrate_2x.rs"]
mod migrate_2x;

#[path = "config_upgrade_2x.rs"]
mod upgrade_2x;
pub(crate) use upgrade_2x::upgrade_2x;

#[path = "config_upgrade_2x_note.rs"]
mod upgrade_2x_note;
pub(crate) use upgrade_2x_note::take_upgrade_note;

/// What a settings file's text says of the permission mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileMode {
    /// It does not parse.
    Unreadable,
    /// Nothing, so sessions open in the default mode.
    Unset,
    /// It names the default mode.
    Default,
    /// It names another one, all of which are stricter.
    Stricter,
}

pub(crate) fn permission_mode_in(text: &[u8]) -> FileMode {
    let doc = std::str::from_utf8(text).ok().map(ConfigDocument::parse);
    let Some(Ok(doc)) = doc else {
        return FileMode::Unreadable;
    };
    match doc.get("behavior.permission_mode") {
        None => FileMode::Unset,
        Some(mode) if mode.as_str() == Some(PermissionMode::default().as_str()) => {
            FileMode::Default
        }
        Some(_) => FileMode::Stricter,
    }
}

/// `runtime` value that selects the Claude Code CLI for an internal agent.
/// Matches the agent frontmatter vocabulary (`runtime: claude-cli`).
pub(crate) const CLAUDE_CLI_RUNTIME_KEY: &str = "claude-cli";
pub(crate) const RHO_RUNTIME_KEY: &str = "rho";

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectiveModelConfig {
    pub provider: String,
    pub model: String,
    pub auth: String,
    pub source: EffectiveModelSource,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectiveModelSource {
    Conversation,
    Override,
}

/// Non-fatal issue found while loading config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ConfigWarning {
    Normalized {
        key: &'static str,
        /// Whose value it was, never the value: a log gets this too.
        from: String,
        to: String,
    },
    /// A `[providers.custom.<name>]` table for the same host as a built-in
    /// provider that later took its name. The built-in serves it now, so the
    /// table is skipped.
    ShadowedCustomProvider { name: String },
}

impl ConfigWarning {
    pub(crate) fn message(&self) -> String {
        match self {
            Self::Normalized { key, from, to } => {
                format!("config `{key}` value {from} is unsupported; using {to}")
            }
            Self::ShadowedCustomProvider { name } => format!(
                "config `providers.custom.{name}` is ignored: {name} is now a built-in provider; remove the table"
            ),
        }
    }
}

#[path = "config_web_search.rs"]
mod web_search;
#[cfg(test)]
pub(crate) use web_search::OPENAI_CODEX_RESPONSES_URL;
pub(crate) use web_search::{parse_search_endpoint_url, web_search_route};
pub use web_search::{
    ExaSearchConnection, OpenAiSearchConnection, SearchBackend, WebSearchMode, WebSearchRoute,
    WebSearchSettings,
};

#[path = "config_load.rs"]
mod load;
pub(crate) use load::resolve as resolve_document;

pub(crate) use provider_config::{ProviderConfigs, ProxySetup};

/// Keep in lockstep with [`rho_tools::DEFAULT_MAX_OUTPUT_BYTES`].
pub(crate) const DEFAULT_MAX_OUTPUT_BYTES: usize = rho_tools::DEFAULT_MAX_OUTPUT_BYTES;
/// Default live delegated-agent slots.
///
/// Receipt: 4 serialized a 6-way background fan-out behind a permit queue.
/// 10 is the asked default; each slot is a full child agent, so this stays a
/// tripwire rather than a hardware measurement.
pub const DEFAULT_AGENT_CONCURRENCY: NonZeroUsize = NonZeroUsize::new(10).unwrap();
/// The highest number `behavior.agent_concurrency` takes; `"unlimited"`
/// turns the cap off instead.
///
/// Receipt (2026-12-22): one daemon ran 512 subagents at once in under
/// 500 MiB. A typo like 100000 still fails at check time instead of
/// spawning.
pub const MAX_AGENT_CONCURRENCY: NonZeroUsize = NonZeroUsize::new(512).unwrap();

/// Default for `behavior.max_session_depth`, the deepest a session started
/// through session control may run.
///
/// Receipt (2026-12-07, one heavy user's 1,454 recorded daemon jobs, 453 of
/// them sessions): the deepest any session opened at was 3, and 13 sessions
/// ran turns deeper than they opened at because a prompt deepened them, the
/// bug that made a lead's starts hit the old limit of 3. The deepest flow in
/// use is a lead, its orchestrators, and their PR workers, at depth 3 when
/// another session starts the lead; subagents and workflow nodes add none,
/// and a session started on another machine adds one per hop. 10 leaves that
/// flow room for another layer of orchestration and two machine hops, and
/// still stops a runaway recursion within a few starts.
pub const DEFAULT_MAX_SESSION_DEPTH: u32 = 10;

/// Default for `behavior.max_peer_conversation_hops`, the most prompts two
/// sessions, neither of which started the other, may send each other from
/// turns that heard from the other, since a person last prompted either.
///
/// Receipt (2026-12-07, the 38 session files of one heavy user that took a
/// session notification): the most prompts one session sent another from
/// turns that took that session's notice, between two messages a person
/// sent it, was 7, a lead and a worker it started, which this budget does
/// not count; no two peers had talked yet. 20 leaves a real exchange
/// between two leads three times that room and still stops two sessions
/// replying to each other's replies within minutes.
pub const DEFAULT_MAX_PEER_CONVERSATION_HOPS: u32 = 20;

/// Persisted application configuration owned by `rho-coding-agent`.
///
/// This type is not part of the SDK contract. Convert it through
/// `app::sdk_config::SdkBootstrapOptions`, then acquire credentials separately
/// through the application credential adapter. Credentials are never stored
/// in these fields.
///
/// `config_registry` maps each setting to its `config.toml` key; the
/// structured tables (`providers`, `mcp`, ...) load in `config_load`. Client
/// display settings live with their client, not here.
#[derive(Clone, Debug)]
pub struct Config {
    pub questionnaire: QuestionnaireConfig,
    pub codemode: CodemodeConfig,
    /// The model sessions run on unless their request or agent names one;
    /// `None` until someone chooses it.
    pub conversation_model: Option<ConversationModel>,
    /// User-defined short names for concrete models; see `ModelAliases`.
    pub model_aliases: ModelAliases,
    pub max_output_bytes: usize,
    pub reasoning: ReasoningLevel,
    /// Faster serving for models that support `/fast`.
    ///
    /// Codex sends a priority service tier. xAI OAuth `grok-4.7` keeps that
    /// model selected and sends `grok-4.7-build-fast`.
    pub fast_mode: bool,
    pub auto_compact: bool,
    pub compact_threshold_percent: u8,
    pub compact_target_percent: u8,
    /// Optional model selections for reserved internal agents, keyed by stable agent ID.
    pub internal_agents: BTreeMap<String, InternalAgentModelConfig>,
    /// Internal agent entries that fill in from the conversation model,
    /// held as the file writes them while none is set up, so a write keeps
    /// them; the next load after a model is chosen fills them in.
    pub(crate) waiting_internal_agents: BTreeMap<String, load::PartialInternalAgent>,
    pub favorite_models: Vec<String>,
    /// Web-search mode, selected backend, and per-backend endpoints.
    pub web_search: WebSearchSettings,
    /// Attach xAI's hosted image generation tool on xAI create turns.
    pub xai_image_generation: bool,
    /// Selects the preferred built-in file edit tool exposed to models.
    ///
    /// [`EditTool::Auto`] resolves a concrete format from the active provider.
    pub edit_tool: EditTool,
    pub enable_subagents: bool,
    /// Maximum delegated agents that may execute at once, including
    /// background. `None` means no cap, which the file always spells out
    /// as `"unlimited"`; a file that leaves the key out gets
    /// [`DEFAULT_AGENT_CONCURRENCY`].
    pub agent_concurrency: Option<NonZeroUsize>,
    /// The deepest a session started through session control may run (see
    /// [`DEFAULT_MAX_SESSION_DEPTH`]).
    pub max_session_depth: u32,
    /// The most hops a peer conversation may take between a person's
    /// prompts (see [`DEFAULT_MAX_PEER_CONVERSATION_HOPS`]).
    pub max_peer_conversation_hops: u32,
    /// The most times one model turn asks the provider again after its first
    /// request (see [`rho_sdk::RhoBuilder::provider_max_retries`]).
    pub provider_max_retries: u32,
    /// Offer the `advisor` tool, which reviews the session with the model
    /// configured for the `advisor` internal agent.
    pub advisor_mode: bool,
    /// Enables native-tool workspace checkpoints and `/rewind` (on by default).
    pub workspace_rewind: bool,
    /// Offer `keep_warm` on `process start`, letting the model keep the
    /// provider prompt cache warm while it waits on a long background command.
    pub keep_cache_warm: bool,
    /// Start a new session worktree from the `origin` remote's default
    /// branch, fetched first, instead of the checkout's `HEAD` (on by
    /// default). See [`crate::worktree::Start`].
    pub worktree_from_remote: bool,
    /// How long a request a person must answer waits before its push
    /// notification goes, in case it is answered at the desk first
    /// (`app/push/trigger.rs`).
    pub push_grace_secs: u64,
    pub permission_mode: PermissionMode,
    /// Explicit credential backend. `None` means unset; runtime defaults to OS.
    pub credential_store: Option<CredentialStoreBackend>,
    pub rtk: bool,
    pub inline_shell: String,
    pub prompt_templates: crate::prompt_templates::PromptTemplates,
    pub(crate) providers: ProviderConfigs,
    pub(crate) mcp: McpConfig,
    pub(crate) openapi: crate::tools::openapi::config::OpenApiConfig,
    pub(crate) browser: crate::browser::config::BrowserConfig,
    pub(crate) forges: ForgesConfig,
}

pub(crate) fn default_inline_shell() -> String {
    if cfg!(windows) { "powershell" } else { "bash" }.into()
}

/// The auth `provider` runs on when nothing chose one: its default, or
/// keyless for a provider rho does not describe, such as a custom host,
/// whose stored key loading promotes it to.
pub(super) fn provider_default_auth(provider: &str) -> String {
    provider::provider_descriptor(provider).map_or_else(
        || provider::KEYLESS_AUTH.into(),
        |descriptor| descriptor.default_auth().id.into(),
    )
}

/// The auth an internal agent on `provider` runs on when its entry names
/// none: the conversation model's when it is on the same provider, else
/// the provider's default, else, for a provider rho does not describe, the
/// conversation model's.
pub(super) fn inferred_provider_auth(
    provider: &str,
    current: Option<&ConversationModel>,
) -> String {
    if let Some(current) = current.filter(|current| current.provider == provider) {
        return current.auth.clone();
    }
    provider::provider_descriptor(provider)
        .map(|descriptor| descriptor.default_auth().id.into())
        .unwrap_or_else(|| {
            current
                .map(|current| current.auth.clone())
                .unwrap_or_default()
        })
}

impl Default for Config {
    fn default() -> Self {
        let compaction = CompactionConfig::default();
        Self {
            questionnaire: QuestionnaireConfig::default(),
            codemode: CodemodeConfig::default(),
            conversation_model: None,
            model_aliases: ModelAliases::default(),
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
            reasoning: ReasoningLevel::Medium,
            fast_mode: false,
            auto_compact: compaction.auto_compact,
            compact_threshold_percent: compaction.threshold_percent,
            compact_target_percent: compaction.target_percent,
            internal_agents: BTreeMap::new(),
            waiting_internal_agents: BTreeMap::new(),
            favorite_models: Vec::new(),
            web_search: WebSearchSettings::default(),
            xai_image_generation: true,
            edit_tool: EditTool::default(),
            enable_subagents: true,
            agent_concurrency: Some(DEFAULT_AGENT_CONCURRENCY),
            max_session_depth: DEFAULT_MAX_SESSION_DEPTH,
            max_peer_conversation_hops: DEFAULT_MAX_PEER_CONVERSATION_HOPS,
            provider_max_retries: rho_sdk::DEFAULT_PROVIDER_MAX_RETRIES,
            advisor_mode: false,
            workspace_rewind: true,
            keep_cache_warm: true,
            worktree_from_remote: true,
            push_grace_secs: crate::app::push::trigger::DEFAULT_GRACE.as_secs(),
            permission_mode: PermissionMode::Bypass,
            credential_store: None,
            rtk: true,
            inline_shell: default_inline_shell(),
            prompt_templates: Default::default(),
            providers: ProviderConfigs::default(),
            mcp: McpConfig::default(),
            openapi: Default::default(),
            browser: Default::default(),
            forges: ForgesConfig::default(),
        }
    }
}

/// `[codemode]` settings, mirroring Pi's `codemode.mode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodemodeConfig {
    #[serde(default)]
    pub mode: CodemodeMode,
}

/// How the always-registered `codemode` tool presents other tools (Pi's
/// `codemode.mode`). Neither mode changes authorization: nested calls follow
/// `permission_mode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodemodeMode {
    /// Direct tools stay declared next to `codemode`; the model may use either.
    #[default]
    On,
    /// Direct tools are hidden and reached through `codemode`; top-level
    /// `tool_search` gives their schemas.
    Only,
}

impl CodemodeMode {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "on" => Some(Self::On),
            "only" => Some(Self::Only),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Only => "only",
        }
    }
}

/// The user's questionnaire policy: `[questionnaire]` in config.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QuestionnaireConfig {
    pub expiry: QuestionnaireExpiry,
}

/// How long a form waits before it expires and the turn carries on with
/// the model's own `if_unanswered` answers. Only a form whose required
/// questions all carry one ever expires; any interaction holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuestionnaireExpiry {
    /// Every form waits for the user: `timeout_seconds = 0`.
    Off,
    /// Forms with fallback answers expire this many seconds after they open.
    After(std::num::NonZeroU64),
}

/// Seconds a form with fallback answers waits by default.
///
/// Receipt (2026-11-28, 45 questionnaires the user answered across this
/// machine's saved sessions, time from ask to answer): n=45, p50 124s, p90
/// 8397s, p99 26214s. The distribution is bimodal: 33 answers came while the
/// user was there (all within 10 minutes, then a gap from 593s to 1140s:
/// p50 68s, p90 274s, p99 576s), 12 came back from away (19 minutes to 10
/// hours). The overall p90 sits in the away mode, where waiting is exactly
/// what expiry avoids, so this is the p90 of the present mode, rounded to 5
/// minutes. Any interaction holds the form, so it only has to cover the time
/// a present user takes to notice it.
const DEFAULT_QUESTIONNAIRE_EXPIRY_SECONDS: std::num::NonZeroU64 =
    std::num::NonZeroU64::new(300).unwrap();

impl QuestionnaireExpiry {
    /// The expiry `timeout_seconds` sets: `0` turns it off.
    pub fn from_seconds(seconds: u64) -> Self {
        std::num::NonZeroU64::new(seconds).map_or(Self::Off, Self::After)
    }

    /// `timeout_seconds` for this expiry: `0` when off.
    pub fn seconds(self) -> u64 {
        match self {
            Self::Off => 0,
            Self::After(seconds) => seconds.get(),
        }
    }

    /// How long a form with fallback answers waits, or `None` when forms
    /// never expire.
    pub fn duration(self) -> Option<std::time::Duration> {
        match self {
            Self::Off => None,
            Self::After(seconds) => Some(std::time::Duration::from_secs(seconds.get())),
        }
    }
}

impl Default for QuestionnaireExpiry {
    fn default() -> Self {
        Self::After(DEFAULT_QUESTIONNAIRE_EXPIRY_SECONDS)
    }
}

/// Configured file-edit preference.
///
/// [`Self::Auto`] picks the preferred format for the active chat provider: a
/// custom provider's `edit_tool` override if set, otherwise the built-in
/// table. [`Self::Pinned`] freezes one [`rho_tools::EditFormat`] across
/// provider changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum EditTool {
    /// Prefer the built-in format for the active provider.
    #[default]
    Auto,
    /// Pin one concrete model-facing edit format.
    Pinned(rho_tools::EditFormat),
}

impl EditTool {
    /// Every supported preference, in UI display order.
    ///
    /// Pinned variants track [`rho_tools::EditFormat::ALL`] so newly added
    /// formats appear here without a second hard-coded list.
    pub fn all() -> Vec<Self> {
        let mut all = Vec::with_capacity(1 + rho_tools::EditFormat::ALL.len());
        all.push(Self::Auto);
        all.extend(rho_tools::EditFormat::ALL.iter().copied().map(Self::Pinned));
        all
    }

    /// Configured value and selector label (`behavior.edit_tool`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Pinned(format) => format.as_str(),
        }
    }

    /// Short human-readable preference label.
    pub const fn label(self) -> &'static str {
        self.as_str()
    }

    /// Detail shown when selecting an edit preference.
    pub fn detail(self) -> &'static str {
        match self {
            Self::Auto => {
                "Pick the preferred format for the active provider and switch when the provider changes."
            }
            Self::Pinned(format) => format.detail(),
        }
    }
}

impl Config {
    /// Resolves the edit preference for the conversation model's provider,
    /// including its custom `auto` override.
    pub(crate) fn resolved_edit_tool(&self) -> rho_tools::EditFormat {
        match (self.edit_tool, &self.conversation_model) {
            (EditTool::Pinned(format), _) => format,
            (EditTool::Auto, Some(chosen)) => self
                .providers
                .auto_edit_format(&chosen.provider)
                .unwrap_or_else(|| preferred_edit_format_for_provider(&chosen.provider)),
            // No provider to prefer a format: the most reliable surface.
            (EditTool::Auto, None) => rho_tools::EditFormat::StrReplace,
        }
    }
}

/// Built-in preferred edit format for a chat provider.
///
/// Product defaults, not user config. Many models train inside a first-party
/// harness that supplies one edit tool, so Auto picks that familiar surface.
/// Pin a concrete [`EditTool`] when a session should ignore this table.
/// Unknown providers fall back to str_replace.
pub fn preferred_edit_format_for_provider(provider: &str) -> rho_tools::EditFormat {
    match provider {
        // Codex harness trains on apply_patch documents.
        "openai-codex" => rho_tools::EditFormat::ApplyPatch,
        // Claude Code and xAI first-party agent tooling train on string replace.
        "anthropic" | "xai" => rho_tools::EditFormat::StrReplace,
        // Most reliable surface when no first-party match is known.
        _ => rho_tools::EditFormat::StrReplace,
    }
}

impl fmt::Display for EditTool {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for EditTool {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let normalized = value.trim().to_ascii_lowercase();
        if normalized == "auto" {
            return Ok(Self::Auto);
        }
        if let Some(format) = rho_tools::EditFormat::from_config_value(&normalized) {
            return Ok(Self::Pinned(format));
        }
        let expected = Self::all()
            .into_iter()
            .map(Self::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        Err(format!(
            "unknown edit tool {normalized:?}; expected {expected}"
        ))
    }
}

impl Serialize for EditTool {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for EditTool {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// Why a model's `@alias` does not load.
const UNDEFINED_ALIAS: &str = "names an alias that [model.aliases] does not define";

impl Config {
    pub fn default_path() -> anyhow::Result<PathBuf> {
        Ok(paths::rho_dir()?.join("config.toml"))
    }

    /// Reads `config.toml`. A missing file is the defaults; reading never
    /// writes. Every bad key is reported, not just the first.
    pub fn load(path: Option<PathBuf>) -> anyhow::Result<Self> {
        let path = path.map(Ok).unwrap_or_else(Self::default_path)?;
        let (config, warnings) = Self::load_with_warnings(&path)?;
        load::emit_warnings(&path.display().to_string(), &warnings);
        Ok(config)
    }

    /// [`Self::load`] of `path`, returning its warnings rather than
    /// printing them, for a process that owns the terminal.
    pub(crate) fn load_with_warnings(path: &Path) -> anyhow::Result<(Self, Vec<ConfigWarning>)> {
        let doc = ConfigDocument::read(path)?;
        load::resolve(&doc).map_err(|errors| {
            load::errors_error(&errors).context(format!("invalid config file {}", path.display()))
        })
    }

    /// The config `path` holds now, not waiting for a save under way
    /// ([`crate::settled_file`]), so for code that must not block and that a
    /// setting at its default cannot harm.
    pub(crate) fn load_unsettled(path: &Path) -> anyhow::Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse_settings(&text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
        .with_context(|| format!("invalid config file {}", path.display()))
    }

    pub(crate) fn parse_settings(text: &str) -> anyhow::Result<Self> {
        Ok(Self::parse_settings_with_warnings(text)?.0)
    }

    pub(crate) fn parse_settings_with_warnings(
        text: &str,
    ) -> anyhow::Result<(Self, Vec<ConfigWarning>)> {
        load::resolve(&ConfigDocument::parse(text)?).map_err(|errors| load::errors_error(&errors))
    }

    /// Applies `edit` to the config saved at `path` and writes back only the
    /// keys whose values changed, keeping the rest of the file as written.
    ///
    /// Holds the file's edit lock throughout and fails without waiting when
    /// another writer holds it. Nothing is written when the file does not
    /// load before the edit, or would not load after it.
    pub(crate) fn edit<T>(path: &Path, edit: impl FnOnce(&mut Config) -> T) -> anyhow::Result<T> {
        // Waits out a save under way before the lock, which refuses others.
        ConfigDocument::read(path)?;
        let _lock = crate::config_writer::edit_lock::acquire_edit_lock(path)
            .with_context(|| format!("could not save config file {}", path.display()))?;
        let mut doc = ConfigDocument::read(path)?;
        let original = doc.text();
        let (value, _) = apply_config_edit(&mut doc, edit).map_err(|error| match error {
            ChangeError::FileInvalid(errors) => load::errors_error(&errors)
                .context(format!("invalid config file {}", path.display())),
            ChangeError::Refused(errors) => {
                load::errors_error(&errors).context("the change was not saved")
            }
        })?;
        if doc.text() != original {
            doc.write(path)?;
        }
        Ok(value)
    }

    /// Saves every value of this config that differs from the file, keeping
    /// the rest of the file as written. Production writers go through
    /// [`Self::edit`] or `ConfigRepository`.
    #[cfg(test)]
    pub(crate) fn save(&self, path: Option<PathBuf>) -> anyhow::Result<()> {
        let path = path.map(Ok).unwrap_or_else(Self::default_path)?;
        Self::edit(&path, |saved| *saved = self.clone())
    }

    fn validate_model_aliases(&self) -> Result<(), ConfigError> {
        let implemented_providers = catalog::implemented_providers();
        for (name, target) in self.model_aliases.iter() {
            let Some(provider) = target.provider.as_deref() else {
                continue;
            };
            if !implemented_providers.contains(&provider) && self.providers.host(provider).is_none()
            {
                return Err(ConfigError::at(
                    format!("model.aliases.{name}"),
                    "names a provider rho does not have",
                ));
            }
        }
        Ok(())
    }

    /// Resolve the configured session model reference to its concrete target.
    ///
    /// Runs once at load time, before any model-specific behavior, so every
    /// downstream consumer sees only concrete model ids.
    ///
    /// A `[model]` table may leave `provider` empty for an `@alias` to name;
    /// one whose alias names none chooses nothing, so this leaves the
    /// conversation model unset.
    fn resolve_model_alias(&mut self) -> Result<(), ConfigError> {
        let Some(chosen) = &mut self.conversation_model else {
            return Ok(());
        };
        let resolved = self
            .model_aliases
            .resolve(&chosen.model)
            .map_err(|_| ConfigError::at("model.model", UNDEFINED_ALIAS))?;
        chosen.alias = resolved.alias;
        if let Some(provider) = resolved
            .provider
            .as_deref()
            .filter(|provider| *provider != chosen.provider)
        {
            // An auth chosen for the provider the alias replaces cannot
            // run it.
            if let Some(descriptor) = provider::provider_descriptor(provider) {
                chosen.infer_auth(descriptor.default_auth().id);
            }
            chosen.provider = provider.to_string();
        }
        chosen.model = resolved.model;
        if chosen.provider.is_empty() || chosen.model.is_empty() {
            self.conversation_model = None;
        }
        Ok(())
    }

    /// Resolves `@alias` model references for internal agents.
    ///
    /// Only Rho selections take part: the Claude Code runtime passes its model
    /// straight to `--model` and never resolves a Rho alias, the same rule the
    /// agent parser applies to `runtime: claude-cli` definitions.
    fn resolve_internal_agent_model_aliases(&mut self) -> Result<(), ConfigError> {
        for (id, selection) in &mut self.internal_agents {
            match &mut selection.target {
                InternalAgentTarget::Rho(rho) => {
                    let resolved = self.model_aliases.resolve(&rho.model).map_err(|_| {
                        ConfigError::at(format!("internal_agents.{id}.model"), UNDEFINED_ALIAS)
                    })?;
                    rho.model_alias = resolved.alias;
                    if let Some(provider) = resolved.provider {
                        if rho.provider != provider {
                            if let Some(descriptor) = provider::provider_descriptor(&provider) {
                                rho.auth = descriptor.default_auth().id.into();
                            }
                            rho.provider = provider;
                        }
                    }
                    rho.model = resolved.model;
                }
                InternalAgentTarget::ClaudeCli { .. } => continue,
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn effective_internal_agent_model(&self, id: &str) -> EffectiveModelConfig {
        match self.internal_agents.get(id) {
            Some(selection) => {
                let rho = selection.expect_rho();
                EffectiveModelConfig {
                    provider: rho.provider.clone(),
                    model: rho.model.clone(),
                    auth: rho.auth.clone(),
                    source: EffectiveModelSource::Override,
                }
            }
            None => {
                let chosen = self
                    .conversation_model
                    .as_ref()
                    .expect("no conversation model to fall back on");
                EffectiveModelConfig {
                    provider: chosen.provider.clone(),
                    model: chosen.model.clone(),
                    auth: chosen.auth.clone(),
                    source: EffectiveModelSource::Conversation,
                }
            }
        }
    }

    #[cfg(test)]
    pub fn set_internal_agent_model(
        &mut self,
        id: impl Into<String>,
        provider: String,
        model: String,
        auth: String,
    ) {
        self.set_internal_agent_model_config(
            id,
            InternalAgentModelConfig::new(provider, model, auth),
        );
    }

    pub fn set_internal_agent_model_config(
        &mut self,
        id: impl Into<String>,
        selection: InternalAgentModelConfig,
    ) {
        self.internal_agents.insert(id.into(), selection);
    }

    pub fn clear_internal_agent_model(&mut self, id: &str) {
        self.internal_agents.remove(id);
    }

    /// The model explicitly configured for an internal agent, with no
    /// conversation-model fallback. Agents that need their own model
    /// (see `internal_agent_requires_model`) read this instead of
    /// `effective_internal_agent_model`.
    pub fn internal_agent_model(&self, id: &str) -> Option<&InternalAgentModelConfig> {
        self.internal_agents.get(id)
    }

    #[cfg(test)]
    pub fn current_internal_agent_model_alias(&self, id: &str) -> Option<&str> {
        self.internal_agents
            .get(id)?
            .current_alias(&self.model_aliases)
    }

    /// The alias behind the current model selection, provided the alias table
    /// still maps it there; stale aliases silently drop out.
    pub fn current_model_alias(&self) -> Option<&str> {
        let chosen = self.conversation_model.as_ref()?;
        let name = chosen.alias.as_deref()?;
        let target = self.model_aliases.get(name)?;
        (target.model == chosen.model
            && target.provider.as_deref().unwrap_or(&chosen.provider) == chosen.provider)
            .then_some(name)
    }
}

/// Which hooks [`Config::take_next_turn_settings`] calls for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct NextTurnChanges {
    /// Advisor mode, model, or reasoning changed.
    pub(crate) advisor: bool,
    /// An automatic compaction setting or the compaction model changed.
    pub(crate) compaction: bool,
    /// The codemode mode changed.
    pub(crate) codemode: bool,
}

impl Config {
    /// Takes every setting that reaches a loaded session at its next turn
    /// (`Apply::NextTurn` in the registry) and changed in the global config
    /// from `was` to `now`, keeping the rest of this session's config,
    /// its agent's own values included, and reports what changed here.
    ///
    /// The configured providers come along, with the title and compaction
    /// models, which only ever resolve on them: a custom provider added or
    /// edited since the session opened reaches it. The session runtime
    /// rebuilds what it built on the providers when its next prompt starts
    /// (see `SessionRuntime::begin_prompt`), so they need no hook here.
    pub(crate) fn take_next_turn_settings(
        &mut self,
        was: &Config,
        now: &Config,
    ) -> NextTurnChanges {
        use crate::agent::{ADVISOR_AGENT_ID, COMPACTION_AGENT_ID, SESSION_TITLE_AGENT_ID};
        let advisor = |config: &Config| {
            (
                config.advisor_mode,
                config.internal_agents.get(ADVISOR_AGENT_ID).cloned(),
            )
        };
        let compaction = |config: &Config| {
            (
                config.auto_compact,
                config.compact_threshold_percent,
                config.compact_target_percent,
                config.internal_agents.get(COMPACTION_AGENT_ID).cloned(),
            )
        };
        let mut changes = NextTurnChanges::default();
        if advisor(was) != advisor(now) {
            changes.advisor = advisor(self) != advisor(now);
            self.take_advisor_settings(now);
        }
        if compaction(was) != compaction(now) {
            changes.compaction = compaction(self) != compaction(now);
            self.take_compaction_settings(now);
        }
        if was.codemode.mode != now.codemode.mode {
            changes.codemode = self.codemode.mode != now.codemode.mode;
            self.codemode.mode = now.codemode.mode;
        }
        if was.providers != now.providers {
            self.providers = now.providers.clone();
        }
        if was.internal_agents.get(SESSION_TITLE_AGENT_ID)
            != now.internal_agents.get(SESSION_TITLE_AGENT_ID)
        {
            self.take_internal_agent(now, SESSION_TITLE_AGENT_ID);
        }
        changes
    }

    /// Gives this config `from`'s advisor mode and model.
    pub(crate) fn take_advisor_settings(&mut self, from: &Config) {
        self.advisor_mode = from.advisor_mode;
        self.take_internal_agent(from, crate::agent::ADVISOR_AGENT_ID);
    }

    /// Gives this config `from`'s permission classifier and screen models,
    /// which a permission-mode change reads as they are now.
    pub(crate) fn take_permission_classifier_models(&mut self, from: &Config) {
        take_permission_classifier_models(&mut self.internal_agents, from);
    }

    /// Gives this config `from`'s automatic compaction settings and
    /// compaction model.
    pub(crate) fn take_compaction_settings(&mut self, from: &Config) {
        self.auto_compact = from.auto_compact;
        self.compact_threshold_percent = from.compact_threshold_percent;
        self.compact_target_percent = from.compact_target_percent;
        self.take_internal_agent(from, crate::agent::COMPACTION_AGENT_ID);
    }

    /// Gives this config the model `from` has for internal agent `id`, or
    /// none when `from` has none.
    pub(crate) fn take_internal_agent(&mut self, from: &Config, id: &str) {
        match from.internal_agents.get(id) {
            Some(selection) => {
                self.internal_agents.insert(id.into(), selection.clone());
            }
            None => {
                self.internal_agents.remove(id);
            }
        }
    }
}

/// Gives `agents`, a config's `[internal_agents]`, `from`'s permission
/// classifier and screen models, or none where `from` has none.
pub(crate) fn take_permission_classifier_models(
    agents: &mut BTreeMap<String, InternalAgentModelConfig>,
    from: &Config,
) {
    for id in [
        crate::agent::PERMISSION_CLASSIFIER_AGENT_ID,
        crate::permission_classifier::DECISION_SCREEN_ID,
    ] {
        match from.internal_agents.get(id) {
            Some(selection) => {
                agents.insert(id.into(), selection.clone());
            }
            None => {
                agents.remove(id);
            }
        }
    }
}

impl From<&Config> for CompactionConfig {
    fn from(config: &Config) -> Self {
        let summarizer = config
            .internal_agent_model(crate::agent::COMPACTION_AGENT_ID)
            .and_then(|selection| {
                // The compaction agent cannot delegate, so config load keeps
                // every selection on Rho's stack.
                let rho = selection.rho()?;
                Some(crate::agent::ResolvedRhoModel {
                    providers: config.providers.clone(),
                    provider: rho.provider.clone(),
                    model: rho.model.clone(),
                    auth: rho.auth.clone(),
                    reasoning: crate::agent::effective_internal_agent_reasoning(
                        crate::agent::COMPACTION_AGENT_ID,
                        selection,
                    ),
                })
            });
        Self {
            auto_compact: config.auto_compact,
            threshold_percent: config.compact_threshold_percent,
            target_percent: config.compact_target_percent,
            summarizer,
        }
    }
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
