//! Credential acquisition for one provider auth mode.

use super::BrowserKeyLogin;
use crate::auth::account_token::AccountSignIn;

/// How one auth mode of a provider gets its credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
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
    /// An API key that a sign-in page gives out.
    BrowserKey {
        env_var: &'static str,
        account: &'static str,
        missing_message: &'static str,
        login: &'static BrowserKeyLogin,
    },
    /// An account that a provider's file describes.
    Account(&'static AccountSignIn),
    /// A key on this computer that Ollama's service knows.
    OllamaDeviceKey {
        provider_label: &'static str,
        /// The page where someone approves the key.
        connect_url: &'static str,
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
            | Self::BrowserKey { .. }
            | Self::Account(_)
            | Self::OllamaDeviceKey { .. } => AuthStanding::SignedIn,
            Self::ApiKey { .. } => AuthStanding::ApiKey,
            Self::None | Self::AwsCli { .. } | Self::Command { .. } => AuthStanding::Unproven,
        }
    }

    /// Whether requests count against a plan instead of being billed each.
    pub fn is_subscription(self) -> bool {
        match self {
            Self::CodexOAuth { .. }
            | Self::GithubCopilotDevice { .. }
            | Self::XaiOAuth { .. }
            | Self::Account(_) => true,
            Self::None
            | Self::ApiKey { .. }
            | Self::BrowserKey { .. }
            | Self::OllamaDeviceKey { .. }
            | Self::AwsCli { .. }
            | Self::Command { .. } => false,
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
            | Self::BrowserKey { env_var, .. } => Some(env_var),
            Self::Account(sign_in) => Some(sign_in.env_var),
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
            | Self::BrowserKey { account, .. } => Some(account),
            Self::Account(sign_in) => Some(sign_in.account),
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
            | Self::BrowserKey {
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
            Self::Account(sign_in) => Some(sign_in.missing_message),
        }
    }
}
