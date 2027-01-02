//! What a push notification about a session carries for the device it is
//! sent to: a [`PushContent`] sealed to the device's push key
//! ([`crate::methods::DEVICE_PUSH_REGISTER`]), so the push service, which
//! sees the notification, sees only ciphertext. The device opens it in its
//! notification extension to show the session's title and question, and
//! to answer from the lock screen.
//!
//! Sealing is HPKE (RFC 9180) in base mode with DHKEM(X25519, HKDF-SHA256),
//! HKDF-SHA256 and ChaCha20-Poly1305, `info` [`PUSH_INFO`] and empty `aad`.
//! The plaintext is the JSON of a [`PushContent`]. The notification carries
//! the result as a [`SealedPush`]: HPKE's encapsulated key and the
//! ciphertext, each unpadded base64url. The session and request are in the
//! sealed content, not in `info` or `aad`, so the device learns them only
//! from what it opened, and needs nothing in the clear to open it.
//!
//! [`seal_push`] and [`open_push`] need the `push-seal` feature, which
//! pulls in the `hpke` crate and Rust 1.87. Without it, the types are here
//! for a client that opens payloads by other means, as iOS's CryptoKit
//! does. `docs/push.md` gives the whole notification and a test vector.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// HPKE's `info` for every sealed push: names what the key is for and the
/// format's version, so a key's other use cannot open one.
pub const PUSH_INFO: &[u8] = b"rho push v1";

/// The version of [`PushContent`] this crate writes and reads.
pub const PUSH_CONTENT_VERSION: u32 = 1;

/// The most bytes a [`PushContent`]'s JSON may take, which
/// [`PushContent::fit`] cuts it to before it is sealed: what is left of
/// APNs's 4096 once the clear part, with a machine name and a session id of
/// up to 64 bytes each, and the seal's tag and base64url are counted.
pub const PUSH_CONTENT_MAX_BYTES: usize = 2800;

/// What a sealed push holds: which session's request needs the person, and
/// what to show and offer. Protocol minors may add optional fields, which
/// an older device ignores. `Debug` leaves the text out.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PushContent {
    /// [`PUSH_CONTENT_VERSION`]. A device that reads an unknown version
    /// shows the notification's clear text alone.
    pub v: u32,
    /// The session, which tapping opens.
    pub session: crate::SessionId,
    /// The open request, which a lock-screen answer names in
    /// [`crate::methods::SESSION_ANSWER`]. A daemon with
    /// [`crate::DaemonFeature::UniqueInputIds`] does not give it to another
    /// of the session's requests, save in the cases that feature names, so
    /// an answer to a request that closed is refused as
    /// [`crate::ErrorCode::InputNotOpen`]; an earlier daemon starts the ids
    /// over when it restarts or reloads the session. Only a daemon with
    /// [`crate::DaemonFeature::AnswerFingerprints`] tells a reused id apart
    /// by [`Self::fingerprint`]; an earlier one checks nothing.
    pub request: crate::InputRequestId,
    /// What the request asked, as an opaque token: a lock-screen answer
    /// sends it back with the answer
    /// ([`crate::SessionAnswerParams::fingerprint`]), and a daemon with
    /// [`crate::DaemonFeature::AnswerFingerprints`] refuses the answer as
    /// [`crate::ErrorCode::FingerprintMismatch`] when the open request
    /// `request` no longer asks the same. A device never computes it: echo
    /// it.
    pub fingerprint: AskFingerprint,
    /// The session's title, cut to fit ([`PushContent::fit`]).
    pub title: String,
    /// What the request asks, cut to fit.
    pub question: String,
    /// The answers the notification may offer, in order, for a tool
    /// approval; absent for a request a person answers in the app, as a
    /// plan approval is, whose answer names a permission mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<String>>,
}

impl PushContent {
    /// The content for request `request` of session `session`, whose ask
    /// has `fingerprint`, titled `title`, asking `question`.
    pub fn new(
        session: crate::SessionId,
        request: crate::InputRequestId,
        fingerprint: AskFingerprint,
        title: impl Into<String>,
        question: impl Into<String>,
    ) -> Self {
        Self {
            v: PUSH_CONTENT_VERSION,
            session,
            request,
            fingerprint,
            title: title.into(),
            question: question.into(),
            choices: None,
        }
    }

    /// The content, offering `choices` from the lock screen.
    pub fn with_choices(self, choices: Vec<String>) -> Self {
        Self {
            choices: Some(choices),
            ..self
        }
    }

    /// The content with its text cut so its JSON is at most `max_bytes`:
    /// the question first, down to 40 characters, then the title down to
    /// 20, each ending in `…`. The session, the request, the fingerprint
    /// and the choices are never cut, since an answer needs them.
    /// `None` when even that does not fit.
    pub fn fit(self, max_bytes: usize) -> Option<Self> {
        fitted(self, max_bytes)
    }
}

impl CutToFit for PushContent {
    fn text(&mut self, field: Field) -> &mut String {
        match field {
            Field::Question => &mut self.question,
            Field::Title => &mut self.title,
        }
    }
}

/// Content whose text [`fitted`] cuts. An implementor gives the text of
/// each field; the rest of it is never cut.
trait CutToFit: Serialize {
    fn text(&mut self, field: Field) -> &mut String;

    /// The JSON's length in bytes.
    fn size(&self) -> usize {
        serde_json::to_vec(self).map_or(usize::MAX, |json| json.len())
    }
}

/// `content` with its text cut so its JSON is at most `max_bytes`, as
/// [`PushContent::fit`] says; `None` when even that does not fit.
fn fitted<C: CutToFit>(mut content: C, max_bytes: usize) -> Option<C> {
    if content.size() <= max_bytes {
        return Some(content);
    }
    for (field, floor) in [
        (Field::Question, MIN_QUESTION_CHARS),
        (Field::Title, MIN_TITLE_CHARS),
    ] {
        let chars: Vec<char> = content.text(field).chars().collect();
        // The longest prefix that fits, by bisection on characters.
        let (mut low, mut high) = (floor.min(chars.len()), chars.len());
        while low < high {
            let middle = (low + high).div_ceil(2);
            *content.text(field) = shortened(&chars, middle);
            if content.size() <= max_bytes {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        *content.text(field) = shortened(&chars, low);
        if content.size() <= max_bytes {
            return Some(content);
        }
    }
    None
}

/// What an input request asked, as a short opaque token (22 characters of
/// base64url): equal for the same ask, different for another. The daemon
/// makes it and checks it; a device only stores and echoes it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct AskFingerprint(String);

impl AskFingerprint {
    /// The fingerprint as its token, as it was received.
    pub fn new(token: impl Into<String>) -> Self {
        Self(token.into())
    }

    /// The token.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The text [`PushContent::fit`] cuts.
#[derive(Clone, Copy)]
enum Field {
    Question,
    Title,
}

/// The fewest characters [`PushContent::fit`] cuts a question to.
const MIN_QUESTION_CHARS: usize = 40;

/// The fewest characters [`PushContent::fit`] cuts a title to.
const MIN_TITLE_CHARS: usize = 20;

/// The first `keep` of `chars`, with `…` when that is not all of them.
fn shortened(chars: &[char], keep: usize) -> String {
    if keep >= chars.len() {
        return chars.iter().collect();
    }
    let mut text: String = chars[..keep.saturating_sub(1)].iter().collect();
    text.push('…');
    text
}

impl fmt::Debug for PushContent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PushContent")
            .field("v", &self.v)
            .field("session", &self.session)
            .field("request", &self.request)
            .field("fingerprint", &self.fingerprint)
            .field("title", &"..")
            .field("question", &"..")
            .field("choices", &self.choices.as_ref().map(Vec::len))
            .finish()
    }
}

/// A [`PushContent`] or [`SurfacePushContent`] sealed to a device's push
/// key, as the notification carries it under its `rho` key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SealedPush {
    /// HPKE's encapsulated key, 32 bytes, unpadded base64url.
    pub enc: String,
    /// The sealed JSON with its 16-byte tag, unpadded base64url.
    pub ct: String,
}

impl SealedPush {
    /// The sealed push with encapsulated key `enc` and ciphertext `ct`.
    pub fn new(enc: impl Into<String>, ct: impl Into<String>) -> Self {
        Self {
            enc: enc.into(),
            ct: ct.into(),
        }
    }
}

/// Why a push key is not one a device can register.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the push key is not 32 bytes of X25519 public key in unpadded base64url")]
pub struct PushKeyError;

/// Checks `key` is the unpadded base64url of 32 bytes, as an X25519
/// public key is. Whether it is a point a secret can be agreed with is
/// known only once something is sealed to it.
pub fn check_push_key(key: &str) -> Result<(), PushKeyError> {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(key)
        .ok()
        .filter(|bytes| bytes.len() == 32)
        .map(drop)
        .ok_or(PushKeyError)
}

/// The longest push token a device may register, in bytes.
const PUSH_TOKEN_MAX_BYTES: usize = 512;

/// Why a push token is not one a device can register.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the push token must be 1 to {PUSH_TOKEN_MAX_BYTES} ASCII letters, digits, '-' or '_'")]
pub struct PushTokenError;

/// Checks `token` is a push token the daemon registers: 1 to 512 ASCII
/// letters, digits, `-` or `_`. A sender puts it in a URL's path, so
/// nothing in it may change which path.
pub fn check_push_token(token: &str) -> Result<(), PushTokenError> {
    let well_formed = !token.is_empty()
        && token.len() <= PUSH_TOKEN_MAX_BYTES
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    well_formed.then_some(()).ok_or(PushTokenError)
}

#[cfg(feature = "push-seal")]
mod seal;
mod surface;

pub use surface::{SurfacePushContent, SURFACE_PUSH_CONTENT_VERSION};

#[cfg(feature = "push-seal")]
pub use seal::{
    open_push, open_surface_push, seal_push, seal_surface_push, PushOpenError, PushSealError,
};

#[cfg(test)]
#[path = "push_payload_tests.rs"]
mod tests;
