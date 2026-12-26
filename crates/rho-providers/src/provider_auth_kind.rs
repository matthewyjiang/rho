//! Credential acquisition for one provider auth mode.

use super::BearerCredentialAcquisition;

/// How one auth mode of a provider gets its credential.
///
/// # Next major
///
/// NEXT_MAJOR(rho-providers): mark ProviderAuthKind #[non_exhaustive].
///
/// Without it, a variant added in a minor breaks a `match` that names every
/// variant; keep a wildcard arm until then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderAuthKind {
    None,
    ApiKey {
        env_var: &'static str,
        account: &'static str,
        entry_label: &'static str,
        missing_message: &'static str,
    },
    CodexOAuth {
        env_var: &'static str,
        account: &'static str,
        missing_message: &'static str,
    },
    GithubCopilotDevice {
        env_var: &'static str,
        account: &'static str,
        missing_message: &'static str,
    },
    XaiOAuth {
        env_var: &'static str,
        account: &'static str,
        missing_message: &'static str,
    },
    BearerCredential {
        env_var: &'static str,
        account: &'static str,
        missing_message: &'static str,
        acquisition: BearerCredentialAcquisition,
    },
    KimiOAuth {
        env_var: &'static str,
        account: &'static str,
        missing_message: &'static str,
    },
    /// Muse Code subscription. The device flow returns an identity token;
    /// inference uses a short-lived Model API key minted from that token.
    MetaOAuth {
        env_var: &'static str,
        account: &'static str,
        missing_message: &'static str,
    },
    OllamaDeviceKey {
        missing_message: &'static str,
    },
    /// An AWS CLI profile (Bedrock). Nothing is stored: `/login` checks
    /// that `aws configure export-credentials` works for the profile,
    /// running `aws sso login` when its IAM Identity Center session
    /// expired, and records the profile and region in config.
    AwsCli {
        missing_message: &'static str,
    },
    /// A custom host whose `auth.command` in the user's config prints its
    /// credential. Nothing is stored; `missing_message` says the command is
    /// not set up in this process.
    Command {
        /// The host the command was registered for.
        provider: &'static str,
        missing_message: &'static str,
    },
}

/// What a credential of an auth mode says about whoever has it, best first:
/// the order a conversation takes one in when nobody chose an auth.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum AuthStanding {
    /// Someone signed in to an account, often a subscription.
    SignedIn,
    /// Someone set a key, which usually pays per request.
    ApiKey,
    /// Always available, so no proof that anyone set it up.
    Unproven,
}

impl ProviderAuthKind {
    pub(crate) fn standing(self) -> AuthStanding {
        match self {
            Self::CodexOAuth { .. }
            | Self::GithubCopilotDevice { .. }
            | Self::XaiOAuth { .. }
            | Self::BearerCredential { .. }
            | Self::KimiOAuth { .. }
            | Self::MetaOAuth { .. }
            | Self::OllamaDeviceKey { .. } => AuthStanding::SignedIn,
            Self::ApiKey { .. } => AuthStanding::ApiKey,
            Self::None | Self::AwsCli { .. } | Self::Command { .. } => AuthStanding::Unproven,
        }
    }

    pub fn env_var(self) -> Option<&'static str> {
        match self {
            Self::None
            | Self::OllamaDeviceKey { .. }
            | Self::AwsCli { .. }
            | Self::Command { .. } => None,
            Self::ApiKey { env_var, .. }
            | Self::CodexOAuth { env_var, .. }
            | Self::GithubCopilotDevice { env_var, .. }
            | Self::XaiOAuth { env_var, .. }
            | Self::BearerCredential { env_var, .. }
            | Self::KimiOAuth { env_var, .. }
            | Self::MetaOAuth { env_var, .. } => Some(env_var),
        }
    }

    pub fn account(self) -> Option<&'static str> {
        match self {
            Self::None
            | Self::OllamaDeviceKey { .. }
            | Self::AwsCli { .. }
            | Self::Command { .. } => None,
            Self::ApiKey { account, .. }
            | Self::CodexOAuth { account, .. }
            | Self::GithubCopilotDevice { account, .. }
            | Self::XaiOAuth { account, .. }
            | Self::BearerCredential { account, .. }
            | Self::KimiOAuth { account, .. }
            | Self::MetaOAuth { account, .. } => Some(account),
        }
    }

    pub(crate) fn has_browser_and_device_grants(self) -> bool {
        matches!(self, Self::CodexOAuth { .. } | Self::XaiOAuth { .. })
    }

    /// User-facing guidance when this auth kind has no usable credentials.
    pub fn missing_message(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::ApiKey {
                missing_message, ..
            }
            | Self::CodexOAuth {
                missing_message, ..
            }
            | Self::GithubCopilotDevice {
                missing_message, ..
            }
            | Self::XaiOAuth {
                missing_message, ..
            }
            | Self::BearerCredential {
                missing_message, ..
            }
            | Self::KimiOAuth {
                missing_message, ..
            }
            | Self::MetaOAuth {
                missing_message, ..
            }
            | Self::OllamaDeviceKey {
                missing_message, ..
            }
            | Self::AwsCli {
                missing_message, ..
            }
            | Self::Command {
                missing_message, ..
            } => Some(missing_message),
        }
    }
}
