use std::sync::{Arc, OnceLock};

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

/// A client with the default configuration, from [`reqwest_client_builder`].
pub(crate) fn reqwest_client() -> reqwest::Client {
    reqwest_client_builder()
        .build()
        .expect("the default HTTP client configuration is valid")
}

#[cfg(test)]
pub(crate) static TEST_PROXY: OnceLock<(reqwest::Proxy, reqwest::Certificate)> = OnceLock::new();

/// `crates/rho/src/tls.rs` keeps a copy of what follows; change both.
///
/// A client builder that also builds on a machine without CA certificates,
/// where reqwest's own fails. There, a client still speaks plain HTTP, and
/// each HTTPS connection fails with [`NO_CA_CERTIFICATES`].
pub(crate) fn reqwest_client_builder() -> reqwest::ClientBuilder {
    ensure_rustls_ring_provider();
    let builder = reqwest::Client::builder();
    #[cfg(test)]
    if let Some((proxy, cert)) = TEST_PROXY.get() {
        return builder
            .no_proxy()
            .proxy(proxy.clone())
            .tls_certs_only([cert.clone()]);
    }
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

/// Whether `cause`, the text of a failed connection's root error, is
/// [`NoCaCertificates`] refusing it.
pub(crate) fn names_no_ca_certificates(cause: &str) -> bool {
    cause.contains(NO_CA_CERTIFICATES)
}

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
