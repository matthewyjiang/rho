pub(super) fn upgrade_builder() -> reqwest::ClientBuilder {
    // Another test may already have installed the process-wide provider.
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .http1_only()
        .redirect(reqwest::redirect::Policy::none())
}
