//! What an input request asked, as a short token ([`wire::AskFingerprint`]):
//! a push carries it in its sealed content, and an answer from the lock
//! screen echoes it, which the daemon checks against the request still open
//! under that id (`sessions/inputs.rs`). Only the daemon computes it.

use rho_protocol as wire;

/// The fingerprint of `ask`: the unpadded base64url of the first 16 bytes
/// of the SHA-256 of `ask`'s JSON, every object's keys sorted, no
/// whitespace. `None` for an ask JSON cannot hold, as one naming a path
/// that is not UTF-8.
pub(crate) fn of(ask: &wire::Ask) -> Option<wire::AskFingerprint> {
    use base64::Engine as _;
    use sha2::Digest as _;

    let value = serde_json::to_value(ask).ok()?;
    let canonical = serde_json::to_vec(&sorted(value)).ok()?;
    let digest = sha2::Sha256::digest(&canonical);
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&digest[..16]);
    Some(wire::AskFingerprint::new(token))
}

/// `value` with every object's keys in byte order, whatever order the map
/// keeps them in (`serde_json`'s `preserve_order`, which a dependency may
/// turn on, keeps insertion order).
fn sorted(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut entries: Vec<_> = map.into_iter().collect();
            entries.sort_by(|left, right| left.0.cmp(&right.0));
            serde_json::Value::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (key, sorted(value)))
                    .collect(),
            )
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(sorted).collect())
        }
        other => other,
    }
}

#[cfg(test)]
#[path = "fingerprint_tests.rs"]
mod tests;
