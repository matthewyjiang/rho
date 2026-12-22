//! How this crate builds HTTP clients. The same helpers as
//! `rho_providers::tls`: they stay crate-private in both crates rather than
//! growing the published providers surface, so keep the two in step.

use std::sync::{Arc, LazyLock};

use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::CryptoProvider,
    pki_types::{CertificateDer, ServerName, UnixTime},
    DigitallySignedStruct, SignatureScheme,
};
use rustls_platform_verifier::Verifier;

/// A client with the default configuration. Building it never fails; see
/// [`reqwest_client_builder`].
#[cfg(test)]
pub(crate) fn reqwest_client() -> reqwest::Client {
    reqwest_client_builder()
        .build()
        .expect("the default HTTP client configuration is valid")
}

/// A client builder that also builds on a machine without CA certificates,
/// where reqwest's own fails. There, a client still speaks plain HTTP, and
/// each HTTPS connection fails with [`NO_CA_CERTIFICATES`].
pub(crate) fn reqwest_client_builder() -> reqwest::ClientBuilder {
    rho_providers::ensure_rustls_ring_provider();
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
