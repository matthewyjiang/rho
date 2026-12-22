use super::*;
use pretty_assertions::assert_eq;
use std::time::Duration;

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

/// The browser service of a daemon in `home` whose browser is `executable`.
fn service_running(home: &std::path::Path, executable: std::path::PathBuf) -> Arc<Browsers> {
    let config = BrowserConfig {
        executable: Some(executable),
        ..BrowserConfig::default()
    };
    Browsers::for_daemon(
        home,
        Box::new(move || Box::pin(std::future::ready(config.clone()))),
    )
    .unwrap()
}

// Covers: a browser start whose tool call was cancelled before the browser
// answered puts the session's browser state back, rather than leaving its
// clients at `starting` until a later call. Owner: daemon browser service
#[cfg(unix)]
#[tokio::test]
async fn a_cancelled_start_puts_the_state_back() {
    let home = tempfile::tempdir().unwrap();
    // A browser that never answers.
    let executable = home.path().join("silent-browser");
    crate::executable::write_program(&executable, "#!/bin/sh\nexec sleep 300\n");
    let browsers = service_running(home.path(), executable);
    let session = Browsers::session(Some(&browsers), &SessionId::new()).unwrap();
    let mut view = session.view();

    let starting = tokio::spawn({
        let session = session.clone();
        async move { session.context().await.map(drop) }
    });
    tokio::time::timeout(
        Duration::from_secs(10),
        view.wait_for(|view| view.state == BrowserState::Starting),
    )
    .await
    .expect("the start should be told")
    .unwrap();
    starting.abort();
    let _ = starting.await;

    // Not closed: a close would wait out the silent browser's handshake.
    // The runtime kills it as the test ends.
    assert_eq!(view.borrow().state, BrowserState::NotStarted);
}

// Covers: a call that read its tabs before its browser closed cannot list
// them after the close: only the context the session's close watcher
// follows may show tabs. Owner: daemon browser service
#[tokio::test]
async fn only_the_watched_context_shows_tabs() {
    let home = tempfile::tempdir().unwrap();
    let browsers = service_running(home.path(), home.path().join("no-browser"));
    let session = Browsers::session(Some(&browsers), &SessionId::new()).unwrap();
    let tab = |view: &mut BrowserView| view.current = Some("tab-1".into());
    let current = |session: &SessionBrowser| session.view.borrow().current.clone();

    // The close watcher let go of the closed context.
    session.show_in(&BrowserContextId::from("closed"), tab);
    let after_close = current(&session);
    *session.watched.lock().unwrap() = Some(BrowserContextId::from("live"));
    session.show_in(&BrowserContextId::from("live"), tab);

    assert_eq!(
        (after_close, current(&session)),
        (None, Some("tab-1".into()))
    );
}

// Covers: a watch of a tab the session's view lists, on a browser that is
// not running, as when it unloaded after the view listed the tab, answers
// that the tab is gone without starting a browser, which would only sit
// idle until it unloaded again. Owner: daemon browser service
#[tokio::test]
async fn a_watch_never_starts_the_browser() {
    use super::super::view::ViewTab;
    use rho_browser::cdp::TargetId;
    let home = tempfile::tempdir().unwrap();
    // Were a browser to start, it would fail fast here rather than download.
    let browsers = service_running(home.path(), home.path().join("no-browser"));
    let session = Browsers::session(Some(&browsers), &SessionId::new()).unwrap();
    session.show(|view| {
        view.tabs.push(ViewTab {
            id: "tab-1".into(),
            target: TargetId::from("gone"),
            title: String::new(),
            url: String::new(),
            loading: false,
        });
    });
    let fit = Fit {
        max_width: 800,
        max_height: 500,
    };

    let watched = session.watch("tab-1", fit).await.err();

    assert_eq!(
        (watched, session.view().borrow().state),
        (Some(WatchRefused::NoTab), BrowserState::NotStarted)
    );
}

// Covers: while a person drives a session's browser, an agent's call
// waits its turn; it goes on once the person hands back, or once the
// connection that took the browser over leaves, and not when another
// connection leaves. Otherwise the agent acts under a person's hands, or
// waits for good on a client that is gone.
// Owner: daemon browser service
#[tokio::test]
async fn the_agent_waits_while_a_person_drives() {
    use super::super::view::Driver;
    use rho_protocol::ConnectionId;
    let home = tempfile::tempdir().unwrap();
    let browsers = service_running(home.path(), home.path().join("no-browser"));
    let session = Browsers::session(Some(&browsers), &SessionId::new()).unwrap();
    let (person, other) = (ConnectionId::new(1), ConnectionId::new(2));
    let waits = |session: &SessionBrowser| {
        let session = session.clone();
        tokio::spawn(async move { session.agent_turn().await })
    };
    let turn = |agent: tokio::task::JoinHandle<()>| async {
        tokio::time::timeout(Duration::from_secs(10), agent)
            .await
            .expect("the agent's turn should come")
            .unwrap();
    };

    turn(waits(&session)).await;
    session.control(Driver::Person, person);
    let handed_back = waits(&session);
    tokio::task::yield_now().await;
    let waiting = !handed_back.is_finished();
    session.control(Driver::Agent, person);
    turn(handed_back).await;
    session.control(Driver::Person, person);
    let left = waits(&session);
    session.connection_left(other);
    tokio::task::yield_now().await;
    let after_other_left = !left.is_finished();
    session.connection_left(person);
    turn(left).await;

    assert_eq!(
        (waiting, after_other_left, session.driver()),
        (true, true, Driver::Agent)
    );
}

/// The hold a person who drives has on the browser. It runs a bash fake
/// ([`fake_browser`](super::super::fake_browser)) over the real CDP pipe.
#[cfg(unix)]
#[path = "service_hold_tests.rs"]
mod hold;
