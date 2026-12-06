use std::time::Duration;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD as BASE64URL, Engine as _};
use pretty_assertions::assert_eq;
use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_FIXED};

use super::{Signer, TokenCache, TOKEN_LIFETIME};
use crate::app::push::test_key::{TEST_KEY_ID, TEST_KEY_PEM, TEST_TEAM_ID};

/// The header and claims of `token`, after checking its signature against
/// `public_key`.
pub(in crate::app::push) fn verified(
    token: &str,
    public_key: &[u8],
) -> (serde_json::Value, serde_json::Value) {
    let (signing_input, signature) = token.rsplit_once('.').expect("three parts");
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, public_key)
        .verify(
            signing_input.as_bytes(),
            &BASE64URL.decode(signature).unwrap(),
        )
        .expect("the signature verifies with the key's public half");
    let (header, claims) = signing_input.split_once('.').unwrap();
    let decode = |part: &str| serde_json::from_slice(&BASE64URL.decode(part).unwrap()).unwrap();
    (decode(header), decode(claims))
}

// Covers: a token is the ES256 JWT APNs takes: a header naming the key, the
// team and when it was made as claims, and a signature that verifies with
// the key's public half.
// Owner: push jwt.
#[test]
fn a_token_is_an_es256_jwt_apns_takes() {
    let signer = Signer::new(TEST_KEY_PEM, TEST_KEY_ID, TEST_TEAM_ID).unwrap();
    let (header, claims) = verified(&signer.token(1_800_000_000).unwrap(), &signer.public_key());
    assert_eq!(
        (header, claims),
        (
            serde_json::json!({"alg": "ES256", "kid": TEST_KEY_ID}),
            serde_json::json!({"iss": TEST_TEAM_ID, "iat": 1_800_000_000}),
        )
    );
    assert!(Signer::new(
        "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----",
        TEST_KEY_ID,
        TEST_TEAM_ID
    )
    .is_err());
}

// Covers: one token is reused until TOKEN_LIFETIME (under APNs's hour),
// then replaced, and forgetting it, after APNs refused it as expired,
// makes a new one at once, while forgetting one already replaced keeps
// the replacement (two sends refused at once sign one new token).
// Owner: push jwt.
#[test]
fn a_token_is_reused_until_it_ages_then_renewed() {
    let cache = TokenCache::new(Signer::new(TEST_KEY_PEM, TEST_KEY_ID, TEST_TEAM_ID).unwrap());
    let start = 1_800_000_000;
    let lifetime = TOKEN_LIFETIME.as_secs();
    let first = cache.token(start).unwrap();
    assert_eq!(cache.token(start + lifetime - 1).unwrap(), first);
    let renewed = cache.token(start + lifetime).unwrap();
    assert_ne!(renewed, first);
    // A clock set back renews rather than keep a token of the future.
    let earlier = cache.token(start + lifetime - 1).unwrap();
    assert_ne!(earlier, renewed);
    cache.forget(&renewed);
    assert_eq!(cache.token(start + lifetime - 1).unwrap(), earlier);
    cache.forget(&earlier);
    assert_ne!(cache.token(start + lifetime - 1).unwrap(), earlier);
    assert!(TOKEN_LIFETIME < Duration::from_secs(60 * 60));
}
