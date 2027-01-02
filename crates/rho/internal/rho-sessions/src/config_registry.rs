//! Every agent setting `config.toml` holds, declared once.
//!
//! This table is the only map between [`Config`] fields and their TOML keys
//! (which are also their protocol keys). Loading, saving, and the settings
//! schema all walk [`AGENT_SETTINGS`]; the structured tables that stay
//! hand-edited are listed in `config_load::FILE_ONLY`.

use std::num::NonZeroUsize;

use rho_protocol::{IntegerUnit, ModelRuntime};

use super::setting::{
    any_value, AnySetting, Apply, AutomaticPercent, ConversationModelSetting, IntegerSpec,
    ModelSetting, ModelSpec, Setting, SettingMeta,
};
use super::{
    AuthOrigin, AuthSource, CodemodeMode, Config, EditTool, ExaSearchConnection,
    InternalAgentModelConfig, InternalAgentTarget, OpenAiSearchConnection, Releases, SearchBackend,
    WebSearchMode,
};
use {
    crate::config::agent_keys::{ADVISOR_AGENT_ID, PERMISSION_CLASSIFIER_AGENT_ID},
    rho_other_agents::permission::PermissionMode,
    rho_providers::credentials::CredentialStoreBackend,
    rho_providers::reasoning::ReasoningLevel,
};

/// Every agent setting, in schema order.
pub(crate) static AGENT_SETTINGS: &[&dyn AnySetting<Config>] = &[
    &MODEL,
    &REASONING,
    &FAST_MODE,
    &PERMISSION_MODE,
    &PERMISSION_CLASSIFIER_MODEL,
    &PERMISSION_CLASSIFIER_REASONING,
    &ADVISOR_MODE,
    &ADVISOR_MODEL,
    &ADVISOR_REASONING,
    &ENABLE_SUBAGENTS,
    &AGENT_CONCURRENCY,
    &MAX_SESSION_DEPTH,
    &MAX_PEER_CONVERSATION_HOPS,
    &PROVIDER_MAX_RETRIES,
    &QUESTIONNAIRE_TIMEOUT,
    &WORKSPACE_REWIND,
    &KEEP_CACHE_WARM,
    &SUGGEST_NEXT_MESSAGE,
    &AUTO_COMPACT,
    &COMPACT_THRESHOLD,
    &COMPACT_TARGET,
    &MAX_OUTPUT_BYTES,
    &INLINE_SHELL,
    &EDIT_TOOL,
    &CODEMODE,
    &WEB_SEARCH_MODE,
    &WEB_SEARCH_BACKEND,
    &OPENAI_SEARCH_CONNECTION,
    &OPENAI_SEARCH_URL,
    &EXA_SEARCH_CONNECTION,
    &EXA_SEARCH_URL,
    &EXA_MCP_URL,
    &BRAVE_SEARCH_URL,
    &FIRECRAWL_SEARCH_URL,
    &XAI_IMAGE_GENERATION,
    &WORKTREE_FROM_REMOTE,
    &PUSH_GRACE,
    &CREDENTIAL_STORE,
    &TRUST_PROJECT_HOOKS,
    &RELEASES,
];

const fn meta(
    category: &'static str,
    section: Option<&'static str>,
    label: &'static str,
    help: &'static str,
    applies: Apply,
) -> SettingMeta {
    SettingMeta {
        category,
        section,
        label,
        help,
        applies,
        overridable_per_project: true,
        per_machine: false,
        changed_through: None,
    }
}

/// A setting that sizes or wires the daemon itself, so a project never
/// overrides it.
const fn daemon_wide(meta: SettingMeta) -> SettingMeta {
    SettingMeta {
        overridable_per_project: false,
        ..meta
    }
}

/// A setting whose value suits only the machine it is set on, so a copy of
/// settings to another daemon leaves it out unless the user picks it.
const fn per_machine(meta: SettingMeta) -> SettingMeta {
    SettingMeta {
        per_machine: true,
        ..meta
    }
}

/// A setting `method` changes in place of `rho/config/set`, which refuses
/// it and names `method`.
const fn read_only(meta: SettingMeta, method: &'static str) -> SettingMeta {
    SettingMeta {
        changed_through: Some(method),
        ..meta
    }
}

const RHO_ONLY: ModelSpec = ModelSpec {
    runtimes: &[ModelRuntime::Rho],
};
const RHO_OR_CLAUDE_CLI: ModelSpec = ModelSpec {
    runtimes: &[ModelRuntime::Rho, ModelRuntime::ClaudeCli],
};

/// Percent of the effective context window; the loader clamped to this
/// range before 3.0.
const PERCENT: IntegerSpec = IntegerSpec {
    min: 1,
    max: Some(100),
    unit: Some(IntegerUnit::Percent),
};

static MODEL: Setting<Config, ConversationModelSetting> = Setting {
    key: rho_protocol::methods::CONVERSATION_MODEL,
    meta: meta("models", None, "Conversation model", "", Apply::NextSession),
    spec: RHO_ONLY,
    // Unset, with no default, until someone chooses one.
    get: |config| {
        ConversationModelSetting(config.conversation_model.as_ref().map(|chosen| {
            ModelSetting::Rho {
                provider: chosen.provider.clone(),
                model: match config.current_model_alias() {
                    Some(alias) => format!("@{alias}"),
                    None => chosen.model.clone(),
                },
                auth: chosen.configured_auth(),
            }
        }))
    },
    set: |config, model| match model.0 {
        None => config.conversation_model = None,
        Some(ModelSetting::Rho {
            provider,
            model,
            auth,
        }) => {
            // Only one of provider and model chooses nothing, except an
            // `@alias` that names its provider, which load resolves (see
            // `Config::resolve_model_alias`).
            if model.is_empty() || (provider.is_empty() && !model.starts_with('@')) {
                config.conversation_model = None;
                return;
            }
            let (auth, origin) = match auth {
                Some(auth) => (auth, AuthOrigin::Configured),
                None => (
                    crate::config::provider_default_auth(&provider),
                    AuthOrigin::Inferred,
                ),
            };
            // A chosen model replaces the alias it was resolved from;
            // loading resolves an `@alias` model again.
            config.set_conversation_model(provider, model, auth, origin);
        }
        // RHO_ONLY keeps the reader from producing one.
        Some(ModelSetting::ClaudeCli { .. }) => {}
    },
    validate: any_value,
};

static REASONING: Setting<Config, ReasoningLevel> = Setting {
    key: "model.reasoning",
    meta: meta("models", None, "Reasoning", "", Apply::NextSession),
    spec: (),
    get: |config| config.reasoning,
    set: |config, level| config.reasoning = level,
    validate: any_value,
};

static FAST_MODE: Setting<Config, bool> = Setting {
    key: "model.fast_mode",
    meta: meta(
        "models",
        None,
        "Fast mode",
        "Faster serving for models that offer it, at a higher credit rate.",
        Apply::NextSession,
    ),
    spec: (),
    get: |config| config.fast_mode,
    set: |config, enabled| config.fast_mode = enabled,
    validate: any_value,
};

static PERMISSION_MODE: Setting<Config, PermissionMode> = Setting {
    key: "behavior.permission_mode",
    meta: meta(
        "agent",
        Some("Permissions"),
        "Permission mode",
        "",
        Apply::NextSession,
    ),
    spec: (),
    get: |config| config.permission_mode,
    set: |config, mode| config.permission_mode = mode,
    validate: any_value,
};

static PERMISSION_CLASSIFIER_MODEL: Setting<Config, Option<ModelSetting>> = Setting {
    key: "internal_agents.permission-classifier",
    meta: meta(
        "agent",
        Some("Permissions"),
        "Permission classifier model",
        "Model Auto permission mode uses to review writes, processes, and reads outside the workspace.",
        Apply::NextSession,
    ),
    // The classifier needs a structured verdict, which Claude Code doesn't
    // give (`accepts_claude_runtime` in `agent/internal.rs`).
    spec: RHO_ONLY,
    get: |config| internal_agent_model(config, PERMISSION_CLASSIFIER_AGENT_ID),
    set: |config, model| set_internal_agent_model(config, PERMISSION_CLASSIFIER_AGENT_ID, model),
    validate: any_value,
};

static PERMISSION_CLASSIFIER_REASONING: Setting<Config, Option<ReasoningLevel>> = Setting {
    key: "internal_agents.permission-classifier.reasoning",
    meta: meta(
        "agent",
        Some("Permissions"),
        "Permission classifier reasoning",
        "Unset uses the agent's default.",
        Apply::NextSession,
    ),
    spec: (),
    get: |config| internal_agent_reasoning(config, PERMISSION_CLASSIFIER_AGENT_ID),
    set: |config, level| {
        set_internal_agent_reasoning(config, PERMISSION_CLASSIFIER_AGENT_ID, level)
    },
    validate: any_value,
};

static ADVISOR_MODE: Setting<Config, bool> = Setting {
    key: "behavior.advisor_mode",
    meta: meta(
        "agent",
        Some("Advisor"),
        "Advisor mode",
        "Let the agent ask an advisor model to review the session. Needs an advisor model.",
        Apply::NextTurn,
    ),
    spec: (),
    get: |config| config.advisor_mode,
    set: |config, enabled| config.advisor_mode = enabled,
    validate: any_value,
};

static ADVISOR_MODEL: Setting<Config, Option<ModelSetting>> = Setting {
    key: "internal_agents.advisor",
    meta: meta(
        "agent",
        Some("Advisor"),
        "Advisor model",
        "",
        Apply::NextTurn,
    ),
    spec: RHO_OR_CLAUDE_CLI,
    get: |config| internal_agent_model(config, ADVISOR_AGENT_ID),
    set: |config, model| set_internal_agent_model(config, ADVISOR_AGENT_ID, model),
    validate: any_value,
};

static ADVISOR_REASONING: Setting<Config, Option<ReasoningLevel>> = Setting {
    key: "internal_agents.advisor.reasoning",
    meta: meta(
        "agent",
        Some("Advisor"),
        "Advisor reasoning",
        "Unset uses the agent's default.",
        Apply::NextTurn,
    ),
    spec: (),
    get: |config| internal_agent_reasoning(config, ADVISOR_AGENT_ID),
    set: |config, level| set_internal_agent_reasoning(config, ADVISOR_AGENT_ID, level),
    validate: any_value,
};

static ENABLE_SUBAGENTS: Setting<Config, bool> = Setting {
    key: "behavior.enable_subagents",
    meta: meta(
        "agent",
        Some("Subagents"),
        "Delegation",
        "Make agent tools available.",
        Apply::NextSession,
    ),
    spec: (),
    get: |config| config.enable_subagents,
    set: |config, enabled| config.enable_subagents = enabled,
    validate: any_value,
};

static AGENT_CONCURRENCY: Setting<Config, Option<NonZeroUsize>> = Setting {
    key: "behavior.agent_concurrency",
    // It sizes this daemon.
    meta: per_machine(daemon_wide(meta(
        "agent",
        Some("Subagents"),
        "Concurrent agents",
        "Maximum delegated agents running at once, including background ones. \"unlimited\" turns the cap off.",
        Apply::Immediately,
    ))),
    // Receipt for the ceiling: `MAX_AGENT_CONCURRENCY`.
    spec: IntegerSpec {
        min: 1,
        max: Some(super::MAX_AGENT_CONCURRENCY.get() as u64),
        unit: None,
    },
    get: |config| config.agent_concurrency,
    set: |config, slots| config.agent_concurrency = slots,
    validate: any_value,
};

static MAX_SESSION_DEPTH: Setting<Config, u64> = Setting {
    key: "behavior.max_session_depth",
    meta: meta(
        "agent",
        Some("Subagents"),
        "Session depth",
        "Deepest a session started through the sessions tool may run: depth 1 for one a person's session starts, one more for each session in between. A tripwire against runaway recursion, not a sandbox.",
        Apply::NextSession,
    ),
    // The ceiling is the type's: a larger depth turns the tripwire off
    // anyway. Receipt for the default: `DEFAULT_MAX_SESSION_DEPTH`.
    spec: IntegerSpec {
        min: 1,
        max: Some(u32::MAX as u64),
        unit: None,
    },
    get: |config| u64::from(config.max_session_depth),
    set: |config, depth| config.max_session_depth = depth as u32,
    validate: any_value,
};

static MAX_PEER_CONVERSATION_HOPS: Setting<Config, u64> = Setting {
    key: "behavior.max_peer_conversation_hops",
    meta: meta(
        "agent",
        Some("Subagents"),
        "Peer conversation hops",
        "Most prompts two sessions that did not start each other may send each other in reply. The count starts over once a person writes to either, or the session that started one of them writes to that one. A tripwire against sessions replying to each other forever.",
        Apply::NextSession,
    ),
    // The ceiling is the type's: a larger count turns the tripwire off
    // anyway. Receipt for the default: `DEFAULT_MAX_PEER_CONVERSATION_HOPS`.
    spec: IntegerSpec {
        min: 1,
        max: Some(u32::MAX as u64),
        unit: None,
    },
    get: |config| u64::from(config.max_peer_conversation_hops),
    set: |config, hops| config.max_peer_conversation_hops = hops as u32,
    validate: any_value,
};

static PROVIDER_MAX_RETRIES: Setting<Config, u64> = Setting {
    key: "behavior.provider_max_retries",
    meta: meta(
        "agent",
        Some("Provider"),
        "Provider retries",
        "Most times a turn asks the model provider again after a failure that may pass, such as a refused connection. Waits double from 1 second up to 5 minutes, so 9 retries last about 8.5 minutes, or up to 45 if the provider asks for longer waits. An automatic compaction gets as many of its own. 0 means no retries.",
        Apply::NextSession,
    ),
    // The ceiling is the type's: the wait is capped, so no count overflows.
    // Receipt for the default: `DEFAULT_PROVIDER_MAX_RETRIES`.
    spec: IntegerSpec {
        min: 0,
        max: Some(u32::MAX as u64),
        unit: None,
    },
    get: |config| u64::from(config.provider_max_retries),
    set: |config, retries| config.provider_max_retries = retries as u32,
    validate: any_value,
};

static QUESTIONNAIRE_TIMEOUT: Setting<Config, u64> = Setting {
    key: "questionnaire.timeout_seconds",
    meta: meta(
        "agent",
        Some("Questions"),
        "Questionnaire timeout",
        "Seconds a form waits before the model carries on with its own answers, when it gave one for every required question. 0 means forms always wait. Interaction pauses the timer.",
        Apply::NextSession,
    ),
    spec: IntegerSpec {
        min: 0,
        max: None,
        unit: Some(IntegerUnit::Seconds),
    },
    get: |config| config.questionnaire.expiry.seconds(),
    set: |config, seconds| {
        config.questionnaire.expiry = super::QuestionnaireExpiry::from_seconds(seconds);
    },
    validate: any_value,
};

static WORKSPACE_REWIND: Setting<Config, bool> = Setting {
    key: "behavior.workspace_rewind",
    meta: meta(
        "agent",
        Some("Workspace"),
        "Workspace rewind",
        "Capture native file-tool changes for /rewind. Checkpoints hold file contents; shell and process effects are not captured.",
        Apply::NextSession,
    ),
    spec: (),
    get: |config| config.workspace_rewind,
    set: |config, enabled| config.workspace_rewind = enabled,
    validate: any_value,
};

static KEEP_CACHE_WARM: Setting<Config, bool> = Setting {
    key: "behavior.keep_cache_warm",
    meta: meta(
        "agent",
        Some("Workspace"),
        "Keep cache warm",
        "Let the model keep the prompt cache warm while it waits on a long background process. Each warm-up re-reads the cached prompt at the provider's cache-read price.",
        Apply::NextSession,
    ),
    spec: (),
    get: |config| config.keep_cache_warm,
    set: |config, enabled| config.keep_cache_warm = enabled,
    validate: any_value,
};

static SUGGEST_NEXT_MESSAGE: Setting<Config, bool> = Setting {
    key: "behavior.suggest_next_message",
    meta: meta(
        "agent",
        Some("Workspace"),
        "Suggest next message",
        "Shows your likely next message. Uses tokens after each reply.",
        Apply::Immediately,
    ),
    spec: (),
    get: |config| config.suggest_next_message,
    set: |config, enabled| config.suggest_next_message = enabled,
    validate: any_value,
};

static AUTO_COMPACT: Setting<Config, bool> = Setting {
    key: "compaction.auto_compact",
    meta: meta(
        "context",
        None,
        "Auto compact",
        "Summarize older context before the effective context limit.",
        Apply::NextTurn,
    ),
    spec: (),
    get: |config| config.auto_compact,
    set: |config, enabled| config.auto_compact = enabled,
    validate: any_value,
};

static COMPACT_THRESHOLD: Setting<Config, AutomaticPercent> = Setting {
    key: "compaction.compact_threshold_percent",
    meta: meta(
        "context",
        None,
        "Compact threshold",
        "Automatic: 40% of windows from 450k tokens, 60% from 100k, 85% below.",
        Apply::NextTurn,
    ),
    spec: PERCENT,
    get: |config| AutomaticPercent {
        own: config.compact_threshold_percent,
        in_use: (config.compaction_levels().own()).map(|percents| percents.threshold),
    },
    set: |config, percent| config.compact_threshold_percent = percent.own,
    validate: any_value,
};

static COMPACT_TARGET: Setting<Config, AutomaticPercent> = Setting {
    key: "compaction.compact_target_percent",
    meta: meta(
        "context",
        None,
        "Compact target",
        "Automatic: 6% of windows from 450k tokens, 15% from 100k, 50% below. Must stay below the threshold.",
        Apply::NextTurn,
    ),
    spec: PERCENT,
    get: |config| AutomaticPercent {
        own: config.compact_target_percent,
        in_use: (config.compaction_levels().own()).map(|percents| percents.target),
    },
    set: |config, percent| config.compact_target_percent = percent.own,
    validate: any_value,
};

static MAX_OUTPUT_BYTES: Setting<Config, u64> = Setting {
    key: "output.max_output_bytes",
    meta: meta(
        "context",
        None,
        "Max output bytes",
        "Maximum tool output retained in context.",
        Apply::NextSession,
    ),
    // The settings editor never accepted less than 1.
    spec: IntegerSpec {
        min: 1,
        max: None,
        unit: Some(IntegerUnit::Bytes),
    },
    get: |config| config.max_output_bytes as u64,
    set: |config, bytes| config.max_output_bytes = bytes as usize,
    validate: any_value,
};

static INLINE_SHELL: Setting<Config, String> = Setting {
    key: "behavior.inline_shell",
    // Its default differs by OS (Bash or PowerShell), and it may be a path.
    meta: per_machine(meta(
        "tools",
        None,
        "Inline shell",
        "Shell used by ! and !! commands.",
        Apply::NextSession,
    )),
    spec: (),
    get: |config| config.inline_shell.clone(),
    set: |config, shell| config.inline_shell = shell,
    validate: |shell| {
        if shell.trim().is_empty() {
            Err("must name a shell".into())
        } else {
            Ok(())
        }
    },
};

static EDIT_TOOL: Setting<Config, EditTool> = Setting {
    key: "behavior.edit_tool",
    meta: meta(
        "tools",
        None,
        "Edit tool",
        "File edit format exposed to models. Auto follows the active provider.",
        Apply::NextSession,
    ),
    spec: (),
    get: |config| config.edit_tool,
    set: |config, tool| config.edit_tool = tool,
    validate: any_value,
};

static CODEMODE: Setting<Config, CodemodeMode> = Setting {
    key: "codemode.mode",
    meta: meta(
        "tools",
        None,
        "Codemode",
        "On keeps direct tools next to codemode; only hides them behind codemode.",
        Apply::NextTurn,
    ),
    spec: (),
    get: |config| config.codemode.mode,
    set: |config, mode| config.codemode.mode = mode,
    validate: any_value,
};

static WEB_SEARCH_MODE: Setting<Config, WebSearchMode> = Setting {
    key: "web_search.mode",
    meta: meta(
        "tools",
        Some("Web search"),
        "Web search mode",
        "Auto uses the chat provider's own search when it has one, otherwise the backend.",
        Apply::NextSession,
    ),
    spec: (),
    get: |config| config.web_search.mode,
    set: |config, mode| config.web_search.mode = mode,
    validate: any_value,
};

static WEB_SEARCH_BACKEND: Setting<Config, SearchBackend> = Setting {
    key: "web_search.backend",
    meta: meta(
        "tools",
        Some("Web search"),
        "Search backend",
        "",
        Apply::NextSession,
    ),
    spec: (),
    get: |config| config.web_search.backend,
    set: |config, backend| config.web_search.backend = backend,
    validate: any_value,
};

static OPENAI_SEARCH_CONNECTION: Setting<Config, OpenAiSearchConnection> = Setting {
    key: "web_search.openai.connection",
    meta: meta(
        "tools",
        Some("Web search"),
        "OpenAI search connection",
        "Reach OpenAI search through the OpenAI API or a Codex sign-in.",
        Apply::NextSession,
    ),
    spec: (),
    get: |config| config.web_search.openai.connection,
    set: |config, connection| config.web_search.openai.connection = connection,
    validate: any_value,
};

static OPENAI_SEARCH_URL: Setting<Config, Option<String>> = Setting {
    key: "web_search.openai.api_base_url",
    meta: meta(
        "tools",
        Some("Web search"),
        "OpenAI search endpoint",
        "API origin and path prefix for OpenAI search; unset uses OpenAI's.",
        Apply::NextSession,
    ),
    spec: (),
    get: |config| config.web_search.openai.api_base_url.clone(),
    set: |config, url| config.web_search.openai.api_base_url = url,
    validate: endpoint_url,
};

static EXA_SEARCH_CONNECTION: Setting<Config, ExaSearchConnection> = Setting {
    key: "web_search.exa.connection",
    meta: meta(
        "tools",
        Some("Web search"),
        "Exa search connection",
        "Reach Exa through its HTTP API or its MCP server.",
        Apply::NextSession,
    ),
    spec: (),
    get: |config| config.web_search.exa.connection,
    set: |config, connection| config.web_search.exa.connection = connection,
    validate: any_value,
};

static EXA_SEARCH_URL: Setting<Config, Option<String>> = Setting {
    key: "web_search.exa.api_base_url",
    meta: meta(
        "tools",
        Some("Web search"),
        "Exa API endpoint",
        "API origin and path prefix for Exa; unset uses Exa's.",
        Apply::NextSession,
    ),
    spec: (),
    get: |config| config.web_search.exa.api_base_url.clone(),
    set: |config, url| config.web_search.exa.api_base_url = url,
    validate: endpoint_url,
};

static EXA_MCP_URL: Setting<Config, Option<String>> = Setting {
    key: "web_search.exa.mcp_url",
    meta: meta(
        "tools",
        Some("Web search"),
        "Exa MCP endpoint",
        "MCP server URL for Exa; unset uses Exa's.",
        Apply::NextSession,
    ),
    spec: (),
    get: |config| config.web_search.exa.mcp_url.clone(),
    set: |config, url| config.web_search.exa.mcp_url = url,
    validate: endpoint_url,
};

static BRAVE_SEARCH_URL: Setting<Config, Option<String>> = Setting {
    key: "web_search.brave.api_base_url",
    meta: meta(
        "tools",
        Some("Web search"),
        "Brave API endpoint",
        "API origin and path prefix for Brave; unset uses Brave's.",
        Apply::NextSession,
    ),
    spec: (),
    get: |config| config.web_search.brave.api_base_url.clone(),
    set: |config, url| config.web_search.brave.api_base_url = url,
    validate: endpoint_url,
};

static FIRECRAWL_SEARCH_URL: Setting<Config, Option<String>> = Setting {
    key: "web_search.firecrawl.api_base_url",
    meta: meta(
        "tools",
        Some("Web search"),
        "Firecrawl API endpoint",
        "API origin and path prefix for Firecrawl; unset uses Firecrawl's.",
        Apply::NextSession,
    ),
    spec: (),
    get: |config| config.web_search.firecrawl.api_base_url.clone(),
    set: |config, url| config.web_search.firecrawl.api_base_url = url,
    validate: endpoint_url,
};

static XAI_IMAGE_GENERATION: Setting<Config, bool> = Setting {
    key: "xai.image_generation",
    meta: meta(
        "tools",
        None,
        "SpaceXSI image generation",
        "Attach SpaceXSI hosted image generation on xAI create turns.",
        Apply::NextSession,
    ),
    spec: (),
    get: |config| config.xai_image_generation,
    set: |config, enabled| config.xai_image_generation = enabled,
    validate: any_value,
};

static WORKTREE_FROM_REMOTE: Setting<Config, bool> = Setting {
    key: "git.worktree_from_remote",
    meta: meta(
        "git",
        None,
        "Start worktrees from the remote",
        "Fetch the origin remote's default branch and start each new session worktree from it, instead of from your checkout's HEAD. Falls back to HEAD when there is no remote or the fetch fails.",
        Apply::NextSession,
    ),
    spec: (),
    get: |config| config.worktree_from_remote,
    set: |config, enabled| config.worktree_from_remote = enabled,
    validate: any_value,
};

/// Default for `push.grace_secs`, how long a request waits on the person
/// before the daemon pushes it.
//
// A guess: long enough for a person at the desk to answer before their
// phone buzzes, short enough that one away from it hears soon. To measure
// on the device (M7).
pub const DEFAULT_PUSH_GRACE_SECS: u64 = 10;

static PUSH_GRACE: Setting<Config, u64> = Setting {
    key: "push.grace_secs",
    meta: daemon_wide(meta(
        "notifications",
        None,
        "Push grace period",
        "Seconds a request waits for an answer before its push notification goes, so one answered at the desk doesn't buzz your phone. Applies once push is set up (rho daemon push setup).",
        Apply::Immediately,
    )),
    spec: IntegerSpec {
        min: 0,
        max: Some(3600),
        unit: Some(IntegerUnit::Seconds),
    },
    get: |config| config.push_grace_secs,
    set: |config, seconds| config.push_grace_secs = seconds,
    validate: any_value,
};

/// Changed only through `rho/auth/choose_store`, which checks the store
/// can be reached.
static CREDENTIAL_STORE: Setting<Config, Option<CredentialStoreBackend>> = Setting {
    key: "behavior.credential_store",
    // It names this machine's keyring or a file on it.
    meta: read_only(
        per_machine(daemon_wide(meta(
            "providers",
            None,
            "Credential store",
            "Unset uses the OS keyring.",
            Apply::Restart,
        ))),
        "rho/auth/choose_store",
    ),
    spec: (),
    get: |config| config.credential_store,
    set: |config, backend| config.credential_store = backend,
    validate: any_value,
};

/// Changed only through `rho/hooks/trust/set`, which an agent's connection
/// may not call: a hook runs commands as the user, outside the sandbox.
static TRUST_PROJECT_HOOKS: Setting<Config, Option<bool>> = Setting {
    key: "behavior.trust_project_hooks",
    // It speaks for the projects on this machine.
    meta: read_only(
        per_machine(daemon_wide(meta(
            "agent",
            None,
            "Trust projects' hooks",
            "Lets projects run commands as you.",
            Apply::NextSession,
        ))),
        "rho/hooks/trust/set",
    ),
    spec: (),
    get: |config| config.trust_project_hooks,
    set: |config, trusted| config.trust_project_hooks = trusted,
    validate: any_value,
};

/// Changed only through `rho/daemon/update`, which saves it once this
/// machine's rho switched.
static RELEASES: Setting<Config, Option<Releases>> = Setting {
    key: "behavior.releases",
    meta: read_only(
        per_machine(daemon_wide(meta(
            "agent",
            None,
            "Releases",
            "",
            Apply::Immediately,
        ))),
        "rho/daemon/update",
    ),
    spec: (),
    get: |config| config.releases,
    set: |config, releases| config.releases = releases,
    validate: any_value,
};

fn endpoint_url(url: &Option<String>) -> Result<(), String> {
    match url {
        Some(url) => super::parse_search_endpoint_url("endpoint", url)
            .map(|_| ())
            .map_err(|error| error.to_string()),
        None => Ok(()),
    }
}

pub(super) fn internal_agent_model(config: &Config, id: &str) -> Option<ModelSetting> {
    let selection = config.internal_agents.get(id)?;
    Some(match &selection.target {
        InternalAgentTarget::Rho(rho) => ModelSetting::Rho {
            provider: rho.provider.clone(),
            model: match selection.current_alias(&config.model_aliases) {
                Some(alias) => format!("@{alias}"),
                None => rho.model.clone(),
            },
            auth: rho.configured_auth().map(str::to_owned),
        },
        InternalAgentTarget::ClaudeCli { model } => ModelSetting::ClaudeCli {
            model: model.clone(),
        },
    })
}

/// Replaces an internal agent's model, keeping its reasoning override.
pub(super) fn set_internal_agent_model(config: &mut Config, id: &str, model: Option<ModelSetting>) {
    // A choice, or a reset, replaces an entry waiting for a conversation
    // model.
    config.waiting_internal_agents.remove(id);
    let Some(model) = model else {
        config.internal_agents.remove(id);
        return;
    };
    let reasoning = config
        .internal_agents
        .get(id)
        .and_then(|selection| selection.reasoning);
    let mut selection = match model {
        ModelSetting::Rho {
            provider,
            model,
            auth,
        } => {
            let (auth, source) = match auth {
                Some(auth) => (auth, AuthSource::Entry),
                None => {
                    crate::config::filled_in_auth(&provider, config.conversation_model.as_ref())
                }
            };
            InternalAgentModelConfig::on_rho(provider, model, auth, source)
        }
        ModelSetting::ClaudeCli { model } => InternalAgentModelConfig::claude_cli(model),
    };
    selection.reasoning = reasoning;
    config.internal_agents.insert(id.into(), selection);
}

fn internal_agent_reasoning(config: &Config, id: &str) -> Option<ReasoningLevel> {
    config.internal_agents.get(id)?.reasoning
}

/// Sets an internal agent's reasoning override. An agent without a model
/// has no entry to hold one, so the level waits for a model.
fn set_internal_agent_reasoning(config: &mut Config, id: &str, level: Option<ReasoningLevel>) {
    if let Some(selection) = config.internal_agents.get_mut(id) {
        selection.reasoning = level;
    }
}

#[cfg(test)]
#[path = "config_registry_tests.rs"]
mod tests;
