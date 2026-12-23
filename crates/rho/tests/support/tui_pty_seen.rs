//! The TUI tells the daemon when the person saw the session
//! (`rho/session/seen`), as another client of the daemon reads it.

use std::path::PathBuf;

use rho_protocol::{
    methods::JobListQueried, Client, ClientHello, ClientInfo, DaemonNotification, FinishedJobs,
    JobListQuery, JobListResponse, Notifications, SessionSeen,
};
use rho_tui_pty::{IsolatedHome, PtyHarness, PtySize, RhoLaunchPlan, WaitTimeout};

const WAIT: WaitTimeout = WaitTimeout::secs(20, "the turn's reply");
const FOCUS_LOST: &[u8] = b"\x1b[O";
const FOCUS_GAINED: &[u8] = b"\x1b[I";

/// Another client of the sandbox's daemon, following its jobs.
struct OtherClient {
    /// Kept open: dropping it ends the follow.
    _client: Client,
    notifications: Notifications,
    jobs: JobListResponse,
}

impl OtherClient {
    async fn connect(home: &IsolatedHome) -> Self {
        let socket = home.daemon_socket().expect("the TUI started a daemon");
        let stream = tokio::net::UnixStream::connect(socket).await.unwrap();
        let hello = ClientHello::frontend(ClientInfo {
            name: "tui-seen-test".into(),
            version: "0".into(),
        });
        let (client, notifications, _) = Client::handshake(stream, hello).await.unwrap();
        let jobs = client
            .request::<JobListQueried>(&JobListQuery::following(FinishedJobs::Include))
            .await
            .unwrap();
        Self {
            _client: client,
            notifications,
            jobs,
        }
    }

    /// The seen state of the one session, once `holds` is true of it.
    async fn seen_once(&mut self, what: &str, holds: impl Fn(SessionSeen) -> bool) -> SessionSeen {
        let wait = async {
            loop {
                if let Some(job) = self.jobs.jobs.iter().find(|job| job.session.is_some()) {
                    if holds(job.seen) {
                        return job.seen;
                    }
                }
                let next = self.notifications.recv().await;
                if let DaemonNotification::JobChanged(changed) =
                    next.expect("the connection stays open")
                {
                    self.jobs.apply(changed);
                }
            }
        };
        tokio::time::timeout(WAIT.duration, wait)
            .await
            .unwrap_or_else(|_| panic!("the daemon never said the session was {what}"))
    }
}

fn seen(seen: SessionSeen) -> bool {
    seen.seen_at_ms.is_some()
}

/// Whether a turn after `last` ended: the followed jobs still say how the
/// turn before ended until the daemon's change arrives.
fn ended_after(last: SessionSeen) -> impl Fn(SessionSeen) -> bool {
    move |seen| seen.turn_ended_at_ms.is_some() && seen.turn_ended_at_ms != last.turn_ended_at_ms
}

// Covers: the TUI says the session was seen when its turn ends in a focused
// terminal, when the focus returns after a turn ended without it, and when a
// session left unseen opens again. Without this, other clients list what the
// person already read as unread.
// Owner: interactive TUI event loop, as a daemon client. That an unfocused
// terminal has not seen it is the notifier's unit test: a wrong call would
// come after any point this test could check.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_session_is_seen_when_the_person_looks_at_it() {
    let home = IsolatedHome::new().unwrap();
    let size = PtySize {
        rows: 28,
        cols: 100,
    };
    let plan = RhoLaunchPlan::matrix(PathBuf::from(env!("CARGO_BIN_EXE_rho")), &home, size);
    let mut tui = PtyHarness::spawn_named(&plan, "session_seen").unwrap();
    tui.wait_for_text("gpt-5.5", WAIT).unwrap();
    tui.submit_text("one").unwrap();
    tui.wait_for_text("fixture response: one", WAIT).unwrap();
    let mut other = OtherClient::connect(&home).await;
    let one = other.seen_once("seen in a focused terminal", seen).await;

    tui.inject_bytes(FOCUS_LOST).unwrap();
    tui.submit_text("two").unwrap();
    tui.wait_for_text("fixture response: two", WAIT).unwrap();
    // The turn's receipt shows once the TUI took its end.
    wait_for_receipts(&mut tui, 2);
    let two = other.seen_once("at rest again", ended_after(one)).await;
    tui.inject_bytes(FOCUS_GAINED).unwrap();
    other.seen_once("seen once the focus returned", seen).await;

    tui.inject_bytes(FOCUS_LOST).unwrap();
    tui.submit_text("three").unwrap();
    tui.wait_for_text("fixture response: three", WAIT).unwrap();
    wait_for_receipts(&mut tui, 3);
    assert_eq!(tui.quit_with_exit_command().unwrap(), 0);
    other.seen_once("at rest again", ended_after(two)).await;
    let mut tui =
        PtyHarness::spawn_named(&plan.with_arg("--continue"), "session_seen_reopened").unwrap();
    tui.wait_for_text("fixture response: three", WAIT).unwrap();
    other.seen_once("seen once opened again", seen).await;
    assert_eq!(tui.quit_with_exit_command().unwrap(), 0);
}

fn wait_for_receipts(tui: &mut PtyHarness, turns: usize) {
    tui.wait_for_screen("each turn's receipt", WAIT, |screen| {
        screen.contents().matches("Worked for").count() >= turns
    })
    .unwrap();
}
