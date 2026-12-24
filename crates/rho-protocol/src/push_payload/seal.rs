//! Sealing a push's content to a device's push key, and opening it with
//! the device's private key: the `push-seal` feature.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD as BASE64URL, Engine as _};
use getrandom::SysRng;
use hpke::{
    aead::ChaCha20Poly1305,
    kdf::HkdfSha256,
    kem::X25519HkdfSha256,
    rand_core::{CryptoRng, UnwrapErr},
    Deserializable, OpModeR, OpModeS, Serializable,
};

use super::{
    PushContent, SealedPush, SurfacePushContent, PUSH_CONTENT_VERSION, PUSH_INFO,
    SURFACE_PUSH_CONTENT_VERSION,
};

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
    /// It opened, but is not the content asked for in a version this crate
    /// reads.
    #[error("the sealed push holds no content this version reads")]
    Content,
}

/// Seals `content` to `key`, a device's push key as it registered it: the
/// unpadded base64url of its X25519 public key.
pub fn seal_push(key: &str, content: &PushContent) -> Result<SealedPush, PushSealError> {
    seal_with_rng(key, content, &mut UnwrapErr(SysRng))
}

/// [`seal_push`] of what waits on a session's surfaces.
pub fn seal_surface_push(
    key: &str,
    content: &SurfacePushContent,
) -> Result<SealedPush, PushSealError> {
    seal_with_rng(key, content, &mut UnwrapErr(SysRng))
}

/// [`seal_push`] with HPKE's ephemeral key drawn from `rng`: the system's in
/// [`seal_push`], a fixed one for the test vector `docs/push.md` publishes,
/// so the vector checks the sealing every notification goes through.
pub(super) fn seal_with_rng(
    key: &str,
    content: &impl serde::Serialize,
    rng: &mut impl CryptoRng,
) -> Result<SealedPush, PushSealError> {
    let public = BASE64URL
        .decode(key)
        .ok()
        .and_then(|bytes| PublicKey::from_bytes(&bytes).ok())
        .ok_or(PushSealError::Key)?;
    let plaintext = serde_json::to_vec(content).expect("push content encodes");
    let (encapped, ciphertext) =
        hpke::single_shot_seal_with_rng::<ChaCha20Poly1305, HkdfSha256, Kem>(
            &OpModeS::Base,
            &public,
            PUSH_INFO,
            &plaintext,
            &[],
            rng,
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
    open(private_key, sealed, PUSH_CONTENT_VERSION)
}

/// [`open_push`] of what waits on a session's surfaces.
pub fn open_surface_push(
    private_key: &str,
    sealed: &SealedPush,
) -> Result<SurfacePushContent, PushOpenError> {
    open(private_key, sealed, SURFACE_PUSH_CONTENT_VERSION)
}

/// The content `sealed` holds, if it is of `version`.
fn open<C: serde::de::DeserializeOwned>(
    private_key: &str,
    sealed: &SealedPush,
    version: u32,
) -> Result<C, PushOpenError> {
    /// Every content's first field, which says what the rest is.
    #[derive(serde::Deserialize)]
    struct Versioned {
        v: u32,
    }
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
    let read: Versioned = serde_json::from_slice(&plaintext).map_err(|_| PushOpenError::Content)?;
    if read.v != version {
        return Err(PushOpenError::Content);
    }
    serde_json::from_slice(&plaintext).map_err(|_| PushOpenError::Content)
}
