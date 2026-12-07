//! The pairing string: everything a client needs to reach a machine's
//! WebSocket bridge (`rho daemon serve --http`), in one line to copy from
//! that machine to the client.
//!
//! It is `rho_pair_<version>_` followed by the unpadded base64url of a JSON
//! object, so it holds only letters, digits, `_` and `-`: a terminal's
//! double-click selects all of it, and no shell or URL quoting changes it.
//! The version is that of the object's shape. Fields a later rho adds to
//! the object leave it as it is, and a reader ignores fields it does not
//! know; only a shape an older reader cannot use raises it.
//!
//! - Version 1, a [`Pairing`], carries the bridge's long-lived bearer
//!   token. `rho daemon bridge setup` and `bridge pair` print it once.
//! - Version 2, a [`CodePairing`], carries a one-time [`PairingCode`]
//!   instead, which the new device exchanges for a token of its own on
//!   first use. [`crate::methods::DEVICE_PAIR`] answers it. A version-2
//!   string also says what its code is for ([`PairingIntent`]): pairing a
//!   device, or linking another machine, which
//!   [`crate::methods::MESH_LINK_CODE`] answers. An older reader, which
//!   ignores the fields that say so, reads every one as a device's; the
//!   machine that minted the code refuses it for anything else.
//!
//! [`AnyPairing`] reads either. [`Pairing`]'s own `FromStr` reads only
//! version 1, so a client that cannot redeem a code refuses version 2 as
//! [`PairingError::Newer`].
//!
//! Either string carries a secret, so treat it as one.

use std::{fmt, str::FromStr};

use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::DaemonId;

/// What every pairing string starts with, before its version.
const PREFIX: &str = "rho_pair_";

/// The version of the object a [`Pairing`] writes.
const TOKEN_VERSION: u32 = 1;

/// The version of the object a [`CodePairing`] writes, and the newest
/// [`AnyPairing`] reads.
const CODE_VERSION: u32 = 2;

const BASE64: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// Where a machine's bridge is, how to authenticate to it, and what the
/// machine calls itself. `Display` writes the pairing string, secret
/// included; `Debug` leaves the secret out.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): make Pairing the enum of every version a pairing string has (Token and Code), rename today's Pairing struct to TokenPairing, keeping its version-1-only FromStr that refuses version 2 as Newer, and remove AnyPairing.
///
/// A public struct cannot become an enum in a minor, so [`AnyPairing`]
/// reads every version beside it until then.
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

    fn decode(json: &[u8]) -> Result<Self, PairingError> {
        let payload: PayloadV1 = serde_json::from_slice(json).map_err(|_| PairingError::Damaged)?;
        Ok(Self {
            url: payload.url.parse()?,
            token: payload.token.parse()?,
            name: payload.name,
        })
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
        write_pairing(formatter, TOKEN_VERSION, &payload)
    }
}

impl FromStr for Pairing {
    type Err = PairingError;

    /// Reads a version-1 pairing string, refusing a later version as
    /// [`PairingError::Newer`]. Whitespace anywhere in `text` is ignored, as
    /// a terminal or a mail client may wrap a long line where it is pasted.
    fn from_str(text: &str) -> Result<Self, PairingError> {
        let (version, json) = read_pairing(text, TOKEN_VERSION)?;
        match version {
            TOKEN_VERSION => Pairing::decode(&json),
            // `read_pairing` refuses a later one; the version is never 0.
            _ => Err(PairingError::Damaged),
        }
    }
}

/// Where a machine's bridge is, the one-time code a new device redeems
/// there for a token of its own, or another machine redeems to link with
/// it, and what the machine calls itself: a version-2 pairing string.
/// `Display` writes it, code included; `Debug` leaves the code out.
/// [`AnyPairing`] reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CodePairing {
    /// The bridge's WebSocket endpoint, on whose host the code is redeemed.
    pub url: BridgeUrl,
    /// The code, good once and for a few minutes.
    pub code: PairingCode,
    /// The machine's host name, untrusted as [`Pairing::name`] is.
    pub name: String,
    /// What the code is for, as the machine recorded when it minted it.
    pub intent: PairingIntent,
}

/// What a version-2 pairing string's code is for. The machine that minted
/// the code records it, and refuses the code for anything else, so a link
/// code never becomes a device's full-access token. The string carries it
/// too, so a client can say what a string is before it redeems it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PairingIntent {
    /// Pair a device, such as a phone, with the machine's bridge
    /// ([`crate::methods::DEVICE_PAIR`]).
    Device,
    /// Link another machine with the daemon `machine`
    /// ([`crate::methods::MESH_LINK`]), which must answer as that daemon
    /// before the linking machine sends it anything.
    #[non_exhaustive]
    Link { machine: DaemonId },
}

/// The `kind` a version-2 string names for [`PairingIntent::Link`]; one
/// without a `kind` is a device's.
const LINK_KIND: &str = "link";

impl CodePairing {
    /// The pairing of the bridge at `url`, where `code` is redeemed, on the
    /// machine called `name`, for a device.
    pub fn new(url: BridgeUrl, code: PairingCode, name: impl Into<String>) -> Self {
        Self {
            url,
            code,
            name: name.into(),
            intent: PairingIntent::Device,
        }
    }

    /// The pairing, whose code links another machine with the daemon
    /// `machine` rather than pairing a device.
    pub fn for_link(self, machine: DaemonId) -> Self {
        Self {
            intent: PairingIntent::Link { machine },
            ..self
        }
    }

    fn decode(json: &[u8]) -> Result<Self, PairingError> {
        let payload: PayloadV2 = serde_json::from_slice(json).map_err(|_| PairingError::Damaged)?;
        let intent = match (payload.kind.as_deref(), payload.daemon_id) {
            (None, _) => PairingIntent::Device,
            (Some(LINK_KIND), Some(machine)) => PairingIntent::Link {
                machine: DaemonId::new(machine).map_err(|_| PairingError::Damaged)?,
            },
            (Some(LINK_KIND), None) => return Err(PairingError::Damaged),
            (Some(_), _) => return Err(PairingError::UnknownKind),
        };
        Ok(Self {
            url: payload.url.parse()?,
            code: payload.code.parse()?,
            name: payload.name,
            intent,
        })
    }
}

/// The JSON object a pairing string encodes, version 2. `kind` and
/// `daemon_id` came later, so a device's string leaves them out, as before.
#[derive(Serialize, Deserialize)]
struct PayloadV2 {
    url: String,
    code: String,
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    daemon_id: Option<String>,
}

impl fmt::Display for CodePairing {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (kind, daemon_id) = match &self.intent {
            PairingIntent::Device => (None, None),
            PairingIntent::Link { machine } => {
                (Some(LINK_KIND.to_owned()), Some(machine.to_string()))
            }
        };
        let payload = PayloadV2 {
            url: self.url.0.clone(),
            code: self.code.0.clone(),
            name: self.name.clone(),
            kind,
            daemon_id,
        };
        write_pairing(formatter, CODE_VERSION, &payload)
    }
}

/// A pairing string of any version this crate reads, for a client that
/// pairs both ways.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): make Pairing the enum of every version a pairing string has (Token and Code), rename today's Pairing struct to TokenPairing, keeping its version-1-only FromStr that refuses version 2 as Newer, and remove AnyPairing.
///
/// [`Pairing`] is a public struct whose `FromStr` reads only version 1, and
/// turning it into an enum is a major change, so the reader of every version
/// is this type beside it until then.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AnyPairing {
    /// Version 1: the bridge's token itself.
    Token(Pairing),
    /// Version 2: a one-time code to redeem for a token.
    Code(CodePairing),
}

impl FromStr for AnyPairing {
    type Err = PairingError;

    /// Reads a pairing string of version 1 or 2, refusing a later one as
    /// [`PairingError::Newer`]. Whitespace is ignored, as for [`Pairing`].
    fn from_str(text: &str) -> Result<Self, PairingError> {
        let (version, json) = read_pairing(text, CODE_VERSION)?;
        match version {
            TOKEN_VERSION => Pairing::decode(&json).map(Self::Token),
            CODE_VERSION => CodePairing::decode(&json).map(Self::Code),
            // `read_pairing` refuses a later one; the version is never 0.
            _ => Err(PairingError::Damaged),
        }
    }
}

/// Writes `payload` as a pairing string of `version`.
fn write_pairing(
    formatter: &mut fmt::Formatter<'_>,
    version: u32,
    payload: &impl Serialize,
) -> fmt::Result {
    let json = serde_json::to_vec(payload).map_err(|_| fmt::Error)?;
    write!(formatter, "{PREFIX}{version}_{}", BASE64.encode(json))
}

/// Reads a pairing string's version and its object's JSON, without the
/// whitespace a paste may add. A version above `newest` is
/// [`PairingError::Newer`] before its object is read, since its shape is
/// unknown; one below 1 is damaged.
fn read_pairing(text: &str, newest: u32) -> Result<(u32, Vec<u8>), PairingError> {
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
    if version > newest {
        return Err(PairingError::Newer { version });
    }
    let json = BASE64.decode(payload).map_err(|_| PairingError::Damaged)?;
    Ok((version, json))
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
    /// A newer rho wrote it for something this client does not know, in a
    /// version it reads.
    #[error("this pairing string is for something newer than this client knows; update it")]
    UnknownKind,
    /// Its address is not a bridge's.
    #[error(transparent)]
    Url(#[from] BridgeUrlError),
    /// Its token is not a bridge's.
    #[error(transparent)]
    Token(#[from] BridgeTokenError),
    /// Its one-time code is not a pairing code.
    #[error(transparent)]
    Code(#[from] PairingCodeError),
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

    /// Where the bridge serves `path` over plain HTTP beside its
    /// WebSocket: `ws://` as `http://` and `wss://` as `https://`, with
    /// `path`'s segments in place of the last segment of the WebSocket's
    /// path, so `ws://100.101.102.103:8766/ws` serves `link/finish` at
    /// `http://100.101.102.103:8766/link/finish`, and
    /// `wss://devbox.example.com/rho/ws` at
    /// `https://devbox.example.com/rho/link/finish`.
    pub fn beside(&self, path: &str) -> String {
        let mut url = url::Url::parse(&self.0).expect("a bridge URL is a URL");
        let scheme = if self.is_secure() { "https" } else { "http" };
        url.set_scheme(scheme)
            .expect("ws, wss, http and https are all special schemes");
        if let Ok(mut segments) = url.path_segments_mut() {
            segments
                .pop_if_empty()
                .pop()
                .extend(path.trim_start_matches('/').split('/'));
        }
        url.into()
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

/// A one-time pairing code: `rho_code_` and 32 lowercase hex digits, 128
/// random bits. A new device redeems it once, within minutes of its
/// minting, for a bridge token of its own. `Debug` leaves the secret out.
#[derive(Clone, PartialEq, Eq)]
pub struct PairingCode(String);

impl PairingCode {
    /// What every pairing code starts with, so a leaked one is recognized.
    pub const PREFIX: &'static str = "rho_code_";

    /// Hex digits after the prefix: 16 random bytes.
    const HEX_DIGITS: usize = 32;

    /// The secret, as the device presents it when it redeems the code.
    pub fn secret(&self) -> &str {
        &self.0
    }
}

impl FromStr for PairingCode {
    type Err = PairingCodeError;

    fn from_str(text: &str) -> Result<Self, PairingCodeError> {
        let text = text.trim();
        let digits = text.strip_prefix(Self::PREFIX).ok_or(PairingCodeError)?;
        let valid = digits.len() == Self::HEX_DIGITS
            && digits
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        valid.then(|| Self(text.to_owned())).ok_or(PairingCodeError)
    }
}

impl fmt::Debug for PairingCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PairingCode(..)")
    }
}

/// Text that is not a pairing code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the pairing code is not rho_code_ and 32 hex digits")]
pub struct PairingCodeError;

#[cfg(test)]
#[path = "pairing_tests.rs"]
mod tests;
