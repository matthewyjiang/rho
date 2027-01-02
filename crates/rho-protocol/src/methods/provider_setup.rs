//! Setup descriptions belong to the daemon. Only public fields round-trip through a view.
use super::{ClientEnvironment, CredentialStoreStatus, LoginFlow, LoginId, ModelChoice};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt};
use url::Url;

/// Submit one method from an opted-in provider list. Requires `answer`.
pub const PROVIDER_SETUP: &str = "rho/provider/setup";

/// Public form values keyed by the daemon's field IDs. Never contains an API key.
pub type SetupValues = BTreeMap<String, String>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ProviderOffer {
    pub purpose: SetupPurpose,
    pub methods: Vec<SetupMethod>,
}
impl ProviderOffer {
    pub fn new(purpose: SetupPurpose, methods: Vec<SetupMethod>) -> Self {
        Self { purpose, methods }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
#[serde(rename_all = "snake_case")]
pub enum SetupPurpose {
    Conversation,
    Decision,
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
#[serde(rename_all = "snake_case")]
pub enum SetupKind {
    Form,
    /// The existing auth login prompt, cancellation and finish stream.
    Login,
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SetupMethod {
    /// What [`ProviderSetupParams::method`] names it by.
    pub id: String,
    /// Opaque. Echo it, so the daemon can refuse a form that is out of date.
    pub revision: String,
    pub label: String,
    /// What to know before submitting, for a method without fields to say it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<String>,
    pub kind: SetupKind,
    /// Changes a server the config already has, rather than adding one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edit: bool,
    /// Where a key would be saved. Absent when the method saves none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<CredentialStoreStatus>,
    pub fields: Vec<SetupField>,
}
impl SetupMethod {
    pub fn new(
        id: impl Into<String>,
        label: impl Into<String>,
        kind: SetupKind,
        fields: Vec<SetupField>,
    ) -> Self {
        Self {
            id: id.into(),
            revision: String::new(),
            label: label.into(),
            help: None,
            provider: None,
            auth: None,
            kind,
            edit: false,
            store: None,
            fields,
        }
    }

    /// Its API key field, of which a method has at most one.
    pub fn key(&self) -> Option<&SetupKeyInput> {
        self.fields.iter().find_map(|field| match &field.input {
            SetupInput::Key(key) => Some(key),
            _ => None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
#[serde(rename_all = "snake_case")]
pub enum SetupKey {
    None,
    Stored,
    Environment,
    Unavailable,
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SetupField {
    pub id: String,
    pub label: String,
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    pub input: SetupInput,
}
impl SetupField {
    pub fn new(id: impl Into<String>, label: impl Into<String>, input: SetupInput) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            required: true,
            help: None,
            input,
        }
    }
}

/// A default is public, and the saved value when there is one. A key has
/// instructions, never a default or placeholder value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SetupInput {
    #[non_exhaustive]
    Text {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },
    #[non_exhaustive]
    Address {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },
    #[non_exhaustive]
    Region {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },
    #[non_exhaustive]
    Choice {
        options: Vec<SetupChoice>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },
    Key(SetupKeyInput),
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}
impl SetupInput {
    pub fn text(default: Option<String>) -> Self {
        Self::Text { default }
    }

    pub fn address(default: impl Into<String>) -> Self {
        Self::Address {
            default: Some(default.into()),
        }
    }

    pub fn region(default: impl Into<String>) -> Self {
        Self::Region {
            default: Some(default.into()),
        }
    }

    pub fn choice(options: Vec<SetupChoice>, default: impl Into<String>) -> Self {
        Self::Choice {
            options,
            default: Some(default.into()),
        }
    }

    /// What the field holds before anyone types.
    pub fn default_value(&self) -> Option<&str> {
        match self {
            Self::Text { default }
            | Self::Address { default }
            | Self::Region { default }
            | Self::Choice { default, .. } => default.as_deref(),
            Self::Key(_) | Self::Unknown => None,
        }
    }
}

/// An API key field: what is saved for it now, and how long that stays valid.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SetupKeyInput {
    /// How to get a key.
    pub obtain: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub state: SetupKey,
    pub scope: SetupKeyScope,
}
impl SetupKeyInput {
    pub fn new(obtain: impl Into<String>, state: SetupKey, scope: SetupKeyScope) -> Self {
        Self {
            obtain: obtain.into(),
            url: None,
            state,
            scope,
        }
    }
}

/// Which address a saved key belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
#[serde(rename_all = "snake_case")]
pub enum SetupKeyScope {
    /// The server: its scheme, host and port. Submitting another one without a
    /// key is refused, and an empty key removes the saved one.
    Server,
    /// The exact address. The daemon keeps a key for each, so a key can only
    /// be replaced here, not removed.
    Address,
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}
impl SetupKeyScope {
    /// Whether a key saved for `saved` may be sent to `address`. An address
    /// that isn't a URL yet changes nothing: it is refused before any request.
    pub fn keeps(self, saved: &str, address: &str) -> bool {
        let (Ok(saved), Ok(address)) = (Url::parse(saved), Url::parse(address)) else {
            return true;
        };
        match self {
            Self::Server => saved.origin() == address.origin(),
            Self::Address | Self::Unknown => {
                saved.as_str().trim_end_matches('/') == address.as_str().trim_end_matches('/')
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SetupChoice {
    pub value: String,
    pub label: String,
}
impl SetupChoice {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ProviderSetupParams {
    /// [`SetupMethod::id`].
    pub method: String,
    /// [`SetupMethod::revision`], unchanged.
    pub revision: String,
    pub values: SetupValues,
    /// Omitted keeps a key, empty explicitly clears it, otherwise replace it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Explicit resubmission when discovery cannot verify a model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow: Option<LoginFlow>,
    pub environment: ClientEnvironment,
}
impl ProviderSetupParams {
    pub fn new(method: &SetupMethod, values: SetupValues, environment: ClientEnvironment) -> Self {
        Self {
            method: method.id.clone(),
            revision: method.revision.clone(),
            values,
            environment,
            key: None,
            model: None,
            flow: None,
        }
    }
}
impl fmt::Debug for ProviderSetupParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderSetupParams")
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ProviderSetupResponse {
    /// Saved.
    Connected(SetupConnected),
    #[non_exhaustive]
    LoginStarted { login: LoginId },
    /// Nothing was saved.
    #[non_exhaustive]
    Invalid {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field: Option<String>,
        message: String,
    },
    /// Nothing was saved: the provider gave no model list, so ask for a model
    /// and submit again with [`ProviderSetupParams::model`].
    #[non_exhaustive]
    Manual { reason: String },
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}
impl ProviderSetupResponse {
    pub fn login_started(login: LoginId) -> Self {
        Self::LoginStarted { login }
    }

    pub fn invalid(field: Option<&str>, message: impl Into<String>) -> Self {
        Self::Invalid {
            field: field.map(Into::into),
            message: message.into(),
        }
    }

    pub fn manual(reason: impl Into<String>) -> Self {
        Self::Manual {
            reason: reason.into(),
        }
    }
}

/// A finished sign-in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SetupConnected {
    pub provider: String,
    /// The auth profile it signed in to, or `none` without a credential.
    pub auth: String,
    pub models: Vec<ModelChoice>,
    /// Whether the provider accepted it. `false` when Rho had no way to ask.
    pub checked: bool,
    /// The model the person named, when there was no list to choose from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}
impl SetupConnected {
    pub fn new(
        provider: impl Into<String>,
        auth: impl Into<String>,
        models: Vec<ModelChoice>,
        checked: bool,
    ) -> Self {
        Self {
            provider: provider.into(),
            auth: auth.into(),
            models,
            checked,
            model: None,
        }
    }
}

#[cfg(test)]
#[path = "provider_setup_tests.rs"]
mod tests;
