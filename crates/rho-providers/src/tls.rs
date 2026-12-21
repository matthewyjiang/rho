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

pub(crate) fn reqwest_client() -> reqwest::Client {
    ensure_rustls_ring_provider();
    reqwest::Client::new()
}

pub(crate) fn reqwest_client_builder() -> reqwest::ClientBuilder {
    ensure_rustls_ring_provider();
    reqwest::Client::builder()
}
