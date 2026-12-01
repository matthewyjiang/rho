use super::*;
use pretty_assertions::assert_eq;

// Covers: once the daemon closes the browser, a browser call still running,
// as when the drain timed out, gets an error instead of starting a browser
// nothing would close.
// Owner: daemon browser service
#[tokio::test]
async fn no_browser_starts_after_close() {
    let home = tempfile::tempdir().unwrap();
    // Were a browser to start, it would fail fast here rather than download.
    let config = BrowserConfig {
        executable: Some(home.path().join("no-browser")),
        ..BrowserConfig::default()
    };
    let browsers = Browsers::for_daemon(
        home.path(),
        Box::new(move || Box::pin(std::future::ready(config.clone()))),
    )
    .unwrap();
    let session = Browsers::session(Some(&browsers), &SessionId::new()).unwrap();

    browsers.close().await;
    let started = session.context().await.map(drop);

    assert_eq!(started, Err("the daemon is stopping".to_owned()));
}
