//! The provider token APNs takes on every request: an ES256 JWT signed with
//! the team's `.p8` key, its header naming the key (`kid`) and its claims
//! the team (`iss`) and when it was made (`iat`). APNs refuses one older
//! than an hour and one made more often than every 20 minutes, so a
//! [`TokenCache`] reuses a token until [`TOKEN_LIFETIME`] and then makes a
//! new one.

use std::time::Duration;

use anyhow::Context as _;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as BASE64URL, Engine as _};
use ring::{
    rand::SystemRandom,
    signature::{EcdsaKeyPair, ECDSA_P256_SHA256_FIXED_SIGNING},
};

/// How long a token is reused: past APNs's 20-minute floor between new
/// tokens, and well inside its hour, so a clock a few minutes off or a slow
/// send never presents an expired one.
pub(super) const TOKEN_LIFETIME: Duration = Duration::from_secs(40 * 60);

/// Signs tokens with one `.p8` key.
pub(crate) struct Signer {
    key: EcdsaKeyPair,
    rng: SystemRandom,
    key_id: String,
    team_id: String,
}

impl Signer {
    /// A signer with the PKCS#8 P-256 key in `key_pem`, as Apple's `.p8`
    /// files hold it.
    pub(crate) fn new(key_pem: &str, key_id: &str, team_id: &str) -> anyhow::Result<Self> {
        let der = pem_der(key_pem).context("the key is not PEM")?;
        let rng = SystemRandom::new();
        let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der, &rng)
            .map_err(|error| anyhow::anyhow!("the key is not a PKCS#8 P-256 key: {error}"))?;
        Ok(Self {
            key,
            rng,
            key_id: key_id.to_owned(),
            team_id: team_id.to_owned(),
        })
    }

    /// A token made at `issued_at`, in Unix seconds.
    pub(super) fn token(&self, issued_at: u64) -> anyhow::Result<String> {
        let header = serde_json::json!({"alg": "ES256", "kid": self.key_id});
        let claims = serde_json::json!({"iss": self.team_id, "iat": issued_at});
        let signing_input = format!(
            "{}.{}",
            BASE64URL.encode(header.to_string()),
            BASE64URL.encode(claims.to_string())
        );
        let signature = self
            .key
            .sign(&self.rng, signing_input.as_bytes())
            .map_err(|_| anyhow::anyhow!("could not sign the APNs token"))?;
        Ok(format!(
            "{signing_input}.{}",
            BASE64URL.encode(signature.as_ref())
        ))
    }

    /// The key's public half, uncompressed, for tests that verify tokens.
    #[cfg(test)]
    pub(super) fn public_key(&self) -> Vec<u8> {
        use ring::signature::KeyPair as _;
        self.key.public_key().as_ref().to_vec()
    }
}

/// A token in use, and the Unix second it was made, its `iat`.
struct Cached {
    token: String,
    issued_at: u64,
}

/// Reuses one token until [`TOKEN_LIFETIME`], then makes another.
pub(super) struct TokenCache {
    signer: Signer,
    cached: std::sync::Mutex<Option<Cached>>,
}

impl TokenCache {
    pub(super) fn new(signer: Signer) -> Self {
        Self {
            signer,
            cached: std::sync::Mutex::default(),
        }
    }

    /// The token to send at `unix_now`, in Unix seconds. Aged by the wall
    /// clock, as APNs ages its `iat`: a monotonic clock stops while the
    /// machine sleeps, so a token would outlive APNs's hour across a night.
    /// A clock set back past the token's `iat` renews it too.
    pub(super) fn token(&self, unix_now: u64) -> anyhow::Result<String> {
        let mut cached = self
            .cached
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(current) = cached.as_ref().filter(|current| {
            unix_now
                .checked_sub(current.issued_at)
                .is_some_and(|age| age < TOKEN_LIFETIME.as_secs())
        }) {
            return Ok(current.token.clone());
        }
        let token = self.signer.token(unix_now)?;
        *cached = Some(Cached {
            token: token.clone(),
            issued_at: unix_now,
        });
        Ok(token)
    }

    /// Forgets `refused`, so the next send makes another: after APNs
    /// refused it as expired. A token another send already renewed stays,
    /// so two sends refused at once don't each sign one.
    pub(super) fn forget(&self, refused: &str) {
        let mut cached = self
            .cached
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cached
            .as_ref()
            .is_some_and(|current| current.token == refused)
        {
            *cached = None;
        }
    }
}

/// The DER inside a PEM block: the lines between its `-----` lines,
/// base64.
fn pem_der(pem: &str) -> Option<Vec<u8>> {
    let body: String = pem
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("-----"))
        .collect();
    base64::engine::general_purpose::STANDARD.decode(body).ok()
}

#[cfg(test)]
#[path = "jwt_tests.rs"]
pub(super) mod tests;
