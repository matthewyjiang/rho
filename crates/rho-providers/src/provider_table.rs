//! Static provider descriptor table.
//!
//! Runtime shape, default model, auth modes, and catalog policy live on each
//! row so adding a provider is a single table entry rather than parallel match
//! arms across the crate.

use super::{
    AuthMode, BearerCredentialAcquisition, BrowserOAuthFlow, CatalogConstruction,
    CatalogLookupMode, CatalogReasoningPolicy, ModelIdCodec, OpenAiCompatibleApi,
    OpenAiRuntimeAuth, ProviderAuthKind, ProviderDescriptor, ProviderId, ProviderModelRefreshKind,
    ProviderModelSource, ProviderRuntime, ANTHROPIC_API_KEY_ACCOUNT, AWS_BEDROCK_API_KEY_ACCOUNT,
    CODEX_TOKENS_ACCOUNT, GITHUB_COPILOT_TOKENS_ACCOUNT, GOOGLE_API_KEY_ACCOUNT,
    KIMI_CODE_API_BASE, KIMI_TOKENS_ACCOUNT, META_API_BASE, META_API_KEY_ACCOUNT,
    META_MUSE_TOKENS_ACCOUNT, MINIMAX_API_BASE, MINIMAX_API_KEY_ACCOUNT, MISTRAL_API_BASE,
    MISTRAL_API_KEY_ACCOUNT, MOONSHOT_API_BASE, MOONSHOT_API_KEY_ACCOUNT, OLLAMA_API_BASE,
    OLLAMA_API_KEY_ACCOUNT, OLLAMA_CLOUD_API_BASE, OLLAMA_CLOUD_API_KEY_ACCOUNT,
    OPENAI_API_KEY_ACCOUNT, OPENCODE_API_BASE, OPENCODE_API_KEY_ACCOUNT, OPENCODE_GO_API_BASE,
    OPENCODE_GO_API_KEY_ACCOUNT, OPENROUTER_API_BASE, OPENROUTER_API_KEY_ACCOUNT,
    OPENROUTER_OAUTH_KEY_ACCOUNT, POOLSIDE_API_BASE, POOLSIDE_API_KEY_ACCOUNT,
    QWEN_TOKEN_PLAN_API_BASE, QWEN_TOKEN_PLAN_API_KEY_ACCOUNT, TYPESAFE_API_BASE,
    TYPESAFE_API_KEY_ACCOUNT, XAI_API_KEY_ACCOUNT, XAI_TOKENS_ACCOUNT,
};
use crate::openai_compatible_dialect::OpenAiCompatibleDialect;

pub const PROVIDERS: &[ProviderDescriptor] = &[
    ProviderDescriptor {
        id: ProviderId::Ollama,
        runtime: ProviderRuntime::OpenAiCompatible {
            dialect: OpenAiCompatibleDialect::Standard,
            default_api_base: OLLAMA_API_BASE,
            catalog_construction: CatalogConstruction::Runtime,
        },
        name: "ollama",
        display_name: "Ollama",
        auth_modes: &[
        AuthMode {
            id: "none",
            login_label: "No authentication required",
            auth_kind: ProviderAuthKind::None,
        },
        AuthMode {
            id: "ollama-api-key",
            login_label: "Ollama API key",
            auth_kind: ProviderAuthKind::ApiKey {
            env_var: "RHO_OLLAMA_API_KEY",
            account: OLLAMA_API_KEY_ACCOUNT,
            entry_label: "Ollama API key",
            missing_message: "missing Ollama API key; run /login ollama in the TUI or set RHO_OLLAMA_API_KEY as a CI/dev override",
        },
        }
        ],
        model_source: ProviderModelSource::CachedProviderModels,
        model_refresh: Some(ProviderModelRefreshKind::Ollama),
        model_id_codec: ModelIdCodec::Plain,
        metadata_upstream: "ollama",
        // Same OpenAI-compatible API as Ollama Cloud: reasoning_effort including "none".
        // Local models are often missing from models.dev. Unknown models still send
        // effort, constrained to Ollama's accepted values (low/medium/high/max/none).
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::OffAsNone,
        default_model: None,
    },
    ProviderDescriptor {
        id: ProviderId::OllamaCloud,
        runtime: ProviderRuntime::OpenAiCompatible {
            dialect: OpenAiCompatibleDialect::Standard,
            default_api_base: OLLAMA_CLOUD_API_BASE,
            catalog_construction: CatalogConstruction::Runtime,
        },
        name: "ollama-cloud",
        display_name: "Ollama Cloud",
        auth_modes: &[
        AuthMode {
            id: "ollama-cloud-api-key",
            login_label: "Ollama Cloud API key",
            auth_kind: ProviderAuthKind::ApiKey {
            env_var: "OLLAMA_API_KEY",
            account: OLLAMA_CLOUD_API_KEY_ACCOUNT,
            entry_label: "Ollama Cloud API key",
            missing_message: "missing Ollama Cloud API key; run /login ollama-cloud in the TUI or set OLLAMA_API_KEY as a CI/dev override",
        },
        },
        AuthMode {
            id: "ollama-cloud-device",
            login_label: "Ollama Cloud device key",
            auth_kind: ProviderAuthKind::OllamaDeviceKey {
                missing_message: "not signed in to the Ollama Cloud device key; run /login ollama-cloud in the TUI and choose Device Key",
            },
        }
        ],
        model_source: ProviderModelSource::CachedProviderModels,
        model_refresh: Some(ProviderModelRefreshKind::OpenAiCompatible),
        model_id_codec: ModelIdCodec::Plain,
        // models.dev catalogs cloud models under `ollama-cloud`, not `ollama`.
        metadata_upstream: "ollama-cloud",
        // Ollama's OpenAI-compatible API accepts reasoning_effort including "none".
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::OffAsNone,
        default_model: None,
    },
    ProviderDescriptor {
        id: ProviderId::OpenAi,
        runtime: ProviderRuntime::OpenAi {
            auth_mode: OpenAiRuntimeAuth::ApiKey,
        },
        name: "openai",
        display_name: "OpenAI",
        auth_modes: &[
        AuthMode {
            id: "api-key",
            login_label: "OpenAI API key",
            auth_kind: ProviderAuthKind::ApiKey {
            env_var: "OPENAI_API_KEY",
            account: OPENAI_API_KEY_ACCOUNT,
            entry_label: "OpenAI API key",
            missing_message: "missing OpenAI API key; run /login openai in the TUI or set OPENAI_API_KEY as a CI/dev override",
        },
        }
        ],
        model_source: ProviderModelSource::CachedProviderModels,
        model_refresh: Some(ProviderModelRefreshKind::OpenAi),
        model_id_codec: ModelIdCodec::Plain,
        metadata_upstream: "openai",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::ExactAdvertised,
        default_model: Some("gpt-6.2-astra"),
    },
    ProviderDescriptor {
        id: ProviderId::OpenAiCodex,
        runtime: ProviderRuntime::OpenAi {
            auth_mode: OpenAiRuntimeAuth::Codex,
        },
        name: "openai-codex",
        display_name: "OpenAI Codex",
        auth_modes: &[
        AuthMode {
            id: "codex",
            login_label: "Codex OAuth",
            auth_kind: ProviderAuthKind::CodexOAuth {
            env_var: "CODEX_ACCESS_TOKEN",
            account: CODEX_TOKENS_ACCOUNT,
            missing_message: "missing Codex OAuth credentials; run /login openai-codex in the TUI or set CODEX_ACCESS_TOKEN as a CI/dev override",
        },
        }
        ],
        model_source: ProviderModelSource::StaticCatalog,
        model_refresh: None,
        model_id_codec: ModelIdCodec::Plain,
        metadata_upstream: "openai",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::ExactAdvertised,
        default_model: None,
    },
    ProviderDescriptor {
        id: ProviderId::Anthropic,
        runtime: ProviderRuntime::Anthropic,
        name: "anthropic",
        display_name: "Anthropic",
        auth_modes: &[
        AuthMode {
            id: "anthropic-api-key",
            login_label: "Anthropic API key",
            auth_kind: ProviderAuthKind::ApiKey {
            env_var: "ANTHROPIC_API_KEY",
            account: ANTHROPIC_API_KEY_ACCOUNT,
            entry_label: "Anthropic API key",
            missing_message: "missing Anthropic API key; run /login anthropic in the TUI or set ANTHROPIC_API_KEY as a CI/dev override",
        },
        }
        ],
        model_source: ProviderModelSource::CachedProviderModels,
        model_refresh: Some(ProviderModelRefreshKind::Anthropic),
        model_id_codec: ModelIdCodec::Plain,
        metadata_upstream: "anthropic",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::Unknown,
        default_model: Some("claude-sonnet-4-5"),
    },
    // Off until `[providers.aws-bedrock]` is configured, which `/login
    // aws-bedrock` writes. AWS login stores nothing: requests sign with what
    // `aws configure export-credentials` prints for the chosen profile.
    ProviderDescriptor {
        id: ProviderId::Bedrock,
        runtime: ProviderRuntime::Bedrock,
        name: "aws-bedrock",
        display_name: "AWS Bedrock",
        auth_modes: &[
            // First, so a key wins when no auth is chosen: nobody has one by
            // accident, while any machine may hold an AWS login.
            // Receipt: Bedrock API keys are sent as `Authorization: Bearer
            // <key>` and the AWS SDKs read them from AWS_BEARER_TOKEN_BEDROCK;
            // they work on Bedrock and Bedrock Runtime actions, so on
            // ListInferenceProfiles and the Messages API both (AWS Bedrock
            // user guide, "Use an API key").
            AuthMode {
                id: "aws-bedrock-api-key",
                login_label: "Bedrock API key",
                auth_kind: ProviderAuthKind::ApiKey {
                    env_var: "AWS_BEARER_TOKEN_BEDROCK",
                    account: AWS_BEDROCK_API_KEY_ACCOUNT,
                    entry_label: "Bedrock API key",
                    missing_message: "missing Bedrock API key; run /login aws-bedrock in the TUI or set AWS_BEARER_TOKEN_BEDROCK as a CI/dev override",
                },
            },
            AuthMode {
                id: "aws-login",
                login_label: "AWS login",
                auth_kind: ProviderAuthKind::AwsCli {
                    missing_message: "AWS Bedrock is not set up; run /login aws-bedrock in the TUI",
                },
            },
        ],
        model_source: ProviderModelSource::CachedProviderModels,
        model_refresh: Some(ProviderModelRefreshKind::Bedrock),
        model_id_codec: ModelIdCodec::Plain,
        // models.dev catalogs Bedrock's profile ids, with their prices,
        // under `amazon-bedrock`.
        metadata_upstream: "amazon-bedrock",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::Unknown,
        default_model: None,
    },
    ProviderDescriptor {
        id: ProviderId::Google,
        runtime: ProviderRuntime::Google,
        name: "google",
        display_name: "Google",
        auth_modes: &[
        AuthMode {
            id: "google-api-key",
            login_label: "Gemini API key",
            auth_kind: ProviderAuthKind::ApiKey {
            env_var: "GEMINI_API_KEY",
            account: GOOGLE_API_KEY_ACCOUNT,
            entry_label: "Gemini API key",
            missing_message: "missing Gemini API key; run /login google in the TUI or set GEMINI_API_KEY as a CI/dev override",
        },
        }
        ],
        model_source: ProviderModelSource::CachedProviderModels,
        model_refresh: Some(ProviderModelRefreshKind::Google),
        model_id_codec: ModelIdCodec::Plain,
        metadata_upstream: "google",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::ExactAdvertised,
        default_model: Some("gemini-3.1-flash-lite"),
    },
    ProviderDescriptor {
        id: ProviderId::GithubCopilot,
        runtime: ProviderRuntime::GithubCopilot,
        name: "github-copilot",
        display_name: "GitHub Copilot",
        auth_modes: &[
        AuthMode {
            id: "github-copilot",
            login_label: "GitHub Copilot device login",
            auth_kind: ProviderAuthKind::GithubCopilotDevice {
            env_var: "GITHUB_COPILOT_TOKEN",
            account: GITHUB_COPILOT_TOKENS_ACCOUNT,
            missing_message: "missing GitHub Copilot credentials; run /login github-copilot in the TUI or set GITHUB_COPILOT_TOKEN as a CI/dev override",
        },
        }
        ],
        model_source: ProviderModelSource::CachedProviderModels,
        model_refresh: Some(ProviderModelRefreshKind::GithubCopilot),
        model_id_codec: ModelIdCodec::Plain,
        metadata_upstream: "github-copilot",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::NotConfigurable,
        default_model: None,
    },
    ProviderDescriptor {
        id: ProviderId::Moonshot,
        runtime: ProviderRuntime::OpenAiCompatible {
            dialect: OpenAiCompatibleDialect::Moonshot,
            default_api_base: MOONSHOT_API_BASE,
            catalog_construction: CatalogConstruction::Runtime,
        },
        name: "moonshot",
        display_name: "Moonshot AI",
        auth_modes: &[
        AuthMode {
            id: "moonshot-api-key",
            login_label: "Moonshot API key",
            auth_kind: ProviderAuthKind::ApiKey {
            env_var: "MOONSHOT_API_KEY",
            account: MOONSHOT_API_KEY_ACCOUNT,
            entry_label: "Moonshot API key",
            missing_message: "missing Moonshot API key; run /login moonshot in the TUI or set MOONSHOT_API_KEY as a CI/dev override",
        },
        }
        ],
        model_source: ProviderModelSource::CachedProviderModels,
        model_refresh: Some(ProviderModelRefreshKind::OpenAiCompatible),
        model_id_codec: ModelIdCodec::Plain,
        metadata_upstream: "moonshotai",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::ExactAdvertised,
        default_model: None,
    },
    ProviderDescriptor {
        id: ProviderId::Poolside,
        runtime: ProviderRuntime::OpenAiCompatible {
            dialect: OpenAiCompatibleDialect::Poolside,
            default_api_base: POOLSIDE_API_BASE,
            catalog_construction: CatalogConstruction::Runtime,
        },
        name: "poolside",
        display_name: "Poolside",
        auth_modes: &[
        AuthMode {
            id: "poolside-api-key",
            login_label: "Poolside API key",
            auth_kind: ProviderAuthKind::ApiKey {
            env_var: "POOLSIDE_API_KEY",
            account: POOLSIDE_API_KEY_ACCOUNT,
            entry_label: "Poolside API key",
            missing_message: "missing Poolside API key; run /login poolside in the TUI or set POOLSIDE_API_KEY as a CI/dev override",
        },
        }
        ],
        model_source: ProviderModelSource::CachedProviderModels,
        model_refresh: Some(ProviderModelRefreshKind::OpenAiCompatible),
        model_id_codec: ModelIdCodec::ProviderPrefixed,
        metadata_upstream: "poolside",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::OffOrMax,
        default_model: None,
    },
    ProviderDescriptor {
        id: ProviderId::OpenRouter,
        runtime: ProviderRuntime::OpenAiCompatible {
            dialect: OpenAiCompatibleDialect::OpenRouter,
            default_api_base: OPENROUTER_API_BASE,
            catalog_construction: CatalogConstruction::Runtime,
        },
        name: "openrouter",
        display_name: "OpenRouter",
        auth_modes: &[
        AuthMode {
            id: "openrouter-api-key",
            login_label: "OpenRouter API key",
            auth_kind: ProviderAuthKind::ApiKey {
            env_var: "OPENROUTER_API_KEY",
            account: OPENROUTER_API_KEY_ACCOUNT,
            entry_label: "OpenRouter API key",
            missing_message: "missing OpenRouter API key; run /login openrouter in the TUI or set OPENROUTER_API_KEY as a CI/dev override",
        },
        },
        AuthMode {
            id: "openrouter-oauth",
            login_label: "OpenRouter OAuth",
            auth_kind: ProviderAuthKind::BearerCredential {
            env_var: "OPENROUTER_API_KEY",
            account: OPENROUTER_OAUTH_KEY_ACCOUNT,
            missing_message: "missing OpenRouter OAuth credentials; run /login openrouter-oauth in the TUI or set OPENROUTER_API_KEY as a CI/dev override",
            acquisition: BearerCredentialAcquisition::BrowserOAuth(BrowserOAuthFlow::OpenRouter),
        },
        }
        ],
        model_source: ProviderModelSource::CachedProviderModels,
        model_refresh: Some(ProviderModelRefreshKind::OpenAiCompatible),
        model_id_codec: ModelIdCodec::Plain,
        metadata_upstream: "openrouter",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::OffAsNone,
        default_model: None,
    },
    ProviderDescriptor {
        id: ProviderId::KimiCode,
        runtime: ProviderRuntime::OpenAiCompatible {
            dialect: OpenAiCompatibleDialect::KimiCode,
            default_api_base: KIMI_CODE_API_BASE,
            catalog_construction: CatalogConstruction::Runtime,
        },
        name: "kimi-code",
        display_name: "Kimi Code",
        auth_modes: &[
        AuthMode {
            id: "kimi-oauth",
            login_label: "Kimi Code OAuth",
            auth_kind: ProviderAuthKind::KimiOAuth {
            env_var: "KIMI_ACCESS_TOKEN",
            account: KIMI_TOKENS_ACCOUNT,
            missing_message: "missing Kimi OAuth credentials; run /login kimi-code or set KIMI_ACCESS_TOKEN as a CI/dev override",
        },
        }
        ],
        model_source: ProviderModelSource::CachedProviderModels,
        model_refresh: Some(ProviderModelRefreshKind::OpenAiCompatible),
        model_id_codec: ModelIdCodec::Plain,
        metadata_upstream: "moonshotai",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::OffByAdvertisedToggle,
        default_model: None,
    },
    ProviderDescriptor {
        id: ProviderId::QwenTokenPlan,
        runtime: ProviderRuntime::OpenAiCompatible {
            dialect: OpenAiCompatibleDialect::QwenTokenPlan,
            default_api_base: QWEN_TOKEN_PLAN_API_BASE,
            catalog_construction: CatalogConstruction::Runtime,
        },
        name: "qwen-token-plan",
        display_name: "Qwen Token Plan",
        auth_modes: &[
        AuthMode {
            id: "qwen-token-plan-api-key",
            login_label: "Qwen Token Plan API key",
            auth_kind: ProviderAuthKind::ApiKey {
            env_var: "QWEN_TOKEN_PLAN_API_KEY",
            account: QWEN_TOKEN_PLAN_API_KEY_ACCOUNT,
            entry_label: "Qwen Token Plan API key",
            missing_message: "missing Qwen Token Plan API key; run /login qwen-token-plan in the TUI or set QWEN_TOKEN_PLAN_API_KEY as a CI/dev override",
        },
        }
        ],
        model_source: ProviderModelSource::CachedProviderModels,
        model_refresh: Some(ProviderModelRefreshKind::OpenAiCompatible),
        model_id_codec: ModelIdCodec::Plain,
        metadata_upstream: "alibaba-token-plan",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::ExactAdvertised,
        default_model: None,
    },
    ProviderDescriptor {
        id: ProviderId::Meta,
        runtime: ProviderRuntime::OpenAiCompatible {
            dialect: OpenAiCompatibleDialect::Standard,
            default_api_base: META_API_BASE,
            catalog_construction: CatalogConstruction::Runtime,
        },
        name: "meta",
        display_name: "Meta",
        auth_modes: &[
            AuthMode {
                id: "meta-api-key",
                login_label: "Meta API key",
                auth_kind: ProviderAuthKind::ApiKey {
                    env_var: "MODEL_API_KEY",
                    account: META_API_KEY_ACCOUNT,
                    entry_label: "Meta API key",
                    missing_message: "missing Meta API key; run /login meta-api-key in the TUI or set MODEL_API_KEY as a CI/dev override",
                },
            },
            AuthMode {
                id: "meta-muse",
                login_label: "Muse subscription",
                auth_kind: ProviderAuthKind::MetaOAuth {
                    env_var: "META_API_KEY",
                    account: META_MUSE_TOKENS_ACCOUNT,
                    missing_message: "missing Muse subscription credentials; run /login meta-muse in the TUI or set META_API_KEY as a CI/dev override",
                },
            },
        ],
        model_source: ProviderModelSource::CachedProviderModels,
        model_refresh: Some(ProviderModelRefreshKind::OpenAiCompatible),
        model_id_codec: ModelIdCodec::Plain,
        metadata_upstream: "meta",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::ExactAdvertised,
        default_model: Some("muse-spark-1.2"),
    },
    ProviderDescriptor {
        id: ProviderId::OpenCodeGo,
        runtime: ProviderRuntime::OpenAiCompatible {
            dialect: OpenAiCompatibleDialect::Standard,
            default_api_base: OPENCODE_GO_API_BASE,
            catalog_construction: CatalogConstruction::PreferModelsDevNpm,
        },
        name: "opencode-go",
        display_name: "OpenCode Go",
        auth_modes: &[AuthMode {
            id: "opencode-go-api-key",
            login_label: "OpenCode Go API key",
            auth_kind: ProviderAuthKind::ApiKey {
                env_var: "OPENCODE_API_KEY",
                account: OPENCODE_GO_API_KEY_ACCOUNT,
                entry_label: "OpenCode Go API key",
                missing_message: "missing OpenCode Go API key; run /login opencode-go in the TUI or set OPENCODE_API_KEY as a CI/dev override",
            },
        }],
        model_source: ProviderModelSource::CachedProviderModels,
        model_refresh: Some(ProviderModelRefreshKind::OpenAiCompatible),
        model_id_codec: ModelIdCodec::Plain,
        metadata_upstream: "opencode-go",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::ExactAdvertised,
        default_model: None,
    },
    ProviderDescriptor {
        id: ProviderId::OpenCode,
        runtime: ProviderRuntime::OpenAiCompatible {
            dialect: OpenAiCompatibleDialect::Standard,
            default_api_base: OPENCODE_API_BASE,
            catalog_construction: CatalogConstruction::PreferModelsDevNpm,
        },
        name: "opencode",
        display_name: "OpenCode Zen",
        auth_modes: &[AuthMode {
            id: "opencode-api-key",
            login_label: "OpenCode Zen API key",
            auth_kind: ProviderAuthKind::ApiKey {
                // Go already owns OPENCODE_API_KEY. A separate variable keeps
                // one export from listing both gateways' models.
                env_var: "OPENCODE_ZEN_API_KEY",
                account: OPENCODE_API_KEY_ACCOUNT,
                entry_label: "OpenCode Zen API key",
                missing_message: "missing OpenCode Zen API key; run /login opencode in the TUI or set OPENCODE_ZEN_API_KEY as a CI/dev override",
            },
        }],
        model_source: ProviderModelSource::CachedProviderModels,
        model_refresh: Some(ProviderModelRefreshKind::OpenAiCompatiblePaid),
        model_id_codec: ModelIdCodec::Plain,
        metadata_upstream: "opencode",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::ExactAdvertised,
        default_model: None,
    },
    ProviderDescriptor {
        id: ProviderId::MiniMax,
        runtime: ProviderRuntime::OpenAiCompatible {
            dialect: OpenAiCompatibleDialect::Standard,
            default_api_base: MINIMAX_API_BASE,
            catalog_construction: CatalogConstruction::Runtime,
        },
        name: "minimax",
        display_name: "MiniMax",
        auth_modes: &[AuthMode {
            id: "minimax-api-key",
            login_label: "MiniMax API key",
            auth_kind: ProviderAuthKind::ApiKey {
                env_var: "MINIMAX_API_KEY",
                account: MINIMAX_API_KEY_ACCOUNT,
                entry_label: "MiniMax API key",
                missing_message: "missing MiniMax API key; run /login minimax in the TUI or set MINIMAX_API_KEY as a CI/dev override",
            },
        }],
        model_source: ProviderModelSource::CachedProviderModels,
        model_refresh: Some(ProviderModelRefreshKind::AnthropicCompatible),
        model_id_codec: ModelIdCodec::Plain,
        metadata_upstream: "minimax",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::AnthropicMessages,
        catalog_reasoning: CatalogReasoningPolicy::ExactAdvertised,
        default_model: Some("MiniMax-M3"),
    },
    ProviderDescriptor {
        id: ProviderId::Mistral,
        runtime: ProviderRuntime::OpenAiCompatible {
            dialect: OpenAiCompatibleDialect::Mistral,
            default_api_base: MISTRAL_API_BASE,
            catalog_construction: CatalogConstruction::Runtime,
        },
        name: "mistral",
        display_name: "Mistral AI",
        auth_modes: &[AuthMode {
            id: "mistral-api-key",
            login_label: "Mistral API key",
            auth_kind: ProviderAuthKind::ApiKey {
                env_var: "MISTRAL_API_KEY",
                account: MISTRAL_API_KEY_ACCOUNT,
                entry_label: "Mistral API key",
                missing_message: "missing Mistral API key; run /login mistral in the TUI or set MISTRAL_API_KEY as a CI/dev override",
            },
        }],
        model_source: ProviderModelSource::CachedProviderModels,
        model_refresh: Some(ProviderModelRefreshKind::OpenAiCompatible),
        model_id_codec: ModelIdCodec::Plain,
        metadata_upstream: "mistral",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        // models.dev advertises per-model `reasoning_effort` values, and they
        // differ: Small and Medium take none/high, Large 4 low/medium/high.
        catalog_reasoning: CatalogReasoningPolicy::ExactAdvertised,
        default_model: Some("mistral-medium-latest"),
    },
    // Decision models only (Jev). No static catalog entries and no refresh, so
    // chat model lists never show it.
    ProviderDescriptor {
        id: ProviderId::TypeSafe,
        runtime: ProviderRuntime::SystemOne {
            default_api_base: TYPESAFE_API_BASE,
        },
        name: "typesafe",
        display_name: "TypeSafe",
        auth_modes: &[AuthMode {
            id: "typesafe-api-key",
            login_label: "TypeSafe API key",
            auth_kind: ProviderAuthKind::ApiKey {
                env_var: "TYPESAFE_API_KEY",
                account: TYPESAFE_API_KEY_ACCOUNT,
                entry_label: "TypeSafe API key",
                missing_message: "missing TypeSafe API key; run /login typesafe in the TUI or set TYPESAFE_API_KEY as a CI/dev override",
            },
        }],
        model_source: ProviderModelSource::StaticCatalog,
        model_refresh: None,
        model_id_codec: ModelIdCodec::Plain,
        metadata_upstream: "typesafe",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::ExactAdvertised,
        default_model: None,
    },
    ProviderDescriptor {
        id: ProviderId::Xai,
        runtime: ProviderRuntime::Xai,
        name: "xai",
        display_name: "SpaceXSI",
        auth_modes: &[
        AuthMode {
            id: "xai-api-key",
            login_label: "SpaceXSI API key",
            auth_kind: ProviderAuthKind::ApiKey {
            env_var: "XAI_API_KEY",
            account: XAI_API_KEY_ACCOUNT,
            entry_label: "SpaceXSI API key",
            missing_message: "missing SpaceXSI API key; run /login xai in the TUI or set XAI_API_KEY as a CI/dev override",
        },
        },
        AuthMode {
            id: "xai-oauth",
            login_label: "SpaceXSI OAuth",
            auth_kind: ProviderAuthKind::XaiOAuth {
            env_var: "XAI_ACCESS_TOKEN",
            account: XAI_TOKENS_ACCOUNT,
            missing_message: "missing SpaceXSI OAuth credentials; run /login xai-oauth in the TUI or set XAI_ACCESS_TOKEN as a CI/dev override",
        },
        }
        ],
        model_source: ProviderModelSource::StaticCatalog,
        model_refresh: None,
        model_id_codec: ModelIdCodec::Plain,
        metadata_upstream: "xai",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::OffByAdvertisedToggle,
        default_model: None,
    },
];
