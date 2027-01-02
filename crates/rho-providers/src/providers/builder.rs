use std::{collections::BTreeSet, fmt, sync::Arc, time::Duration};

use rho_sdk::SecretString;
use url::Url;

use crate::{
    auth::{github_copilot_token::GitHubCopilotAuthManager, xai_token::XaiAuthManager},
    model::{models_dev::CatalogSdkAdapter, ModelError},
    openai_compatible_dialect::OpenAiCompatibleDialect,
    provider::{
        self, CatalogConstruction, OpenAiCompatibleApi, OpenAiRuntimeAuth, ProviderAuthKind,
        ProviderRuntime,
    },
    providers::{
        anthropic::AnthropicProvider,
        bedrock::{BedrockAuth, BedrockTransport},
        github_copilot::GitHubCopilotProvider,
        google::{GoogleProvider, API_BASE as GOOGLE_API_BASE},
        openai::{auth::Auth, OpenAiProvider},
        openai_compatible::{CompatibleAuth, OpenAiCompatibleProvider},
        request_body::{EndpointCompression, RequestCompression},
        xai::XaiProvider,
    },
    reasoning::ReasoningLevel,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const OPENAI_API_BASE: &str = "https://api.openai.com/v1";
const OPENAI_CODEX_API_BASE: &str = "https://chatgpt.com/backend-api/codex";
const ANTHROPIC_API_BASE: &str = "https://api.anthropic.com/v1";
const XAI_API_BASE: &str = "https://api.x.ai/v1";

/// Provider construction values derived explicitly from application config.
///
/// This type contains no credentials and never reads process environment or an
/// OS credential store. Endpoint and timeout overrides are opt-in and typed so
/// construction cannot confuse positional strings or durations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderBuildOptions {
    profile: provider::ResolvedProviderProfile,
    model: String,
    endpoint: Option<Url>,
    request_timeout: Option<Duration>,
    request_compression: EndpointCompression,
    /// Prefer provider-hosted web search when the transport supports it.
    hosted_web_search: bool,
    /// Function tool names advertised as async on Responses when the model allows it.
    async_tools: BTreeSet<String>,
    /// Prefer xAI hosted image generation when the transport supports it.
    hosted_image_generation: bool,
    /// The AWS profile Bedrock exports credentials for.
    aws_profile: Option<String>,
    /// The AWS region Bedrock requests go to.
    aws_region: Option<String>,
}

impl ProviderBuildOptions {
    /// The reasoning argument is retained for application bootstrap compatibility.
    /// Providers intentionally do not cache it; each request owns its reasoning level.
    pub fn new(
        provider: impl Into<String>,
        model: impl Into<String>,
        _reasoning: ReasoningLevel,
    ) -> Result<Self, ModelError> {
        let provider = provider.into();
        let model = model.into();
        if provider.trim().is_empty() {
            return Err(ModelError::InvalidResponse(
                "provider name must not be empty".into(),
            ));
        }
        if model.trim().is_empty() {
            return Err(ModelError::InvalidResponse(
                "model name must not be empty".into(),
            ));
        }
        let profile = provider::resolve_provider_reference(&provider)
            .map_err(|error| ModelError::InvalidResponse(error.to_string()))?;
        Ok(Self {
            profile,
            model,
            endpoint: None,
            request_timeout: None,
            request_compression: EndpointCompression::Verified,
            hosted_web_search: true,
            async_tools: BTreeSet::new(),
            hosted_image_generation: true,
            aws_profile: None,
            aws_region: None,
        })
    }

    /// Selects an auth profile registered for this provider (or a same-runtime legacy profile).
    pub fn with_auth(mut self, auth: impl Into<String>) -> Result<Self, ModelError> {
        let auth = auth.into();
        self.profile = provider::resolve_profile(self.profile.provider_name(), &auth)
            .map_err(|error| ModelError::InvalidResponse(error.to_string()))?;
        Ok(self)
    }

    /// Overrides the provider API base or chat endpoint.
    pub fn endpoint(mut self, endpoint: Url) -> Result<Self, ModelError> {
        if !matches!(endpoint.scheme(), "http" | "https") {
            return Err(ModelError::InvalidResponse(
                "provider endpoint must use http or https".into(),
            ));
        }
        self.endpoint = Some(endpoint);
        Ok(self)
    }

    /// Bounds the complete HTTP request, including streamed response delivery.
    pub fn request_timeout(mut self, timeout: Duration) -> Result<Self, ModelError> {
        if timeout.is_zero() {
            return Err(ModelError::InvalidResponse(
                "provider request timeout must be greater than zero".into(),
            ));
        }
        self.request_timeout = Some(timeout);
        Ok(self)
    }

    /// Compresses large JSON request bodies to a custom OpenAI-compatible host
    /// with `compression`, which the host must decode.
    ///
    /// Built-in providers keep their verified endpoint allowlist, so this
    /// fails for them rather than being silently ignored.
    pub fn request_compression(
        mut self,
        compression: RequestCompression,
    ) -> Result<Self, ModelError> {
        if !self.profile.provider.is_custom_openai_compatible() {
            return Err(ModelError::InvalidResponse(format!(
                "request compression is configurable only for custom providers, not '{}'",
                self.profile.provider_name()
            )));
        }
        self.request_compression = EndpointCompression::Configured(compression);
        Ok(self)
    }

    /// Prefer the chat provider's hosted web search tool when supported.
    pub fn hosted_web_search(mut self, enabled: bool) -> Self {
        self.hosted_web_search = enabled;
        self
    }

    /// Function tools to advertise as async on Responses (GPT-6 family).
    pub fn async_tools(mut self, names: impl IntoIterator<Item = String>) -> Self {
        self.async_tools = names.into_iter().collect();
        self
    }

    /// Prefer xAI's hosted image generation tool when supported.
    pub fn hosted_image_generation(mut self, enabled: bool) -> Self {
        self.hosted_image_generation = enabled;
        self
    }

    /// Signs Bedrock requests as AWS profile `profile` instead of the one
    /// `AWS_PROFILE` selects. Fails for providers that do not sign with AWS
    /// credentials, rather than being silently ignored.
    pub fn aws_profile(mut self, profile: impl Into<String>) -> Result<Self, ModelError> {
        if self.profile.provider.runtime != ProviderRuntime::Bedrock {
            return Err(ModelError::InvalidResponse(format!(
                "an AWS profile is configurable only for aws-bedrock, not '{}'",
                self.profile.provider_name()
            )));
        }
        self.aws_profile = Some(profile.into());
        Ok(self)
    }

    /// Sends Bedrock requests to `region` instead of the one `AWS_REGION`
    /// selects. Fails for providers that do not run on AWS.
    pub fn aws_region(mut self, region: impl Into<String>) -> Result<Self, ModelError> {
        if self.profile.provider.runtime != ProviderRuntime::Bedrock {
            return Err(ModelError::InvalidResponse(format!(
                "an AWS region is configurable only for aws-bedrock, not '{}'",
                self.profile.provider_name()
            )));
        }
        self.aws_region = Some(region.into());
        Ok(self)
    }

    pub(crate) fn provider(&self) -> &str {
        self.profile.provider_name()
    }

    /// Awaits the models.dev hydrate when the resolved provider picks its
    /// wire adapter from the catalog `npm` mapping instead of its declared
    /// runtime; a no-op for every other provider.
    ///
    /// The hydrate is bounded and stays cache-only offline, leaving
    /// construction on the declared-runtime fallback.
    pub async fn ensure_catalog_for_construction(&self) {
        if self.profile.provider.runtime.catalog_construction()
            == CatalogConstruction::PreferModelsDevNpm
        {
            crate::model::models_dev::ensure_models_dev_catalog().await;
        }
    }

    pub(crate) fn profile(&self) -> provider::ResolvedProviderProfile {
        self.profile
    }

    #[cfg(any(debug_assertions, test))]
    pub(crate) fn model(&self) -> &str {
        &self.model
    }
}

/// Explicit credential material accepted by [`ProviderBuilder`].
///
/// Formatting reveals only the credential kind. Application login, environment
/// lookup, and keychain access are intentionally absent from this type.
pub enum ProviderCredential {
    OpenAi {
        auth: Auth,
    },
    AnthropicApiKey(SecretString),
    GoogleApiKey(SecretString),
    GitHubCopilot(GitHubCopilotAuthManager),
    Xai(XaiAuthManager),
    OpenAiCompatible(CompatibleAuth),
    /// Bedrock signs with credentials the AWS CLI exports for these settings.
    Aws(AwsEnvironmentCredential),
}

/// The environment of the party a Bedrock provider signs for. The AWS CLI
/// runs with the whole of it to export credentials on the first request, and
/// they are cached. With a Bedrock API key, requests carry the key instead
/// and the CLI is not run.
pub struct AwsEnvironmentCredential {
    environment: crate::aws::AwsEnvironment,
    api_key: Option<SecretString>,
}

impl AwsEnvironmentCredential {
    /// The environment of whoever `store` belongs to, a daemon client's
    /// included.
    pub fn of_store(store: &dyn crate::credentials::CredentialStore) -> Self {
        Self {
            environment: crate::aws::AwsEnvironment::of_store(store),
            api_key: None,
        }
    }

    /// Sends `key`, a Bedrock API key, as a bearer token instead of signing
    /// requests with AWS credentials.
    pub fn with_api_key(mut self, key: String) -> Self {
        self.api_key = Some(SecretString::new(key));
        self
    }
}

impl fmt::Debug for ProviderCredential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self {
            Self::OpenAi { .. } => "openai",
            Self::AnthropicApiKey(_) => "anthropic-api-key",
            Self::GoogleApiKey(_) => "google-api-key",
            Self::GitHubCopilot(_) => "github-copilot",
            Self::Xai(_) => "xai",
            Self::OpenAiCompatible(_) => "openai-compatible",
            Self::Aws(_) => "aws",
        };
        formatter
            .debug_struct("ProviderCredential")
            .field("kind", &kind)
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

/// Side-effect-free provider builder with explicit options and credentials.
///
/// Constructing the builder performs no environment or keychain access. The
/// credential kind is checked against the selected provider at [`Self::build`].
pub(crate) struct ProviderBuilder {
    options: ProviderBuildOptions,
    credential: ProviderCredential,
}

impl ProviderBuilder {
    pub(crate) fn new(options: ProviderBuildOptions, credential: ProviderCredential) -> Self {
        Self {
            options,
            credential,
        }
    }

    pub(crate) fn build(self) -> Result<Arc<dyn rho_sdk::provider::ModelProvider>, ModelError> {
        // Identity was resolved when the options were built. Consume that
        // descriptor directly so a later dropped custom-host scope cannot
        // change construction and build never bypasses visibility checks.
        let descriptor = self.options.profile.provider;
        let runtime = descriptor.runtime;
        let provider_name = descriptor.name;
        let auth_kind = self.options.profile.auth_kind();
        let client = provider_http_client(
            self.options.request_timeout,
            descriptor,
            self.options.endpoint.as_ref(),
        )?;
        let endpoint = self.options.endpoint.map(|endpoint| endpoint.to_string());

        match (runtime, self.credential) {
            (ProviderRuntime::OpenAi { auth_mode }, ProviderCredential::OpenAi { auth })
                if auth_matches_mode(&auth, auth_mode) =>
            {
                let endpoint = endpoint.or_else(|| {
                    Some(
                        match auth_mode {
                            OpenAiRuntimeAuth::ApiKey => OPENAI_API_BASE,
                            OpenAiRuntimeAuth::Codex => OPENAI_CODEX_API_BASE,
                        }
                        .to_string(),
                    )
                });
                Ok(Arc::new(OpenAiProvider::new_with_transport(
                    self.options.model,
                    auth,
                    client,
                    endpoint,
                    self.options.hosted_web_search,
                    self.options.async_tools,
                )))
            }
            (ProviderRuntime::Anthropic, ProviderCredential::AnthropicApiKey(api_key)) => {
                let provider = AnthropicProvider::new_with_transport(
                    self.options.model,
                    api_key.into_secret(),
                    client,
                    endpoint.unwrap_or_else(|| ANTHROPIC_API_BASE.into()),
                );
                Ok(Arc::new(provider))
            }
            (
                ProviderRuntime::Bedrock,
                ProviderCredential::Aws(AwsEnvironmentCredential {
                    environment,
                    api_key,
                }),
            ) => {
                let auth = BedrockAuth::select(
                    environment.clone(),
                    api_key.map(SecretString::into_secret),
                    self.options.aws_profile,
                );
                let transport = BedrockTransport::new(
                    client.clone(),
                    self.options.aws_region.as_deref(),
                    &environment,
                    auth,
                )?;
                Ok(Arc::new(AnthropicProvider::new_bedrock(
                    self.options.model,
                    client,
                    transport,
                    provider_name,
                )))
            }
            (ProviderRuntime::Google, ProviderCredential::GoogleApiKey(api_key)) => {
                Ok(Arc::new(GoogleProvider::new_with_transport(
                    self.options.model,
                    api_key.into_secret(),
                    client,
                    endpoint.unwrap_or_else(|| GOOGLE_API_BASE.into()),
                )))
            }
            (ProviderRuntime::GithubCopilot, ProviderCredential::GitHubCopilot(auth)) => {
                Ok(Arc::new(GitHubCopilotProvider::new_with_transport(
                    self.options.model,
                    auth,
                    client,
                    endpoint,
                )?))
            }
            (
                ProviderRuntime::OpenAiCompatible {
                    dialect,
                    default_api_base,
                    catalog_construction,
                },
                ProviderCredential::OpenAiCompatible(auth),
            ) if compatible_auth_matches_kind(&auth, auth_kind) => {
                let model = descriptor.canonicalize_model_id(&self.options.model);
                let api_base = if descriptor.is_custom_openai_compatible() {
                    endpoint.ok_or_else(|| {
                        ModelError::InvalidResponse(format!(
                            "custom provider '{provider_name}' requires a configured base_url"
                        ))
                    })?
                } else {
                    endpoint.unwrap_or_else(|| default_api_base.into())
                };
                build_openai_compatible_provider(
                    catalog_construction,
                    descriptor.openai_compatible_api(),
                    provider_name,
                    model,
                    OpenAiCompatibleBuild {
                        dialect,
                        auth,
                        api_base,
                        client,
                        hosted_web_search: self.options.hosted_web_search,
                        async_tools: self.options.async_tools,
                        compression: self.options.request_compression,
                    },
                )
            }
            (ProviderRuntime::Xai, ProviderCredential::Xai(auth)) => {
                // A saved session can still name an off-catalog model.
                if self.options.model == "grok-build-0.1" {
                    return Err(ModelError::InvalidResponse(
                        "xAI retired grok-build-0.1; select /model xai/grok-4.7".into(),
                    ));
                }
                Ok(Arc::new(XaiProvider::new_with_transport(
                    "xai",
                    self.options.model,
                    auth,
                    client,
                    endpoint.unwrap_or_else(|| XAI_API_BASE.into()),
                    crate::providers::xai::XaiHostedTools {
                        web_search: self.options.hosted_web_search,
                        image_generation: self.options.hosted_image_generation,
                    },
                )))
            }
            _ => Err(ModelError::InvalidResponse(format!(
                "credential kind does not match provider '{provider_name}'"
            ))),
        }
    }
}

fn compatible_auth_matches_kind(auth: &CompatibleAuth, kind: ProviderAuthKind) -> bool {
    matches!(
        (auth, kind),
        (CompatibleAuth::None, ProviderAuthKind::None)
            | (CompatibleAuth::ApiKey(_), ProviderAuthKind::ApiKey { .. })
            | (
                CompatibleAuth::ApiKey(_),
                ProviderAuthKind::BearerCredential { .. }
            )
            | (
                CompatibleAuth::KimiOAuth(_),
                ProviderAuthKind::KimiOAuth { .. }
            )
            | (
                CompatibleAuth::MetaOAuth(_),
                ProviderAuthKind::MetaOAuth { .. }
            )
            | (
                CompatibleAuth::OllamaDevice(_),
                ProviderAuthKind::OllamaDeviceKey { .. }
            )
            | (CompatibleAuth::Command(_), ProviderAuthKind::Command { .. })
    )
}

fn auth_matches_mode(auth: &Auth, mode: OpenAiRuntimeAuth) -> bool {
    match mode {
        OpenAiRuntimeAuth::ApiKey => matches!(auth, Auth::ApiKey(_)),
        OpenAiRuntimeAuth::Codex => matches!(auth, Auth::Codex { .. }),
    }
}

pub(super) fn provider_http_client(
    timeout: Option<Duration>,
    descriptor: &provider::ProviderDescriptor,
    endpoint: Option<&Url>,
) -> Result<reqwest::Client, ModelError> {
    let mut builder = crate::reqwest_client_builder().connect_timeout(CONNECT_TIMEOUT);
    if let Some(timeout) = timeout {
        builder = builder.timeout(timeout);
    }
    if descriptor.runtime == ProviderRuntime::Bedrock {
        // reqwest would send another host the conversation and the session
        // token, which it does not know to be a credential.
        builder = builder.redirect(reqwest::redirect::Policy::none());
    }
    descriptor
        .endpoint_client(builder, endpoint)?
        .build()
        .map_err(ModelError::from)
}

struct OpenAiCompatibleBuild {
    dialect: OpenAiCompatibleDialect,
    auth: CompatibleAuth,
    api_base: String,
    client: reqwest::Client,
    hosted_web_search: bool,
    async_tools: BTreeSet<String>,
    /// Configured only for custom hosts, which construct the Responses, Chat
    /// Completions, or (SDK-declared) Anthropic Messages adapters below.
    compression: EndpointCompression,
}

fn build_openai_compatible_provider(
    catalog_construction: CatalogConstruction,
    openai_compatible_api: OpenAiCompatibleApi,
    provider_name: &'static str,
    model: String,
    build: OpenAiCompatibleBuild,
) -> Result<Arc<dyn rho_sdk::provider::ModelProvider>, ModelError> {
    // Declared Responses and Anthropic Messages are host APIs, not npm
    // construction policy. Adapter choice from catalog npm is only the Chat
    // Completions fallback for PreferModelsDevNpm gateways.
    let adapter = match openai_compatible_api {
        OpenAiCompatibleApi::Responses => CatalogSdkAdapter::OpenAiResponses,
        OpenAiCompatibleApi::AnthropicMessages => CatalogSdkAdapter::AnthropicMessages,
        OpenAiCompatibleApi::ChatCompletions => match catalog_construction {
            CatalogConstruction::Runtime => CatalogSdkAdapter::OpenAiCompatible,
            CatalogConstruction::PreferModelsDevNpm => CatalogSdkAdapter::from_sdk_package(
                crate::model::models_dev::cached_model_metadata(provider_name, &model)
                    .as_ref()
                    .and_then(|metadata| metadata.sdk_package.as_deref()),
            ),
        },
    };
    // Declared Responses hosts do not advertise OpenAI hosted tools. Catalog npm
    // Responses (opencode-go) still follows the caller flag.
    let hosted_web_search = if openai_compatible_api == OpenAiCompatibleApi::Responses {
        false
    } else {
        build.hosted_web_search
    };
    match (adapter, build.auth) {
        (CatalogSdkAdapter::OpenAiResponses, CompatibleAuth::ApiKey(key)) => Ok(Arc::new(
            OpenAiProvider::new_with_identity(
                model,
                Some(Auth::ApiKey(key)),
                build.client,
                Some(build.api_base),
                hosted_web_search,
                build.async_tools.clone(),
                provider_name,
            )
            .with_request_compression(build.compression),
        )),
        (CatalogSdkAdapter::OpenAiResponses, CompatibleAuth::Command(auth)) => Ok(Arc::new(
            OpenAiProvider::new_with_identity(
                model,
                Some(Auth::Command(auth)),
                build.client,
                Some(build.api_base),
                hosted_web_search,
                build.async_tools.clone(),
                provider_name,
            )
            .with_request_compression(build.compression),
        )),
        (CatalogSdkAdapter::OpenAiResponses, CompatibleAuth::None) => Ok(Arc::new(
            OpenAiProvider::new_with_identity(
                model,
                None,
                build.client,
                Some(build.api_base),
                hosted_web_search,
                build.async_tools,
                provider_name,
            )
            .with_request_compression(build.compression),
        )),
        (CatalogSdkAdapter::AnthropicMessages, CompatibleAuth::ApiKey(key)) => Ok(Arc::new(
            AnthropicProvider::new_with_identity(
                model,
                key,
                build.client,
                build.api_base,
                provider_name,
            )
            .with_request_compression(build.compression),
        )),
        (CatalogSdkAdapter::AnthropicMessages, _) => Err(ModelError::InvalidResponse(format!(
            "provider '{provider_name}' Anthropic Messages requires an API key"
        ))),
        (CatalogSdkAdapter::GeminiGenerateContent, CompatibleAuth::ApiKey(key)) => {
            Ok(Arc::new(GoogleProvider::new_with_identity(
                model,
                key,
                build.client,
                build.api_base,
                provider_name,
            )))
        }
        (CatalogSdkAdapter::GeminiGenerateContent, _) => Err(ModelError::InvalidResponse(format!(
            "provider '{provider_name}' Gemini generateContent requires an API key"
        ))),
        // Chat Completions is the descriptor's declared runtime, so it is also
        // the fallback when the catalog has no row yet (cold cache before the
        // first hydrate) or names an unrecognized package. OpenAiResponses
        // plus Kimi/Ollama device auth also falls through; custom Responses
        // hosts only construct on ApiKey or None.
        (_, auth) => Ok(Arc::new(
            OpenAiCompatibleProvider::new(
                build.client,
                provider_name,
                model,
                build.dialect,
                auth,
                build.api_base,
            )
            .with_request_compression(build.compression),
        )),
    }
}

#[cfg(test)]
#[path = "builder_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "builder_session_tests.rs"]
mod session_tests;

#[cfg(test)]
#[path = "builder_compression_tests.rs"]
mod compression_tests;

#[cfg(test)]
#[path = "builder_command_tests.rs"]
mod command_tests;

#[cfg(test)]
#[path = "wire_tests.rs"]
mod wire_tests;
