//! What a connection still waits for once the daemon's shutdown closes it.
//! Time is paused: it moves only once nothing else can.

use super::*;
use pretty_assertions::assert_eq;
use tokio::{
    sync::watch,
    time::{sleep, Instant},
};

use crate::SlowClose;

/// Takes `read` for each list and `change` for a prune, and says when
/// each call began and when the client left.
struct SlowService {
    read: Duration,
    change: Duration,
    calls: watch::Sender<usize>,
    left: watch::Sender<bool>,
    slow: Mutex<Vec<SlowClose>>,
}

impl SlowService {
    fn new(read: Duration, change: Duration) -> Arc<Self> {
        Arc::new(Self {
            read,
            change,
            calls: watch::Sender::new(0),
            left: watch::Sender::new(false),
            slow: Mutex::new(Vec::new()),
        })
    }

    async fn take(&self, time: Duration) {
        self.calls.send_modify(|calls| *calls += 1);
        // timing-ok: the clock is paused.
        sleep(time).await;
    }

    /// Until `count` calls began.
    async fn began(&self, count: usize) {
        let mut calls = self.calls.subscribe();
        calls.wait_for(|calls| *calls == count).await.unwrap();
    }

    /// Until the connection stopped reading because its client left.
    async fn client_left(&self) {
        let mut left = self.left.subscribe();
        left.wait_for(|left| *left).await.unwrap();
    }
}

impl Service for SlowService {
    nobody_uses_it!();

    fn identity(&self) -> crate::DaemonIdentity {
        crate::DaemonIdentity::of_tests()
    }

    async fn status(&self) -> DaemonStatus {
        test_status()
    }

    async fn stop(&self) {}

    fn left(&self, _: crate::ConnectionId) {
        self.left.send_replace(true);
    }

    hosts_no_sessions!();

    async fn list_sessions(&self, _: SessionListParams) -> Result<SessionListResponse, RpcError> {
        self.take(self.read).await;
        Ok(SessionListResponse {
            sessions: Vec::new(),
            next_cursor: None,
        })
    }

    async fn list_sessions_detailed(
        &self,
        _: SessionListParams,
    ) -> Result<SessionListDetailedResponse, RpcError> {
        self.take(self.read).await;
        Ok(SessionListDetailedResponse::new(Vec::new(), None))
    }

    async fn prune_worktrees(
        &self,
        _: WorktreePruneParams,
    ) -> Result<WorktreePruneResponse, RpcError> {
        self.take(self.change).await;
        Ok(WorktreePruneResponse {
            worktrees: Vec::new(),
        })
    }

    fn host(&self) -> &impl HostService {
        self
    }
}

impl crate::WorktreeService for SlowService {
    async fn list(&self, _: WorktreeListParams) -> Result<WorktreeListResponse, RpcError> {
        self.take(self.read).await;
        Ok(WorktreeListResponse::new(Vec::new()))
    }
}

impl SettingsService for SlowService {}

impl HostService for SlowService {
    fn closing_slowly(&self, slow: SlowClose) {
        self.slow.lock().unwrap().push(slow);
    }

    fn worktrees(&self) -> &impl crate::WorktreeService {
        self
    }
}

fn stopping(id: i64) -> Seen {
    Seen::Response((
        Some(RequestId::Number(id)),
        Err(Some(ErrorCode::DaemonStopping)),
    ))
}

const STUCK: Duration = Duration::from_secs(24 * 60 * 60);

// Covers: at the daemon's shutdown, a request that only reads has a second
// to answer, then is answered `DaemonStopping`, so a stuck one does not hold
// the close; one that changes something is waited for however long it takes,
// and answered; and the service hears the methods of both. A client that left
// before the shutdown holds the close no longer than one that waits.
// Owner: protocol server shutdown.
#[tokio::test(start_paused = true)]
async fn a_closing_connection_gives_up_on_slow_reads_and_never_on_a_change() {
    let ms = Duration::from_millis;
    let list = || request_line(2, SESSION_LIST);
    let list_detailed = || request_line(3, SESSION_LIST_DETAILED);
    let prune = || request_with_params(4, WORKTREE_PRUNE, serde_json::json!({}));
    let slow = |abandoned: &[&str], waiting: &[&str]| SlowClose {
        abandoned: abandoned.iter().map(ToString::to_string).collect(),
        waiting: waiting.iter().map(ToString::to_string).collect(),
    };
    struct Case {
        name: &'static str,
        read: Duration,
        requests: Vec<String>,
        leaves: bool,
        /// Each answer, and how long after the shutdown it came.
        answers: Vec<(Seen, Duration)>,
        closed: Duration,
        slow: Vec<SlowClose>,
    }
    let change = Duration::from_secs(600);
    let cases = [
        Case {
            name: "stuck reads and a slow change",
            read: STUCK,
            requests: vec![list(), list_detailed(), prune()],
            leaves: false,
            answers: vec![
                (stopping(2), ms(1000)),
                (stopping(3), ms(1000)),
                (answered(4), change),
            ],
            closed: change,
            slow: vec![slow(
                &[SESSION_LIST, SESSION_LIST_DETAILED],
                &[WORKTREE_PRUNE],
            )],
        },
        Case {
            name: "a read that ends within its second",
            read: ms(900),
            requests: vec![list()],
            leaves: false,
            answers: vec![(answered(2), ms(900))],
            closed: ms(900),
            slow: vec![],
        },
        Case {
            name: "a stuck read whose client left",
            read: STUCK,
            requests: vec![list()],
            leaves: true,
            answers: vec![(stopping(2), ms(1000))],
            closed: ms(1000),
            slow: vec![slow(&[SESSION_LIST], &[])],
        },
    ];
    for case in cases {
        let service = SlowService::new(case.read, change);
        let (stop, stopped) = oneshot::channel::<()>();
        let mut peer = Peer::connect_until(Arc::clone(&service), async {
            let _ = stopped.await;
        });
        peer.send(hello_line(1, PROTOCOL_VERSION)).await;
        assert_eq!(peer.read().await, Some(answered(1)), "{}", case.name);
        let count = case.requests.len();
        for request in case.requests {
            peer.send(request).await;
        }
        service.began(count).await;
        if case.leaves {
            peer.close_input().await;
            service.client_left().await;
        }
        stop.send(()).unwrap();
        let asked = Instant::now();
        let mut answers = Vec::new();
        while let Some(seen) = peer.next_message().await {
            answers.push((seen, asked.elapsed()));
        }
        let closed = asked.elapsed();
        peer.server.await.unwrap().unwrap();
        // Requests abandoned together answer in no particular order.
        answers.sort_by_key(|(seen, at)| (*at, format!("{seen:?}")));

        assert_eq!(
            (answers, closed, service.slow.lock().unwrap().clone()),
            (case.answers, case.closed, case.slow),
            "{}",
            case.name
        );
    }
}

// Covers: a worktree list ends once its client is gone, so it doesn't hold up
// the next one, while a change runs to its end. A client that only stopped
// sending still gets the list.
// Owner: protocol server connection.
#[tokio::test(start_paused = true)]
async fn a_list_ends_once_its_client_is_gone_and_a_change_does_not() {
    let takes = Duration::from_secs(600);
    let second = Duration::from_secs(1);
    for (method, gone, answer, closed) in [
        (WORKTREE_LIST, true, None, second),
        (WORKTREE_PRUNE, true, None, takes),
        (WORKTREE_LIST, false, Some(answered(2)), takes),
    ] {
        let service = SlowService::new(takes, takes);
        let mut peer = Peer::connect(Arc::clone(&service));
        peer.send(hello_line(1, PROTOCOL_VERSION)).await;
        assert_eq!(peer.read().await, Some(answered(1)));
        peer.send(request_with_params(2, method, serde_json::json!({})))
            .await;
        service.began(1).await;
        let asked = Instant::now();
        let heard = if gone {
            drop((peer.reader, peer.writer));
            None
        } else {
            peer.close_input().await;
            peer.next_message().await
        };
        // Fails when the client is gone.
        let _ = peer.server.await.unwrap();

        assert_eq!(
            (heard, asked.elapsed()),
            (answer, closed),
            "{method}, gone: {gone}"
        );
    }
}
