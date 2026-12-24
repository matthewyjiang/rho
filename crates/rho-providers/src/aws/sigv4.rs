//! AWS Signature Version 4 for a single request with a fully buffered body.
//!
//! Follows the published algorithm for services other than S3: each path
//! segment of the canonical URI is encoded a second time, query parameters
//! are sorted after encoding, and the signed headers are `host`,
//! `x-amz-date`, the session token when present, and any the caller adds.

use std::time::SystemTime;

use sha2::{Digest, Sha256};
use url::Url;

use super::AwsCredentials;

const ALGORITHM: &str = "AWS4-HMAC-SHA256";

/// Where and when a request is signed.
pub(crate) struct SigningScope<'a> {
    pub(crate) region: &'a str,
    pub(crate) service: &'a str,
    pub(crate) time: SystemTime,
}

/// Headers to send with a signed request, `authorization` last.
pub(crate) type SignedHeaders = Vec<(&'static str, String)>;

/// Signs `method` `url` with `payload`. `extra_headers` are signed and must
/// be sent unchanged; their names must be lowercase.
pub(crate) fn sign(
    method: &str,
    url: &Url,
    extra_headers: &[(&str, &str)],
    payload: &[u8],
    credentials: &AwsCredentials,
    scope: &SigningScope<'_>,
) -> SignedHeaders {
    let datetime = chrono::DateTime::<chrono::Utc>::from(scope.time);
    let amz_date = datetime.format("%Y%m%dT%H%M%SZ").to_string();
    let date = datetime.format("%Y%m%d").to_string();
    let host = match url.port() {
        Some(port) => format!("{}:{port}", url.host_str().unwrap_or_default()),
        None => url.host_str().unwrap_or_default().to_owned(),
    };

    let mut headers: Vec<(String, String)> = vec![
        ("host".into(), host),
        ("x-amz-date".into(), amz_date.clone()),
    ];
    if let Some(token) = credentials.session_token() {
        headers.push(("x-amz-security-token".into(), token.to_owned()));
    }
    headers.extend(
        extra_headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), collapse_spaces(value))),
    );
    headers.sort();
    let signed_headers = headers
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>()
        .join(";");
    let canonical_headers: String = headers
        .iter()
        .map(|(name, value)| format!("{name}:{value}\n"))
        .collect();

    let canonical_request = format!(
        "{method}\n{}\n{}\n{canonical_headers}\n{signed_headers}\n{}",
        canonical_uri(url),
        canonical_query(url),
        hex::encode(Sha256::digest(payload)),
    );
    let credential_scope = format!("{date}/{}/{}/aws4_request", scope.region, scope.service);
    let string_to_sign = format!(
        "{ALGORITHM}\n{amz_date}\n{credential_scope}\n{}",
        hex::encode(Sha256::digest(canonical_request.as_bytes()))
    );

    let secret = format!("AWS4{}", credentials.secret_access_key());
    let key = hmac_sha256(secret.as_bytes(), date.as_bytes());
    let key = hmac_sha256(&key, scope.region.as_bytes());
    let key = hmac_sha256(&key, scope.service.as_bytes());
    let key = hmac_sha256(&key, b"aws4_request");
    let signature = hex::encode(hmac_sha256(&key, string_to_sign.as_bytes()));

    let mut signed = vec![("x-amz-date", amz_date)];
    if let Some(token) = credentials.session_token() {
        signed.push(("x-amz-security-token", token.to_owned()));
    }
    signed.push((
        "authorization",
        format!(
            "{ALGORITHM} Credential={}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}",
            credentials.access_key_id()
        ),
    ));
    signed
}

/// Percent-encodes every byte but RFC 3986 unreserved characters, and `/`
/// when `keep_slash` is set.
pub(crate) fn uri_encode(value: &str, keep_slash: bool) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            b'/' if keep_slash => encoded.push('/'),
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

/// The path as sent, encoded once more. A path segment the caller encoded
/// (`%3A` for `:`) is therefore signed as `%253A`.
fn canonical_uri(url: &Url) -> String {
    let path = url.path();
    if path.is_empty() {
        "/".into()
    } else {
        uri_encode(path, /*keep_slash*/ true)
    }
}

fn canonical_query(url: &Url) -> String {
    let mut pairs = url
        .query_pairs()
        .map(|(name, value)| {
            (
                uri_encode(&name, /*keep_slash*/ false),
                uri_encode(&value, /*keep_slash*/ false),
            )
        })
        .collect::<Vec<_>>();
    pairs.sort();
    pairs
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("&")
}

fn collapse_spaces(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// HMAC-SHA256 (RFC 2104) over the crate's SHA-256.
pub(crate) fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut block = [0u8; BLOCK];
    if key.len() > BLOCK {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(block.map(|byte| byte ^ 0x36));
    inner.update(message);
    let mut outer = Sha256::new();
    outer.update(block.map(|byte| byte ^ 0x5c));
    outer.update(inner.finalize());
    outer.finalize().into()
}

#[cfg(test)]
#[path = "sigv4_tests.rs"]
mod tests;
