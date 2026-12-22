use std::sync::{Arc, LazyLock};

use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::CryptoProvider,
    pki_types::{CertificateDer, ServerName, UnixTime},
    DigitallySignedStruct, SignatureScheme,
};
use rustls_platform_verifier::Verifier;

/// Install *ring* as the process rustls crypto provider if none is set.
///
/// reqwest's `rustls-no-provider` feature panics when building a client unless
/// a provider is already installed. Codex WebSockets already compile rustls
/// with ring; installing it here keeps a single provider in the binary.
///
/// Rho installs this at process start and through the crate-private
/// `reqwest_client` / `reqwest_client_builder` helpers. Embedders that
/// construct their own `reqwest::Client` must call this first. Direct
/// `reqwest::Client::new`, `Client::builder`, `Client::default`,
/// `ClientBuilder::new`, and `reqwest::get` in this crate and `rho` are
/// forbidden outside those helpers (`scripts/architecture.json`).
///
/// rustls deprecated its ring provider because ring has no post-quantum key
/// exchange. It still ships in 0.23, and the only other built-in provider is
/// aws-lc-rs, which would put a second crypto library in the binary. Outside
/// `rho-browser`'s tests, only this function names the deprecated call.
#[allow(
    deprecated,
    reason = "ring stays the provider until rho moves to aws-lc-rs"
)]
pub fn ensure_rustls_ring_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// A client with the default configuration. Building it never fails; see
/// [`reqwest_client_builder`].
pub(crate) fn reqwest_client() -> reqwest::Client {
    reqwest_client_builder()
        .build()
        .expect("the default HTTP client configuration is valid")
}

/// A client builder that also builds on a machine without CA certificates,
/// where reqwest's own fails. There, a client still speaks plain HTTP, and
/// each HTTPS connection fails with [`NO_CA_CERTIFICATES`].
pub(crate) fn reqwest_client_builder() -> reqwest::ClientBuilder {
    ensure_rustls_ring_provider();
    let builder = reqwest::Client::builder();
    if *HAS_CA_CERTIFICATES {
        return builder;
    }
    builder.tls_backend_preconfigured(
        rustls::ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoCaCertificates))
            .with_no_client_auth(),
    )
}

/// Whether the platform verifier reqwest uses finds CA certificates. Loading
/// them takes milliseconds, so one look serves the process.
static HAS_CA_CERTIFICATES: LazyLock<bool> = LazyLock::new(|| {
    CryptoProvider::get_default()
        .is_some_and(|provider| Verifier::new(Arc::clone(provider)).is_ok())
});

const NO_CA_CERTIFICATES: &str = "this machine has no CA certificates, so HTTPS can't be used; \
     install its `ca-certificates` package, or set SSL_CERT_FILE to a certificate bundle, \
     and restart rho";

/// Trusts no server: every certificate fails with [`NO_CA_CERTIFICATES`].
#[derive(Debug)]
struct NoCaCertificates;

impl NoCaCertificates {
    fn refuse<T>() -> Result<T, rustls::Error> {
        Err(rustls::Error::General(NO_CA_CERTIFICATES.into()))
    }
}

impl ServerCertVerifier for NoCaCertificates {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Self::refuse()
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Self::refuse()
    }

    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Self::refuse()
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        CryptoProvider::get_default()
            .map(|provider| {
                provider
                    .signature_verification_algorithms
                    .supported_schemes()
            })
            .unwrap_or_default()
    }
}
