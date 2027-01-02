//! The providers a setup screen offers to sign in to ([`PROVIDER_LIST`]):
//! rho decides what each is called, which come first, and how each signs
//! in, so no client keeps its own list of provider names.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{AuthKind, ClientEnvironment, ProviderOffer};

/// List the providers a setup screen's provider step offers, in the order
/// it shows them. A daemon before rho 3.10 answers
/// [`crate::ErrorCode::MethodNotFound`]; a client then offers the
/// [`super::AUTH_LIST`] profiles by their own labels.
pub const PROVIDER_LIST: &str = "rho/provider/list";

/// Params of [`PROVIDER_LIST`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ProviderListParams {
    /// Include setup offers and public credential state. Requires `answer`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub setup: bool,
    #[serde(default, skip_serializing_if = "ClientEnvironment::is_empty")]
    pub environment: ClientEnvironment,
}

impl ProviderListParams {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn for_setup(environment: ClientEnvironment) -> Self {
        Self {
            setup: true,
            environment,
        }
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
    /// [`super::ModelList::models`] under each method's own provider.
    pub id: String,
    /// What a person reads, such as `OpenAI`.
    pub name: String,
    /// One of the few a setup screen shows before the rest, such as behind
    /// "More". The list puts them first.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub popular: bool,
    /// How to sign in, in rho's order of preference. A method is named by
    /// its `provider` and `auth` together: every keyless method's `auth`
    /// is `none`.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): remove `methods` and [`SignInMethod`], always send `setup`, and drop `ProviderListParams::setup`.
    ///
    /// `setup` says the same and more; a client from before it reads only this.
    pub methods: Vec<SignInMethod>,
    /// Present only on an opted-in list. Creation offers have no legacy methods.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<ProviderOffer>,
}

impl ProviderEntry {
    /// An entry that is not popular.
    pub fn new(id: impl Into<String>, name: impl Into<String>, methods: Vec<SignInMethod>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            setup: None,
            popular: false,
            methods,
        }
    }

    /// This entry, marked popular.
    pub fn with_popular(mut self) -> Self {
        self.popular = true;
        self
    }
}

/// One way to sign in to a [`ProviderEntry`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SignInMethod {
    /// The auth profile, as [`super::AuthSummary::auth`] names it, such as
    /// `codex`, or `none` for [`AuthKind::Keyless`].
    pub auth: String,
    /// The rho provider it signs in to, such as `openai-codex`, which
    /// [`super::ModelList::models`] lists its models under.
    pub provider: String,
    /// A short label read beside the entry's name, such as
    /// `ChatGPT account`.
    pub label: String,
    /// How the client signs in with it: [`AuthKind::ApiKey`] through
    /// [`super::AUTH_KEY`], [`AuthKind::Login`] through
    /// [`super::AUTH_LOGIN`], or [`AuthKind::Keyless`], with no
    /// credential, so a setup screen asks for none.
    pub kind: AuthKind,
    /// Whether the provider is a host logged in through its address, as a
    /// local Ollama server is: before any sign-in, a client puts the
    /// provider's entry, with its `base_url`, in the `providers` table
    /// ([`super::CONFIG_TABLE_SET`]), and the daemon lists none of its
    /// models until then; a [`super::MODEL_REFRESH`] with `only` then
    /// fetches them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_endpoint: bool,
    /// The address a setup screen offers first for a host logged in
    /// through its address, such as `http://127.0.0.1:11434/v1` for a
    /// local Ollama server; `None` when rho knows none. Only a method with
    /// [`Self::needs_endpoint`] has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_endpoint: Option<String>,
}

impl SignInMethod {
    /// Builds it from each of its fields.
    pub fn new(
        auth: impl Into<String>,
        provider: impl Into<String>,
        label: impl Into<String>,
        kind: AuthKind,
    ) -> Self {
        Self {
            auth: auth.into(),
            provider: provider.into(),
            label: label.into(),
            kind,
            needs_endpoint: false,
            default_endpoint: None,
        }
    }

    /// This method, on a host logged in through its address.
    pub fn with_needs_endpoint(mut self) -> Self {
        self.needs_endpoint = true;
        self
    }

    /// This method, offering `endpoint` first as its host's address.
    pub fn with_default_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.default_endpoint = Some(endpoint.into());
        self
    }
}
