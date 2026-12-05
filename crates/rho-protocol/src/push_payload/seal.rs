//! Sealing a [`PushContent`] to a device's push key, and opening it with
//! the device's private key: the `push-seal` feature.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD as BASE64URL, Engine as _};
use hpke::{
    aead::ChaCha20Poly1305, kdf::HkdfSha256, kem::X25519HkdfSha256, Deserializable, OpModeR,
    OpModeS, Serializable,
};

use super::{PushContent, SealedPush, PUSH_INFO};

type Kem = X25519HkdfSha256;
type PublicKey = <Kem as hpke::Kem>::PublicKey;
type PrivateKey = <Kem as hpke::Kem>::PrivateKey;
type EncappedKey = <Kem as hpke::Kem>::EncappedKey;

/// Why nothing was sealed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PushSealError {
    /// The key is not the unpadded base64url of an X25519 public key a
    /// secret can be agreed with.
    #[error("the device's push key is not a usable X25519 public key")]
    Key,
}

/// Why a sealed push did not open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PushOpenError {
    /// The private key is not 32 bytes of unpadded base64url.
    #[error("the push private key is not 32 bytes of unpadded base64url")]
    Key,
    /// `enc` or `ct` is not unpadded base64url, or `enc` is no key.
    #[error("the sealed push is malformed")]
    Malformed,
    /// Sealed to another key, or altered.
    #[error("the sealed push was not sealed to this key, or was altered")]
    Unauthentic,
    /// It opened, but is not a [`PushContent`] this crate reads.
    #[error("the sealed push holds no content this version reads")]
    Content,
}

/// Seals `content` to `key`, a device's push key as it registered it: the
/// unpadded base64url of its X25519 public key.
pub fn seal_push(key: &str, content: &PushContent) -> Result<SealedPush, PushSealError> {
    let public = BASE64URL
        .decode(key)
        .ok()
        .and_then(|bytes| PublicKey::from_bytes(&bytes).ok())
        .ok_or(PushSealError::Key)?;
    let plaintext = serde_json::to_vec(content).expect("push content encodes");
    let (encapped, ciphertext) = hpke::single_shot_seal::<ChaCha20Poly1305, HkdfSha256, Kem>(
        &OpModeS::Base,
        &public,
        PUSH_INFO,
        &plaintext,
        &[],
    )
    .map_err(|_| PushSealError::Key)?;
    Ok(SealedPush::new(
        BASE64URL.encode(encapped.to_bytes()),
        BASE64URL.encode(ciphertext),
    ))
}

/// Opens `sealed` with `private_key`, the device's X25519 private key as
/// unpadded base64url: what the device's notification extension does.
pub fn open_push(private_key: &str, sealed: &SealedPush) -> Result<PushContent, PushOpenError> {
    let private = zeroize::Zeroizing::new(
        BASE64URL
            .decode(private_key)
            .map_err(|_| PushOpenError::Key)?,
    );
    let private = PrivateKey::from_bytes(&private).map_err(|_| PushOpenError::Key)?;
    let encapped = BASE64URL
        .decode(&sealed.enc)
        .ok()
        .and_then(|bytes| EncappedKey::from_bytes(&bytes).ok())
        .ok_or(PushOpenError::Malformed)?;
    let ciphertext = BASE64URL
        .decode(&sealed.ct)
        .map_err(|_| PushOpenError::Malformed)?;
    let plaintext = zeroize::Zeroizing::new(
        hpke::single_shot_open::<ChaCha20Poly1305, HkdfSha256, Kem>(
            &OpModeR::Base,
            &private,
            &encapped,
            PUSH_INFO,
            &ciphertext,
            &[],
        )
        .map_err(|_| PushOpenError::Unauthentic)?,
    );
    let content: PushContent =
        serde_json::from_slice(&plaintext).map_err(|_| PushOpenError::Content)?;
    if content.v != super::PUSH_CONTENT_VERSION {
        return Err(PushOpenError::Content);
    }
    Ok(content)
}

/// Seals `content` to `key` with HPKE's ephemeral key derived from `ikm`,
/// as RFC 9180's test vectors do, so the result is fixed: for the test
/// vector `docs/push.md` publishes.
#[cfg(test)]
pub(super) fn seal_push_deterministic(key: &str, content: &PushContent, ikm: &[u8]) -> SealedPush {
    let public = PublicKey::from_bytes(&BASE64URL.decode(key).unwrap()).unwrap();
    let plaintext = serde_json::to_vec(content).unwrap();
    let mut rng = test_rng::FixedRng::new(ikm);
    let (encapped, ciphertext) =
        hpke::single_shot_seal_with_rng::<ChaCha20Poly1305, HkdfSha256, Kem>(
            &OpModeS::Base,
            &public,
            PUSH_INFO,
            &plaintext,
            &[],
            &mut rng,
        )
        .unwrap();
    SealedPush::new(
        BASE64URL.encode(encapped.to_bytes()),
        BASE64URL.encode(ciphertext),
    )
}

#[cfg(test)]
mod test_rng {
    use std::convert::Infallible;

    /// Hands out `bytes`, then zeros: the one draw HPKE makes for its
    /// ephemeral key, RFC 9180's `ikmE`, fixed, so the sealed bytes are.
    pub(super) struct FixedRng {
        bytes: Vec<u8>,
        at: usize,
    }

    impl FixedRng {
        pub(super) fn new(bytes: &[u8]) -> Self {
            Self {
                bytes: bytes.to_vec(),
                at: 0,
            }
        }
    }

    impl rand_core::TryRng for FixedRng {
        type Error = Infallible;

        fn try_next_u32(&mut self) -> Result<u32, Infallible> {
            let mut bytes = [0; 4];
            self.try_fill_bytes(&mut bytes)?;
            Ok(u32::from_le_bytes(bytes))
        }

        fn try_next_u64(&mut self) -> Result<u64, Infallible> {
            let mut bytes = [0; 8];
            self.try_fill_bytes(&mut bytes)?;
            Ok(u64::from_le_bytes(bytes))
        }

        fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Infallible> {
            for byte in dst {
                *byte = self.bytes.get(self.at).copied().unwrap_or(0);
                self.at += 1;
            }
            Ok(())
        }
    }

    impl rand_core::TryCryptoRng for FixedRng {}
}
