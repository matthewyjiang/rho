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
    /// The session, as [`crate::SessionId`] names it, which tapping opens.
    pub session: String,
    /// The open request, as [`crate::InputRequestId`] numbers it, which a
    /// lock-screen answer names in [`crate::methods::SESSION_ANSWER`].
    pub request: u64,
    /// The session's title, cut to fit ([`PushContent::fit`]).
    pub title: String,
    /// What the request asks, cut to fit.
    pub question: String,
    /// The answers the notification may offer, in order, for an approval;
    /// absent for a request a person answers in the app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<String>>,
}

impl PushContent {
    /// The content for request `request` of session `session`, titled
    /// `title`, asking `question`.
    pub fn new(
        session: impl Into<String>,
        request: u64,
        title: impl Into<String>,
        question: impl Into<String>,
    ) -> Self {
        Self {
            v: PUSH_CONTENT_VERSION,
            session: session.into(),
            request,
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
    /// the question first, down to [`MIN_QUESTION_CHARS`], then the title
    /// down to [`MIN_TITLE_CHARS`], each ending in `…`. The session, the
    /// request and the choices are never cut, since an answer needs them.
    /// `None` when even that does not fit.
    pub fn fit(mut self, max_bytes: usize) -> Option<Self> {
        if self.size() <= max_bytes {
            return Some(self);
        }
        for (field, floor) in [
            (Field::Question, MIN_QUESTION_CHARS),
            (Field::Title, MIN_TITLE_CHARS),
        ] {
            let chars: Vec<char> = self.text(field).chars().collect();
            // The longest prefix that fits, by bisection on characters.
            let (mut low, mut high) = (floor.min(chars.len()), chars.len());
            while low < high {
                let middle = (low + high).div_ceil(2);
                *self.text(field) = shortened(&chars, middle);
                if self.size() <= max_bytes {
                    low = middle;
                } else {
                    high = middle - 1;
                }
            }
            *self.text(field) = shortened(&chars, low);
            if self.size() <= max_bytes {
                return Some(self);
            }
        }
        None
    }

    /// The JSON's length in bytes.
    fn size(&self) -> usize {
        serde_json::to_vec(self).map_or(usize::MAX, |json| json.len())
    }

    fn text(&mut self, field: Field) -> &mut String {
        match field {
            Field::Question => &mut self.question,
            Field::Title => &mut self.title,
        }
    }
}

/// The text [`PushContent::fit`] cuts.
#[derive(Clone, Copy)]
enum Field {
    Question,
    Title,
}

/// The fewest characters [`PushContent::fit`] cuts a question to.
pub const MIN_QUESTION_CHARS: usize = 40;

/// The fewest characters [`PushContent::fit`] cuts a title to.
pub const MIN_TITLE_CHARS: usize = 20;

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
            .field("title", &"..")
            .field("question", &"..")
            .field("choices", &self.choices.as_ref().map(Vec::len))
            .finish()
    }
}

/// A [`PushContent`] sealed to a device's push key, as the notification
/// carries it under its `rho` key.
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

#[cfg(feature = "push-seal")]
mod seal;

#[cfg(feature = "push-seal")]
pub use seal::{open_push, seal_push, PushOpenError, PushSealError};

#[cfg(test)]
#[path = "push_payload_tests.rs"]
mod tests;
