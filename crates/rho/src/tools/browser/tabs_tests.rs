use super::*;
use pretty_assertions::assert_eq;

fn target(id: &str, kind: &str, context: Option<&str>) -> TargetInfo {
    TargetInfo {
        target_id: TargetId::from(id),
        kind: kind.to_owned(),
        title: String::new(),
        url: String::new(),
        browser_context_id: context.map(BrowserContextId::from),
    }
}

// Covers: a look for tabs pages opened finds only pages in the session's
// own context it does not track yet: not its own tabs, nor ones it is
// closing, nor another session's pages, nor frames or workers.
// Owner: session tabs
#[test]
fn only_untracked_pages_in_the_sessions_context_are_opened_tabs() {
    let listed = [
        target("own", "page", Some("mine")),
        target("closing", "page", Some("mine")),
        target("other-session", "page", Some("theirs")),
        target("default-context", "page", None),
        target("frame", "iframe", Some("mine")),
        target("worker", "service_worker", Some("mine")),
        target("popup", "page", Some("mine")),
    ];
    let tracked = [&TargetId::from("own"), &TargetId::from("closing")];
    let context = BrowserContextId::from("mine");

    let opened: Vec<_> = opened_pages(&listed, &context, &tracked)
        .map(|target| target.target_id.clone())
        .collect();

    assert_eq!(opened, [TargetId::from("popup")]);
}

// Covers: an agent call queued behind another for the session's tabs when a
// person takes over leaves the tabs to the person, and goes on once they
// hand back, told that they drove. Otherwise it acts under the person's
// hands, on refs they invalidated.
// Owner: session tabs
#[cfg(unix)]
#[tokio::test]
async fn a_queued_agent_call_waits_out_a_person_who_took_over() {
    use crate::browser::config::BrowserConfig;
    use crate::browser::fake_browser::{install, OnClose};
    use crate::browser::view::Driver;
    use crate::browser::Browsers;
    use futures_util::poll;
    use rho_protocol::ConnectionId;
    /// Bounds a hang; never the way the test syncs.
    const TRIPWIRE: Duration = Duration::from_secs(10);
    let home = tempfile::tempdir().unwrap();
    let config = BrowserConfig {
        executable: Some(install(home.path(), OnClose::Exit)),
        ..BrowserConfig::default()
    };
    let browsers = Browsers::for_tests(home.path(), config);
    let browser = Browsers::session(Some(&browsers), &rho_sdk::SessionId::new()).unwrap();
    let session = SessionTabs::new(browser.clone());
    let person = ConnectionId::new(1);

    let running = session.hold().await.unwrap();
    let mut queued = Box::pin(session.hold());
    // The agent drives, so the only thing this call can wait for is the
    // tabs, and tokio's lock queues it as it is polled.
    let behind_the_call = poll!(&mut queued).is_pending();
    browser.control(Driver::Person, person);
    drop(running);
    // The lock is the queued call's now. It lets go of it, for the person's
    // own action to take.
    let behind_the_person = poll!(&mut queued).is_pending();
    let persons_action = tokio::time::timeout(TRIPWIRE, session.hold_now())
        .await
        .is_ok_and(|held| held.is_ok());
    let still_waiting = poll!(&mut queued).is_pending();
    browser.control(Driver::Agent, person);
    let told = tokio::time::timeout(TRIPWIRE, queued)
        .await
        .expect("the call should go on once the person hands back")
        .unwrap()
        .person_drove;

    assert_eq!(
        (
            behind_the_call,
            behind_the_person,
            persons_action,
            still_waiting,
            told
        ),
        (true, true, true, true, true)
    );
    browsers.close().await;
}
