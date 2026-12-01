//! Drives a real chrome-headless-shell. Set `RHO_BROWSER_EXECUTABLE` to one
//! and run with `cargo test -p rho-browser --test live_browser -- --ignored`.

use pretty_assertions::assert_eq;
use rho_browser::cdp::page::{self, LoadEventFired};
use rho_browser::cdp::target;
use rho_browser::{Browser, LaunchOptions};
use std::time::Duration;

const NEEDS_BROWSER: &str = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE";

async fn launch(profile: &tempfile::TempDir) -> Browser {
    let executable = std::env::var_os("RHO_BROWSER_EXECUTABLE").expect(NEEDS_BROWSER);
    Browser::launch(&LaunchOptions::new(executable, profile.path()))
        .await
        .expect("the browser should start")
}

async fn within<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(30), future)
        .await
        .expect("the browser should answer")
}

// Covers: the pipe transport carries a whole page round trip with a real
// browser, in an isolated context, and a graceful close exits cleanly.
// Owner: launch and connection, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn drives_a_page_over_the_pipe() {
    let profile = tempfile::tempdir().unwrap();
    let browser = launch(&profile).await;
    let connection = browser.connection();
    assert!(browser.version().product.starts_with("HeadlessChrome/"));

    let context = within(connection.call(&target::CreateBrowserContext {}))
        .await
        .unwrap();
    let tab = within(connection.call(&target::CreateTarget {
        url: "about:blank".to_owned(),
        browser_context_id: Some(context.browser_context_id.clone()),
    }))
    .await
    .unwrap();
    let page = within(connection.attach(&tab.target_id)).await.unwrap();
    within(page.call(&page::Enable {})).await.unwrap();
    let mut events = page.events();
    let navigated = within(page.call(&page::Navigate {
        url: "data:text/html,<h1>rho</h1>".to_owned(),
    }))
    .await
    .unwrap();
    assert_eq!(navigated.error_text, None);
    assert!(navigated.loader_id.is_some(), "a new document has a loader");
    within(async {
        loop {
            let event = events.recv().await.expect("the page should load");
            if let Some(loaded) = event.parse::<LoadEventFired>() {
                loaded.expect("the load event should decode");
                break;
            }
        }
    })
    .await;
    let shot = within(page.call(&page::CaptureScreenshot::default()))
        .await
        .unwrap();
    // A PNG's base64 starts with its signature, `\x89PNG\r\n\x1a\n`.
    assert!(shot.data.starts_with("iVBORw0KGgo"));

    within(connection.call(&target::DisposeBrowserContext {
        browser_context_id: context.browser_context_id,
    }))
    .await
    .unwrap();
    let status = within(browser.close()).await.expect("the exit status");
    assert!(status.success(), "{status:?}");
}
