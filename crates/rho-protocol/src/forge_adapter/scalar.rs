//! The values of an answer that hold more than text, checked as they are
//! read, so an error names the field.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One of these, or a value a later rho knows.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
#[schemars(inline)]
// It is for what an adapter offers and for the kind of its error, so that an
// adapter written for a later rho works with this one.
pub enum OrLater<T> {
    Known(T),
    /// Any other value: one a later rho knows, or a mistake.
    Later(String),
}

/// A time as forge APIs give it: RFC 3339, such as `2026-12-21T21:22:00Z`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String", into = "String")]
#[schemars(with = "String", extend(
    "format" = "date-time",
    // Validators may leave `format` unchecked.
    "pattern" = "^[0-9]{4}-[0-9]{2}-[0-9]{2}[Tt][0-9]{2}:[0-9]{2}:[0-9]{2}([.][0-9]+)?([Zz]|[+-][0-9]{2}:[0-9]{2})$",
))]
pub struct Timestamp {
    text: String,
    unix_seconds: i64,
}

impl Timestamp {
    /// The time as the adapter wrote it.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn unix_seconds(&self) -> i64 {
        self.unix_seconds
    }
}

/// Text that is no RFC 3339 time.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not an RFC 3339 time, such as 2026-12-21T21:22:00Z")]
pub struct InvalidTimestamp(String);

impl TryFrom<String> for Timestamp {
    type Error = InvalidTimestamp;

    fn try_from(text: String) -> Result<Self, InvalidTimestamp> {
        // chrono also reads a space where RFC 3339's grammar has the `T`.
        let separated = matches!(text.as_bytes().get(10), Some(b'T' | b't'));
        match chrono::DateTime::parse_from_rfc3339(&text) {
            Ok(at) if separated => Ok(Self {
                unix_seconds: at.timestamp(),
                text,
            }),
            _ => Err(InvalidTimestamp(text)),
        }
    }
}

impl From<Timestamp> for String {
    fn from(at: Timestamp) -> Self {
        at.text
    }
}

/// A whole `https://` or `http://` URL, with no spaces.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String", into = "String")]
#[schemars(with = "String", extend("format" = "uri", "pattern" = "^https?://\\S+$"))]
pub struct WebUrl(String);

impl WebUrl {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Text that is no whole `http` or `https` URL.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not a whole http or https URL")]
pub struct InvalidWebUrl(String);

impl TryFrom<String> for WebUrl {
    type Error = InvalidWebUrl;

    fn try_from(text: String) -> Result<Self, InvalidWebUrl> {
        let web = text.starts_with("https://") || text.starts_with("http://");
        // The parser drops newlines, which must not reach a prompt or a
        // terminal link.
        let clean = !text.contains(|c: char| c.is_whitespace() || c.is_control());
        if web && clean && url::Url::parse(&text).is_ok() {
            Ok(Self(text))
        } else {
            Err(InvalidWebUrl(text))
        }
    }
}

impl From<WebUrl> for String {
    fn from(url: WebUrl) -> Self {
        url.0
    }
}

/// A commit's whole id: 40 hex digits, or 64 in a SHA-256 repository. Some
/// APIs give a short one, which the adapter looks up.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String", into = "String")]
#[schemars(with = "String", extend("pattern" = "^([0-9a-fA-F]{40}|[0-9a-fA-F]{64})$"))]
pub struct CommitId(String);

impl CommitId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Text that is no whole commit id.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not a whole commit id, 40 or 64 hex digits")]
pub struct InvalidCommitId(String);

impl TryFrom<String> for CommitId {
    type Error = InvalidCommitId;

    fn try_from(text: String) -> Result<Self, InvalidCommitId> {
        let hex = text.bytes().all(|byte| byte.is_ascii_hexdigit());
        if hex && matches!(text.len(), 40 | 64) {
            Ok(Self(text))
        } else {
            Err(InvalidCommitId(text))
        }
    }
}

impl From<CommitId> for String {
    fn from(id: CommitId) -> Self {
        id.0
    }
}
