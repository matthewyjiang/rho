//! The conversation's id in a header, for providers whose file names one
//! (`session_header`). Shared by the four wire adapters their models construct.

use reqwest::header::{HeaderMap, HeaderName, HeaderValue, USER_AGENT};
use sha2::{Digest, Sha256};

pub(crate) struct SessionHeaders(Option<SessionHeader>);

struct SessionHeader {
    name: HeaderName,
    /// One random 128-bit identity per provider instance for SDK callers
    /// without a conversation key. Never rotate it between turns/retries.
    fallback: String,
}

impl SessionHeaders {
    pub(crate) fn new(provider: &str) -> Self {
        Self(
            crate::provider::session_header(provider).map(|name| SessionHeader {
                name: HeaderName::from_bytes(name.as_bytes()).expect("read() checked it"),
                fallback: format!("rho:{:032x}", rand::random::<u128>()),
            }),
        )
    }

    pub(crate) fn headers(&self, cache_key: Option<&str>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        let Some(SessionHeader { name, fallback }) = &self.0 else {
            return headers;
        };
        let session = cache_key
            .filter(|key| !key.trim().is_empty())
            .unwrap_or(fallback);
        // SDK cache keys need not be valid HTTP header values. Hash those keys
        // rather than dropping their conversation identity or failing a request.
        let value = HeaderValue::from_str(session).unwrap_or_else(|_| {
            HeaderValue::from_str(&format!(
                "rho:{}",
                hex::encode(Sha256::digest(session.as_bytes()))
            ))
            .expect("hex digest is a valid header value")
        });
        headers.insert(name.clone(), value);
        headers.insert(
            USER_AGENT,
            HeaderValue::from_str(&crate::rho_user_agent()).expect("Rho user agent is valid"),
        );
        headers
    }
}
