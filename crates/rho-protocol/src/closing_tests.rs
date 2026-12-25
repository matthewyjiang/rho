//! What a connection still waits for once the daemon's shutdown closes it.
//! Time is paused: it moves only once nothing else can.

use super::*;
use pretty_assertions::assert_eq;
use tokio::{
    sync::watch,
    time::{sleep, Instant},
};

use crate::SlowClose;

/// Takes `read` for each session list and each session-control call that only
/// reads, and `change` for a prune and every other, and says when each call
/// began and when the client left.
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

    async fn status(&self) -> DaemonStatus {
        test_status()
    }

    async fn stop(&self) {}

    fn left_connection(&self, _: crate::ConnectionId) {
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

impl SettingsService for SlowService {}

impl HostService for SlowService {
    fn closing_slowly(&self, slow: SlowClose) {
        self.slow.lock().unwrap().push(slow);
    }

    fn control(&self) -> &impl crate::ControlService {
        self
    }
}

impl crate::ControlService for SlowService {
    async fn act(
        &self,
        params: SessionControlActParams,
    ) -> Result<SessionControlActResponse, RpcError> {
        let reads = matches!(
            params.action,
            ControlAction::List | ControlAction::Read | ControlAction::Wait
        );
        self.take(if reads { self.read } else { self.change }).await;
        Ok(SessionControlActResponse::checked())
    }
}

fn stopping(id: i64) -> Seen {
    Seen::Response((
        Some(RequestId::Number(id)),
        Err(Some(ErrorCode::DaemonStopping)),
    ))
}

fn act_line(id: i64, action: ControlAction) -> String {
    let params = SessionControlActParams::new(
        ControlHolder::Local {
            server: "s".to_owned(),
        },
        SessionGrant {
            depth: 0,
            access: GrantAccess::Write,
            workspaces: GrantWorkspaces::Any,
            origin: None,
            max_permission_mode: None,
        },
        ControlLimits::new(1, 1),
        ClientEnvironment::default(),
        action,
        serde_json::Map::new(),
    );
    request_with_params(
        id,
        SESSION_CONTROL_ACT,
        serde_json::to_value(params).unwrap(),
    )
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
            name: "session-control calls, each by what its action does",
            read: STUCK,
            requests: vec![
                act_line(2, ControlAction::Wait),
                act_line(3, ControlAction::List),
                act_line(4, ControlAction::Read),
                act_line(5, ControlAction::Prompt),
            ],
            leaves: false,
            answers: vec![
                (stopping(2), ms(1000)),
                (stopping(3), ms(1000)),
                (stopping(4), ms(1000)),
                (answered(5), change),
            ],
            closed: change,
            slow: vec![slow(&[SESSION_CONTROL_ACT; 3], &[SESSION_CONTROL_ACT])],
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
