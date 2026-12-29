pub(super) fn upgrade_builder() -> reqwest::ClientBuilder {
    // Another test may already have installed the process-wide provider.
    #[allow(deprecated, reason = "tests use the provider rho ships")]
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .http1_only()
        .redirect(reqwest::redirect::Policy::none())
}
