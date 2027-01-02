//! The providers a setup screen offers to sign in to ([`PROVIDER_LIST`]):
//! rho decides what each is called, which come first, and how each signs
//! in, so no client keeps its own list of provider names.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{ClientEnvironment, ProviderOffer};

/// List the providers a setup screen's provider step offers, in the order
/// it shows them, with whether each has a saved key. Needs capability
/// `answer`, and asks no provider anything.
pub const PROVIDER_LIST: &str = "rho/provider/list";

/// Params of [`PROVIDER_LIST`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ProviderListParams {
    #[serde(default, skip_serializing_if = "ClientEnvironment::is_empty")]
    pub environment: ClientEnvironment,
}

impl ProviderListParams {
    pub fn new(environment: ClientEnvironment) -> Self {
        Self { environment }
    }
}

/// Result of [`PROVIDER_LIST`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ProviderListResponse {
    /// The [`ProviderEntry::popular`] entries first, in rho's order, then
    /// the rest by name. The custom providers of the daemon's config are
    /// among the rest.
    pub providers: Vec<ProviderEntry>,
}

impl ProviderListResponse {
    /// Builds it from each of its fields.
    pub fn new(providers: Vec<ProviderEntry>) -> Self {
        Self { providers }
    }
}

/// One choice on a setup screen's provider step: a provider as a person
/// picks it, which may sign in to several of rho's providers, as OpenAI's
/// API key (`openai`) and ChatGPT account (`openai-codex`) do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ProviderEntry {
    /// A rho provider id naming the entry, such as `openai`, which a client
    /// may key a logo on. The models it leads to are in
    /// [`super::ModelList::models`] under each
    /// method's own provider.
    pub id: String,
    /// What a person reads, such as `OpenAI`.
    pub name: String,
    /// One of the few a setup screen shows before the rest, such as behind
    /// "More". The list puts them first.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub popular: bool,
    /// The ways to sign in, in rho's order of preference.
    pub setup: ProviderOffer,
}

impl ProviderEntry {
    /// An entry that is not popular.
    pub fn new(id: impl Into<String>, name: impl Into<String>, setup: ProviderOffer) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            popular: false,
            setup,
        }
    }

    /// This entry, marked popular.
    pub fn with_popular(mut self) -> Self {
        self.popular = true;
        self
    }
}
