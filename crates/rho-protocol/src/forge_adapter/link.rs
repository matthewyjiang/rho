//! How an adapter names its forge's pull requests where rho's own forms
//! don't: the hosts of its links (`link_hosts`), a pattern of its bare ids
//! (`reference_pattern`), and the verb `resolve`, which turns one of those
//! into a repository and a number.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::Repo;

/// The most characters of a reference rho sends to `resolve`. It refuses a
/// longer one that an adapter claims.
pub const REFERENCE_MAX_CHARS: usize = 2048;

/// The most characters of a `reference_pattern`.
pub const PATTERN_MAX_CHARS: usize = 512;

/// What `resolve` reads: a reference the adapter claims, as the person or
/// the agent gave it, trimmed. A URL keeps its query and fragment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ResolveRequest {
    /// The forge's host, as the entry in `config.toml` names it.
    pub host: String,
    /// At most [`REFERENCE_MAX_CHARS`] characters. Anyone may have written
    /// it: read it as data.
    pub reference: String,
}

impl ResolveRequest {
    pub fn new(host: impl Into<String>, reference: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            reference: reference.into(),
        }
    }
}

/// What `resolve` answers when the reference names one of its forge's pull
/// requests, and otherwise `null`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Resolved {
    /// The repository the pull request is in, as `summary` reads it.
    pub repo: Repo,
    /// The pull request's number in `repo`.
    pub number: u32,
}

/// A host an adapter's links are on: `review.example.com`, or
/// `*.review.example.com` for each of its subdomains and not itself. In
/// lowercase, with no scheme, port or path.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String", into = "String")]
#[schemars(
    with = "String",
    extend("pattern" = "^(\\*\\.)?[a-z0-9]([a-z0-9-]*[a-z0-9])?(\\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)*$")
)]
pub struct LinkHost(String);

impl LinkHost {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether a link on `host`, in lowercase, is one of these.
    pub fn matches(&self, host: &str) -> bool {
        match self.0.strip_prefix("*.") {
            Some(parent) => host
                .strip_suffix(parent)
                .is_some_and(|sub| sub.len() > 1 && sub.ends_with('.')),
            None => host == self.0,
        }
    }
}

/// Text that is no [`LinkHost`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not a host in lowercase, such as review.example.com or *.review.example.com")]
pub struct InvalidLinkHost(String);

impl TryFrom<String> for LinkHost {
    type Error = InvalidLinkHost;

    fn try_from(text: String) -> Result<Self, InvalidLinkHost> {
        let host = text.strip_prefix("*.").unwrap_or(&text);
        let label = |label: &str| {
            let bytes = label.as_bytes();
            let inner = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
            !label.is_empty()
                && label.len() <= 63
                && bytes.first().is_some_and(inner)
                && bytes.last().is_some_and(inner)
                && bytes.iter().all(|byte| inner(byte) || *byte == b'-')
        };
        if host.len() <= 253 && host.split('.').all(label) {
            Ok(Self(text))
        } else {
            Err(InvalidLinkHost(text))
        }
    }
}

impl From<LinkHost> for String {
    fn from(host: LinkHost) -> Self {
        host.0
    }
}
