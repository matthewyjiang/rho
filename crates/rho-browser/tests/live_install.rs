//! Downloads the pinned chrome-headless-shell (about 130 MB) and starts it.
//! Run with `cargo test -p rho-browser --test live_install -- --ignored`.

use rho_browser::install::{Install, Platform, VERSION};
use rho_browser::{diagnose, Browser, LaunchOptions, Sandbox};

// Covers: the pin matches what Chrome for Testing serves for this platform,
// and the build it unpacks starts.
// Owner: install, end to end
#[tokio::test]
#[ignore = "downloads about 130 MB from Chrome for Testing"]
async fn installs_and_starts_the_pinned_build() {
    #[allow(deprecated, reason = "tests use the provider rho ships")]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let platform = Platform::current().expect("a platform with a pinned build");
    let root = tempfile::tempdir().unwrap();
    let install = Install::new(root.path());
    let client = reqwest::Client::new();

    let executable = install.ensure(platform, &client, |_| {}).await.unwrap();
    assert_eq!(install.installed(platform), Some(executable.clone()));

    let profile = tempfile::tempdir().unwrap();
    let browser = match Browser::launch(&LaunchOptions::new(&executable, profile.path())).await {
        Ok(browser) => browser,
        Err(error) => panic!(
            "{error}; {:?}",
            diagnose::diagnose(&executable, Sandbox::Enabled).await
        ),
    };
    assert_eq!(
        browser.version().product,
        format!("HeadlessChrome/{VERSION}")
    );
    browser.close().await;
}
