//! Redeeming a version-2 pairing string's one-time code for a bridge token
//! of the device's own: `POST /pair` on the bridge, the one request a
//! device makes before it holds a token, so plain HTTP beside the
//! WebSocket.
//!
//! The device sends a [`PairRequest`] as JSON to
//! [`CodePairing::redeem_url`] and reads a [`PairResponse`] from a `200`.
//! The code dies on that first use, whatever the answer. Other answers are
//! a short reason as text: `400` for a request that is not one, `403` for a
//! code the machine did not issue or that was already used, `410` for an
//! expired one; a new pairing string is needed for either of those. A
//! `503` says the bridge is busy redeeming other codes: try again after
//! its `Retry-After`.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{CodePairing, PairingCode};

/// The last path segment the bridge redeems codes at, in place of its
/// WebSocket's.
const PAIR_SEGMENT: &str = "pair";

impl CodePairing {
    /// Where the device redeems the code: the bridge's address over HTTP,
    /// `ws://` as `http://` and `wss://` as `https://`, with the last
    /// segment of its path `pair` in place of the WebSocket's, so
    /// `ws://100.101.102.103:8766/ws` redeems at
    /// `http://100.101.102.103:8766/pair` and
    /// `wss://devbox.example.com/rho/ws` at
    /// `https://devbox.example.com/rho/pair`.
    pub fn redeem_url(&self) -> String {
        let mut url = url::Url::parse(self.url.as_str()).expect("a bridge URL is a URL");
        let scheme = if self.url.is_secure() {
            "https"
        } else {
            "http"
        };
        url.set_scheme(scheme)
            .expect("ws, wss, http and https are all special schemes");
        if let Ok(mut segments) = url.path_segments_mut() {
            segments.pop_if_empty().pop().push(PAIR_SEGMENT);
        }
        url.into()
    }
}

/// The body of `POST /pair`. `Debug` leaves the code out.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PairRequest {
    /// The pairing string's code, as [`PairingCode::secret`] gives it.
    pub code: String,
    /// What the device calls itself, such as "Matthew's iPhone". When the
    /// pairing chose no name, the device's token is named for it: the
    /// bridge keeps letters, digits, `-` and `_`, and adds a suffix when
    /// another device holds the name.
    pub device_name: String,
    /// What the device runs, such as `ios`: up to 32 ASCII letters,
    /// digits, `-`, `_` or `.`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
}

impl PairRequest {
    /// A request redeeming `code` for the device called `device_name`.
    pub fn new(code: &PairingCode, device_name: impl Into<String>) -> Self {
        Self {
            code: code.secret().to_owned(),
            device_name: device_name.into(),
            platform: None,
        }
    }

    /// The request, saying the device runs `platform`.
    pub fn with_platform(self, platform: impl Into<String>) -> Self {
        Self {
            platform: Some(platform.into()),
            ..self
        }
    }
}

impl fmt::Debug for PairRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairRequest")
            .field("code", &"..")
            .field("device_name", &self.device_name)
            .field("platform", &self.platform)
            .finish()
    }
}

/// What `POST /pair` answers with `200`. `Debug` leaves the token out.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PairResponse {
    /// The device's own bearer token, a [`crate::BridgeToken`]'s secret,
    /// which it sends on every upgrade from now on. It is shown only this
    /// once.
    pub token: String,
    /// The name the token was given, which `rho daemon token list` shows.
    pub name: String,
}

impl PairResponse {
    /// The answer handing token `token`, named `name`, to the device.
    pub fn new(token: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            token: token.into(),
            name: name.into(),
        }
    }
}

impl fmt::Debug for PairResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairResponse")
            .field("token", &"..")
            .field("name", &self.name)
            .finish()
    }
}
