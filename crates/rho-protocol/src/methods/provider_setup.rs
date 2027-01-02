//! Setup descriptions belong to the daemon. Only public fields round-trip through a view.
use super::{ClientEnvironment, CredentialStoreStatus, LoginFlow, LoginId, ModelChoice, ModelRef};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt};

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
    pub target: SetupTarget,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<String>,
    pub kind: SetupKind,
    pub fields: Vec<SetupField>,
}
impl SetupMethod {
    pub fn new(
        target: SetupTarget,
        label: impl Into<String>,
        kind: SetupKind,
        fields: Vec<SetupField>,
    ) -> Self {
        Self {
            target,
            label: label.into(),
            kind,
            fields,
            provider: None,
            auth: None,
        }
    }
}

/// Echo this public state unchanged so the daemon can reject a stale form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SetupTarget {
    pub id: String,
    pub saved: SetupValues,
    pub key: SetupKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<CredentialStoreStatus>,
}
impl SetupTarget {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            saved: SetupValues::new(),
            key: SetupKey::None,
            store: None,
        }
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

/// Defaults are public. A key has instructions, never a default or placeholder value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SetupInput {
    Text {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },
    Address {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },
    Region {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },
    Choice {
        options: Vec<SetupChoice>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },
    Key {
        obtain: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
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
    pub method: SetupTarget,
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
    pub fn new(method: SetupTarget, values: SetupValues, environment: ClientEnvironment) -> Self {
        Self {
            method,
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
    Connected {
        provider: String,
        models: Vec<ModelChoice>,
    },
    LoginStarted {
        login: LoginId,
    },
    Invalid {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field: Option<String>,
        message: String,
    },
    Manual {
        reason: String,
    },
    Unchecked {
        model: ModelRef,
    },
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[cfg(test)]
#[path = "provider_setup_tests.rs"]
mod tests;
