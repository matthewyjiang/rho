//! Replaying a session by saved entry through a real daemon, across the
//! restarts that lose a client's seq cursor: an attach resumes after the
//! last entry its stream stamped, an observe of the unloaded session takes
//! only the newest entries that fit its window, and `rho/session/history`
//! pages back through the rest from the file.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionAttachQueried, SessionHistory, SessionObserveQueried},
    Cursor, DaemonNotification, EntryId, Notifications, ReplayWindow, SessionAttachAnswer,
    SessionAttachParams, SessionAttachQuery, SessionEvent, SessionHistoryParams, SessionId,
    SessionObserveParams, SessionObserveQuery,
};

use super::sessions::{settled_job, Sandbox, DEADLINE};

/// The fixture that answers every prompt with the same reply.
const MODE: &str = "fixed";

/// An event as a client keeps it, with the saved entry it carries.
type Kept = (SessionEvent, Option<EntryId>);

/// The `count` events a replay sends.
async fn replayed(notifications: &mut Notifications, count: u64) -> Vec<Kept> {
    let mut events = Vec::new();
    while (events.len() as u64) < count {
        let notification = tokio::time::timeout(DEADLINE, notifications.recv())
            .await
            .expect("the daemon sends the replay")
            .expect("the connection stays open");
        if let DaemonNotification::SessionEventEnvelope(envelope) = notification {
            events.push((envelope.params.event, envelope.after_entry));
        }
    }
    events
}

/// The saved conversation's events among `events`, without the state a
/// reset adds around them, which may differ from one load to the next.
fn conversation(events: &[Kept]) -> Vec<Kept> {
    events
        .iter()
        .filter(|(event, _)| {
            !matches!(
                event,
                SessionEvent::Agent { .. }
                    | SessionEvent::StartedSessionDefaults(_)
                    | SessionEvent::Engine { .. }
                    | SessionEvent::Usage { .. }
                    | SessionEvent::TokenUsage(_)
                    | SessionEvent::Activity { .. }
                    | SessionEvent::Browser { .. }
            )
        })
        .cloned()
        .collect()
}

/// Attaches to `session` with `query`'s cursors; the answer and the replay.
async fn attach(sandbox: &Sandbox, query: SessionAttachQuery) -> (SessionAttachAnswer, Vec<Kept>) {
    let (client, notifications) = sandbox.connect_following().await;
    let mut notifications = notifications.with_session_event_envelopes();
    let answer = client
        .request::<SessionAttachQueried>(&query)
        .await
        .unwrap();
    let events = replayed(&mut notifications, answer.response.replay_events).await;
    (answer, events)
}

impl Sandbox {
    fn attach_query(&self, session: &SessionId, after: Option<Cursor>) -> SessionAttachQuery {
        SessionAttachQuery::new(SessionAttachParams {
            session: session.clone(),
            after,
            environment: self.client_environment(),
            setup: Default::default(),
        })
    }

    /// Stops the daemon and starts another, which has loaded nothing.
    async fn restart_daemon(&self) {
        let stop = self.rho(MODE).args(["daemon", "stop"]).status().unwrap();
        assert!(stop.success(), "log:\n{}", self.isolated.daemon_log());
        self.start_daemon(MODE).await;
    }
}

// Covers: after a daemon restart, which loses every seq cursor, an attach
// that sends the last entry its stream stamped replays only the
// conversation after it, as a reset would from there; an observe of the
// unloaded session with a window replays the newest entry and names the
// one before it, and history pages back from the file to the start, so the
// pages and the window make the whole conversation, stamps and all. A
// client on a thin link would otherwise replay the whole session.
// Owner: daemon session replay by entry (`sessions/feed_replay.rs`,
// `sessions/history.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restarted_daemon_resumes_windows_and_pages_by_entry() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon(MODE).await;
    let session = sandbox.new_session(&client).await;
    for text in ["first", "second", "third"] {
        sandbox.prompt_text(&client, &session, text).await.unwrap();
        settled_job(&sandbox, &client, &session).await;
    }
    drop(client);
    sandbox.restart_daemon().await;
    let (whole, reference) = attach(&sandbox, sandbox.attach_query(&session, None)).await;
    let reference = conversation(&reference);
    // The entry the second prompt's message comes after.
    let second = reference
        .iter()
        .position(|(event, _)| {
            matches!(event, SessionEvent::UserMessage { content, .. }
                if format!("{content:?}").contains("second"))
        })
        .expect("the replay shows the second prompt");
    let entry = reference[second]
        .1
        .clone()
        .expect("the second prompt's message is stamped");
    let stale = Cursor {
        stream: whole.response.stream,
        seq: rho_protocol::Seq(1),
    };

    sandbox.restart_daemon().await;
    let (resumed, tail) = attach(
        &sandbox,
        sandbox
            .attach_query(&session, Some(stale))
            .with_after_entry(entry.clone()),
    )
    .await;

    sandbox.restart_daemon().await;
    let (client, notifications) = sandbox.connect_following().await;
    let mut notifications = notifications.with_session_event_envelopes();
    let query = SessionObserveQuery::new(SessionObserveParams {
        session: session.clone(),
        after: None,
    })
    .with_window(ReplayWindow::new(1));
    let windowed = client
        .request::<SessionObserveQueried>(&query)
        .await
        .unwrap();
    let window = replayed(&mut notifications, windowed.response.replay_events).await;
    let mut pages = vec![conversation(&window)];
    let mut through = windowed.earlier.clone();
    // A page holds at least one entry, so the pages end within this many.
    for _ in 0..reference.len() {
        let Some(entry) = through else {
            break;
        };
        let page = client
            .request::<SessionHistory>(&SessionHistoryParams::new(session.clone(), entry, 1))
            .await
            .unwrap();
        pages.push(
            page.events
                .into_iter()
                .map(|event| (event.event, event.after_entry))
                .collect(),
        );
        through = page.earlier;
    }
    assert_eq!(through, None, "paging reaches the start");
    pages.reverse();

    assert_eq!(
        (
            resumed.resumed_after,
            conversation(&tail),
            windowed.earlier.is_some(),
            pages.concat(),
        ),
        (Some(entry), reference[second..].to_vec(), true, reference,),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
