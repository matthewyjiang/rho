//! The pairing string: everything a client needs to reach a machine's
//! WebSocket bridge (`rho daemon serve --http`), in one line to copy from
//! that machine to the client. `rho daemon bridge setup` prints it once,
//! and a client such as rho-ui reads it with [`Pairing`]'s `FromStr`.
//!
//! It is `rho_pair_<version>_` followed by the unpadded base64url of a JSON
//! object, so it holds only letters, digits, `_` and `-`: a terminal's
//! double-click selects all of it, and no shell or URL quoting changes it.
//! The version is that of the object's shape. Fields a later rho adds to
//! the object leave it at 1, and a reader ignores fields it does not know;
//! only a shape an older reader cannot use raises it.
//!
//! The string carries the bridge's bearer secret, so treat it as one.

use std::{fmt, str::FromStr};

use base64::Engine as _;
use serde::{Deserialize, Serialize};

/// What every pairing string starts with, before its version.
const PREFIX: &str = "rho_pair_";

/// The version of the object this crate writes, and the newest it reads.
const VERSION: u32 = 1;

const BASE64: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// Where a machine's bridge is, how to authenticate to it, and what the
/// machine calls itself. `Display` writes the pairing string, secret
/// included; `Debug` leaves the secret out.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Pairing {
    /// The bridge's WebSocket endpoint.
    pub url: BridgeUrl,
    /// The bearer token every upgrade sends as `Authorization: Bearer`.
    pub token: BridgeToken,
    /// The machine's host name, for a client to name the machine by. Read
    /// from pasted text, so it is untrusted: a client strips control
    /// characters before it shows it.
    pub name: String,
}

impl Pairing {
    /// The pairing of the bridge at `url` that accepts `token`, on the
    /// machine called `name`.
    pub fn new(url: BridgeUrl, token: BridgeToken, name: impl Into<String>) -> Self {
        Self {
            url,
            token,
            name: name.into(),
        }
    }
}

/// The JSON object a pairing string encodes, version 1.
#[derive(Serialize, Deserialize)]
struct PayloadV1 {
    url: String,
    token: String,
    name: String,
}

impl fmt::Display for Pairing {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let payload = PayloadV1 {
            url: self.url.0.clone(),
            token: self.token.0.clone(),
            name: self.name.clone(),
        };
        let json = serde_json::to_vec(&payload).map_err(|_| fmt::Error)?;
        write!(formatter, "{PREFIX}{VERSION}_{}", BASE64.encode(json))
    }
}

impl FromStr for Pairing {
    type Err = PairingError;

    /// Reads a pairing string. Whitespace anywhere in `text` is ignored, as
    /// a terminal or a mail client may wrap a long line where it is pasted.
    fn from_str(text: &str) -> Result<Self, PairingError> {
        let text: String = text.split_whitespace().collect();
        let rest = text.strip_prefix(PREFIX).ok_or(PairingError::NotPairing)?;
        let (version, payload) = rest.split_once('_').ok_or(PairingError::Damaged)?;
        // Only the digits `Display` writes: no sign and no leading zero.
        let canonical = !version.starts_with('0') && version.bytes().all(|b| b.is_ascii_digit());
        let version: u32 = version
            .parse()
            .ok()
            .filter(|_| canonical)
            .ok_or(PairingError::Damaged)?;
        match version.cmp(&VERSION) {
            std::cmp::Ordering::Greater => return Err(PairingError::Newer { version }),
            std::cmp::Ordering::Less => return Err(PairingError::Damaged),
            std::cmp::Ordering::Equal => {}
        }
        let json = BASE64.decode(payload).map_err(|_| PairingError::Damaged)?;
        let payload: PayloadV1 =
            serde_json::from_slice(&json).map_err(|_| PairingError::Damaged)?;
        Ok(Self {
            url: payload.url.parse()?,
            token: payload.token.parse()?,
            name: payload.name,
        })
    }
}

/// Why text is not a pairing string this crate reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PairingError {
    /// It does not start with `rho_pair_`.
    #[error("this is not a rho pairing string")]
    NotPairing,
    /// A newer rho wrote it, in a shape this client cannot read.
    #[error("this pairing string is version {version}, newer than this client reads; update it")]
    Newer { version: u32 },
    /// It starts as one but does not decode, as when only part was copied.
    #[error("this pairing string is damaged; copy all of it")]
    Damaged,
    /// Its address is not a bridge's.
    #[error(transparent)]
    Url(#[from] BridgeUrlError),
    /// Its token is not a bridge's.
    #[error(transparent)]
    Token(#[from] BridgeTokenError),
}

/// A bridge's WebSocket endpoint: `ws://` or `wss://`, a host, an optional
/// port, and a path, `/ws` when none is given, as the bridge serves. It
/// carries no credentials, query or fragment. Whether `ws://` may carry a
/// token to its host is the client's to decide where it connects.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BridgeUrl(String);

/// The path the bridge serves its WebSocket at.
const BRIDGE_PATH: &str = "/ws";

impl BridgeUrl {
    /// The URL in its normal form, as `url::Url` writes it.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether it is `wss://`, so TLS carries the token.
    pub fn is_secure(&self) -> bool {
        self.0.starts_with("wss://")
    }
}

impl FromStr for BridgeUrl {
    type Err = BridgeUrlError;

    fn from_str(text: &str) -> Result<Self, BridgeUrlError> {
        let mut url = url::Url::parse(text.trim()).map_err(|_| BridgeUrlError::NotAUrl)?;
        if !matches!(url.scheme(), "ws" | "wss") {
            return Err(BridgeUrlError::NotWebSocket);
        }
        // `ws` and `wss` are special schemes: `Url::parse` refuses one
        // without a host.
        if !url.username().is_empty() || url.password().is_some() {
            return Err(BridgeUrlError::Credentials);
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(BridgeUrlError::QueryOrFragment);
        }
        if url.path() == "/" {
            url.set_path(BRIDGE_PATH);
        }
        Ok(Self(url.into()))
    }
}

impl fmt::Display for BridgeUrl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Why text is not a bridge's WebSocket endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum BridgeUrlError {
    #[error("the bridge's address is not a URL")]
    NotAUrl,
    #[error("the bridge's address does not start with ws:// or wss://")]
    NotWebSocket,
    #[error("the bridge's address carries a user name or password")]
    Credentials,
    #[error("the bridge's address has a ? or #")]
    QueryOrFragment,
}

/// A bridge's bearer token: `rho_daemon_` and 64 lowercase hex digits, as
/// `rho daemon token rotate` prints it. `Debug` leaves the secret out.
#[derive(Clone, PartialEq, Eq)]
pub struct BridgeToken(String);

impl BridgeToken {
    /// What every bridge token starts with.
    pub const PREFIX: &'static str = "rho_daemon_";

    /// Hex digits after the prefix: 32 random bytes.
    const HEX_DIGITS: usize = 64;

    /// The secret, to send as `Authorization: Bearer <secret>`.
    pub fn secret(&self) -> &str {
        &self.0
    }
}

impl FromStr for BridgeToken {
    type Err = BridgeTokenError;

    fn from_str(text: &str) -> Result<Self, BridgeTokenError> {
        let text = text.trim();
        let digits = text.strip_prefix(Self::PREFIX).ok_or(BridgeTokenError)?;
        let valid = digits.len() == Self::HEX_DIGITS
            && digits
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        valid.then(|| Self(text.to_owned())).ok_or(BridgeTokenError)
    }
}

impl fmt::Debug for BridgeToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("BridgeToken(..)")
    }
}

/// Text that is not a bridge token.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the bridge's token is not rho_daemon_ and 64 hex digits")]
pub struct BridgeTokenError;

#[cfg(test)]
#[path = "pairing_tests.rs"]
mod tests;
