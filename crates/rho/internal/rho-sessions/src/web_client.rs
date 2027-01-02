//! What rho's clients that may ask only the hosts their caller checked
//! share: `tools::web`'s fetches, the daemon's `rho/forge/fetch` and its
//! Discord bot. Each follows no redirect on its own, so a 3xx can't carry a
//! request to another host, and all check certificates by one TLS
//! configuration ([`TLS_CONFIG`]).

use std::sync::{Arc, LazyLock};

use rustls::crypto::CryptoProvider;
use rustls_platform_verifier::BuilderVerifierExt;

/// One rustls client config for the process.
///
/// Building it loads the system trust store, which costs a few milliseconds,
/// and a content fetch needs its own client to pin the connection. Sharing the
/// config keeps that client build in the microseconds. `None` leaves the TLS
/// configuration of [`rho_providers::reqwest_client_builder`], which refuses HTTPS on
/// a machine without CA certificates.
static TLS_CONFIG: LazyLock<Option<rustls::ClientConfig>> = LazyLock::new(rustls_client_config);

fn rustls_client_config() -> Option<rustls::ClientConfig> {
    rho_providers::ensure_rustls_ring_provider();
    let provider = Arc::clone(CryptoProvider::get_default()?);
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .ok()?
        .with_platform_verifier()
        .ok()?
        .with_no_client_auth();
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Some(config)
}

/// A client builder that follows no redirect, with [`TLS_CONFIG`]: each
/// caller checks a redirect's URL itself, and sets its own timeouts and
/// proxies.
pub fn no_redirect_builder() -> reqwest::ClientBuilder {
    with_tls(TLS_CONFIG.clone())
}

/// [`no_redirect_builder`] for a connection that is upgraded to a WebSocket,
/// which only HTTP/1.1 can be.
pub fn upgrade_builder() -> reqwest::ClientBuilder {
    let mut tls = TLS_CONFIG.clone();
    if let Some(tls) = &mut tls {
        tls.alpn_protocols = vec![b"http/1.1".to_vec()];
    }
    with_tls(tls).http1_only()
}

fn with_tls(tls: Option<rustls::ClientConfig>) -> reqwest::ClientBuilder {
    let builder =
        rho_providers::reqwest_client_builder().redirect(reqwest::redirect::Policy::none());
    match tls {
        Some(tls) => builder.tls_backend_preconfigured(tls),
        None => builder,
    }
}
