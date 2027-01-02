//! Provider runtimes own authentication, endpoints, retries, and transport policy.
//!
//! Wire-format conversion belongs in [`crate::protocol`]. Providers may share a
//! protocol while retaining different authentication and runtime behavior.
//!
//! Built-in providers implement [`rho_sdk::provider::ModelProvider`] directly.
//! [`sdk_contract`] only holds shared error sanitization and callback-stream
//! forwarding helpers.

pub mod anthropic;
#[cfg(debug_assertions)]
mod automation_fixture;
pub(crate) mod bedrock;
pub mod builder;
mod context_overflow;
pub mod factory;
pub mod fast_mode;
#[cfg(debug_assertions)]
mod fixture_message_stamps;
pub mod github_copilot;
pub mod google;
#[doc(hidden)]
pub mod image_input;
pub(crate) mod native_compaction;
pub mod openai;
pub mod openai_compatible;
pub(crate) mod request_body;
mod responses_http;
pub mod sdk_contract;
pub mod send_stream;
mod session_headers;
#[cfg(debug_assertions)]
mod tui_fixture;
pub mod xai;

/// The Bedrock runtime endpoint of an AWS region, as `[providers.aws-bedrock]`
/// `region` selects it.
pub use bedrock::runtime_url as bedrock_runtime_url;
pub use builder::ProviderBuildOptions;
pub use factory::{
    build_automation_provider, build_sdk_provider, build_sdk_provider_with_source,
    UnavailableProvider,
};
pub use request_body::{RequestCompression, RequestCompressionParseError};
