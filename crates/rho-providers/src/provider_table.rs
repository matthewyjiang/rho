//! Built-in providers that are not in a file yet (see `provider_files`).
//!
//! Runtime shape, default model, auth modes, and catalog policy live on each
//! row so adding a provider is a single table entry rather than parallel match
//! arms across the crate.

use super::{
    AuthMode, CatalogLookupMode, CatalogReasoningPolicy, ModelIdCodec, OpenAiCompatibleApi,
    OpenAiRuntimeAuth, ProviderAuthKind, ProviderDescriptor, ProviderModelRefreshKind,
    ProviderModelSource, ProviderRuntime, AWS_BEDROCK_API_KEY_ACCOUNT, CODEX_TOKENS_ACCOUNT,
    GITHUB_COPILOT_TOKENS_ACCOUNT, GOOGLE_API_KEY_ACCOUNT, OPENAI_API_KEY_ACCOUNT,
    XAI_API_KEY_ACCOUNT, XAI_TOKENS_ACCOUNT,
};

pub(super) const IN_RUST: &[ProviderDescriptor] = &[
    ProviderDescriptor {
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
        login_entry: None,
        prices: None,
        metadata_upstream: "openai",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::ExactAdvertised,
        default_model: Some("gpt-6.2-astra"),
    },
    ProviderDescriptor {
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
        login_entry: None,
        prices: None,
        metadata_upstream: "openai",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::ExactAdvertised,
        default_model: None,
    },
    // Off until `[providers.aws-bedrock]` is configured, which `/login
    // aws-bedrock` writes. AWS login stores nothing: requests sign with what
    // `aws configure export-credentials` prints for the chosen profile.
    ProviderDescriptor {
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
                    missing_message: "missing Bedrock API key; sign in to AWS Bedrock, or set AWS_BEARER_TOKEN_BEDROCK as a CI/dev override",
                },
            },
            AuthMode {
                id: "aws-login",
                login_label: "AWS login",
                auth_kind: ProviderAuthKind::AwsCli {
                    missing_message: "AWS Bedrock is not set up; sign in to it first",
                },
            },
        ],
        model_source: ProviderModelSource::CachedProviderModels,
        model_refresh: Some(ProviderModelRefreshKind::Bedrock),
        model_id_codec: ModelIdCodec::Plain,
        // models.dev catalogs Bedrock's profile ids, with their prices,
        // under `amazon-bedrock`.
        login_entry: None,
        prices: None,
        metadata_upstream: "amazon-bedrock",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::Unknown,
        default_model: None,
    },
    ProviderDescriptor {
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
        login_entry: None,
        prices: None,
        metadata_upstream: "google",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::ExactAdvertised,
        default_model: Some("gemini-3.1-flash-lite"),
    },
    ProviderDescriptor {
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
        login_entry: None,
        prices: None,
        metadata_upstream: "github-copilot",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::NotConfigurable,
        default_model: None,
    },
    ProviderDescriptor {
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
        login_entry: None,
        prices: None,
        metadata_upstream: "xai",
        catalog_lookup: CatalogLookupMode::Slug,
        bound_endpoint: None,
        openai_compatible_api: OpenAiCompatibleApi::ChatCompletions,
        catalog_reasoning: CatalogReasoningPolicy::OffByAdvertisedToggle,
        default_model: None,
    },
];
