//! How this crate builds HTTP clients. The same helpers as
//! `rho_providers::tls`: they stay crate-private in both crates rather than
//! growing the published providers surface, so keep the two in step.

use std::sync::{Arc, OnceLock};

use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::CryptoProvider,
    pki_types::{CertificateDer, ServerName, UnixTime},
    DigitallySignedStruct, SignatureScheme,
};
use rustls_platform_verifier::Verifier;

/// A client with the default configuration, from [`reqwest_client_builder`].
#[cfg(any(test, feature = "test-support"))]
pub fn reqwest_client() -> reqwest::Client {
    reqwest_client_builder()
        .build()
        .expect("the default HTTP client configuration is valid")
}

/// A client builder that also builds on a machine without CA certificates,
/// where reqwest's own fails. There, a client still speaks plain HTTP, and
/// each HTTPS connection fails with [`NO_CA_CERTIFICATES`].
pub fn reqwest_client_builder() -> reqwest::ClientBuilder {
    rho_providers::ensure_rustls_ring_provider();
    let builder = reqwest::Client::builder();
    let provider = CryptoProvider::get_default().expect("ring was installed above");
    if has_ca_certificates(provider) {
        return builder;
    }
    let refuses_https = rustls::ClientConfig::builder_with_provider(Arc::clone(provider))
        .with_safe_default_protocol_versions()
        .expect("ring supports rustls's default TLS versions")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(NoCaCertificates(Arc::clone(provider))))
        .with_no_client_auth();
    builder.tls_backend_preconfigured(refuses_https)
}

/// Whether the platform verifier reqwest uses finds CA certificates. Finding
/// them is remembered, as loading them takes milliseconds. Missing ones are
/// looked for again, so installing them reaches the next session's clients.
fn has_ca_certificates(provider: &Arc<CryptoProvider>) -> bool {
    static FOUND: OnceLock<()> = OnceLock::new();
    if FOUND.get().is_none() && Verifier::new(Arc::clone(provider)).is_ok() {
        let _ = FOUND.set(());
    }
    FOUND.get().is_some()
}

const NO_CA_CERTIFICATES: &str = "this machine has no CA certificates, so HTTPS can't be used; \
     install its `ca-certificates` package and open a new session";

/// Trusts no server: every certificate fails with [`NO_CA_CERTIFICATES`].
#[derive(Debug)]
struct NoCaCertificates(Arc<CryptoProvider>);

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
        self.0.signature_verification_algorithms.supported_schemes()
    }
}
