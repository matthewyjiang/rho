//! When a connection reads no more requests, and that nothing is lost
//! meanwhile. Time is paused, so a wait that runs out means that nothing
//! else could happen.

use super::*;
use pretty_assertions::assert_eq;
use tokio::sync::{watch, Semaphore};

use crate::server_backlog::{UNANSWERED_REQUESTS, UNREAD_ANSWERS_BYTES};

/// Answers a session list once `gate` lets it, with `padding`, and a prompt
/// once the session is cancelled.
struct HeldService {
    padding: String,
    gate: Semaphore,
    /// How many lists began.
    began: watch::Sender<usize>,
    /// How many clients left.
    left: watch::Sender<usize>,
    prompts: watch::Sender<usize>,
    cancelled: watch::Sender<bool>,
}

impl HeldService {
    fn new(padding: usize, open: usize) -> Arc<Self> {
        Arc::new(Self {
            padding: "x".repeat(padding),
            gate: Semaphore::new(open),
            began: watch::Sender::new(0),
            left: watch::Sender::new(0),
            prompts: watch::Sender::new(0),
            cancelled: watch::Sender::new(false),
        })
    }
}

impl Service for HeldService {
    nobody_uses_it!();

    fn identity(&self) -> crate::DaemonIdentity {
        crate::DaemonIdentity::of_tests()
    }

    async fn status(&self) -> DaemonStatus {
        test_status()
    }

    async fn stop(&self) {}

    fn left(&self, _: crate::ConnectionId) {
        self.left.send_modify(|left| *left += 1);
    }

    hosts_no_sessions!();

    async fn list_sessions(&self, _: SessionListParams) -> Result<SessionListResponse, RpcError> {
        self.began.send_modify(|began| *began += 1);
        self.gate.acquire().await.unwrap().forget();
        Ok(SessionListResponse {
            sessions: Vec::new(),
            next_cursor: Some(self.padding.clone()),
        })
    }

    async fn prompt_session(
        &self,
        _: SessionPromptParams,
    ) -> Result<SessionPromptResponse, RpcError> {
        self.prompts.send_modify(|prompts| *prompts += 1);
        let mut cancelled = self.cancelled.subscribe();
        cancelled.wait_for(|cancelled| *cancelled).await.unwrap();
        Err(no_such_session())
    }

    async fn cancel_session(
        &self,
        _: SessionCancelParams,
    ) -> Result<SessionCancelResponse, RpcError> {
        self.cancelled.send_replace(true);
        Err(no_such_session())
    }
}

impl SettingsService for HeldService {}

// Covers: a client that leaves while as many of its requests hang as may is
// noticed, so what the connection holds for it goes.
// Owner: protocol server reading.
#[tokio::test(start_paused = true)]
async fn a_client_that_leaves_behind_hanging_requests_is_noticed() {
    let service = HeldService::new(/*padding*/ 0, /*open*/ 0);
    let mut peer = Peer::connect(Arc::clone(&service));
    peer.send(hello_line(1, PROTOCOL_VERSION)).await;
    for id in 0..UNANSWERED_REQUESTS as i64 {
        peer.send(request_line(2 + id, SESSION_LIST)).await;
    }
    assert!(reaches(&service.began, UNANSWERED_REQUESTS).await);
    peer.close_input().await;
    assert!(reaches(&service.left, 1).await);
}

/// Whether `count` reaches `wanted` before nothing more can happen.
async fn reaches(count: &watch::Sender<usize>, wanted: usize) -> bool {
    let mut count = count.subscribe();
    let reached = count.wait_for(|count| *count >= wanted);
    // timing-ok: the clock is paused.
    let reached = tokio::time::timeout(Duration::from_secs(1), reached).await;
    reached.is_ok()
}

fn ids(seen: Vec<Seen>) -> BTreeSet<i64> {
    seen.into_iter()
        .map(|seen| match seen {
            Seen::Response((Some(RequestId::Number(id)), Ok(()))) => id,
            other => panic!("not an answer: {other:?}"),
        })
        .collect()
}

// Covers: a client that asks and does not read has no more requests read
// once UNREAD_ANSWERS_BYTES of answers wait, and gets every answer, the held
// back one's included, once it reads.
// Owner: protocol server reading.
#[tokio::test(start_paused = true)]
async fn a_client_that_does_not_read_is_read_no_further_and_loses_nothing() {
    const ANSWER: usize = 1 << 20;
    let service = HeldService::new(
        /*padding*/ ANSWER,
        /*open*/ Semaphore::MAX_PERMITS,
    );
    let mut peer = Peer::connect(Arc::clone(&service));
    peer.send(hello_line(1, PROTOCOL_VERSION)).await;
    let mut asked = 0;
    loop {
        asked += 1;
        assert!(asked < 1_000, "the connection never stops reading");
        peer.send(request_line(1 + asked, SESSION_LIST)).await;
        if !reaches(&service.began, asked as usize).await {
            break;
        }
    }
    assert_eq!(*service.began.borrow(), UNREAD_ANSWERS_BYTES / ANSWER);

    peer.close_input().await;
    assert_eq!(ids(peer.remaining().await), (1..=1 + asked).collect());
}

// Covers: a burst of far more requests than UNANSWERED_REQUESTS, as when a
// frontend connects again, has every one answered, never running more than
// that many at once.
// Owner: protocol server reading.
#[tokio::test(start_paused = true)]
async fn a_burst_is_answered_whole_with_a_bounded_number_under_way() {
    let service = HeldService::new(/*padding*/ 0, /*open*/ 0);
    let mut peer = Peer::connect(Arc::clone(&service));
    let last = 1 + 4 * UNANSWERED_REQUESTS as i64;
    let mut lines = vec![hello_line(1, PROTOCOL_VERSION)];
    lines.extend((2..=last).map(|id| request_line(id, SESSION_LIST)));
    let sent = tokio::spawn(async move {
        send_lines(&mut peer.writer, &lines).await;
        peer
    });

    let mut began = Vec::new();
    for round in 1..=4 {
        // The round began, and not one call more.
        reaches(&service.began, round * UNANSWERED_REQUESTS + 1).await;
        began.push(*service.began.borrow());
        service.gate.add_permits(UNANSWERED_REQUESTS);
    }

    assert_eq!(began, [1, 2, 3, 4].map(|round| round * UNANSWERED_REQUESTS));
    let mut peer = sent.await.unwrap();
    peer.close_input().await;
    assert_eq!(ids(peer.remaining().await), (1..=last).collect());
}

// Covers: requests that stay open by design never stop the connection, so
// the cancel that ends them is read; requests that hang do stop it, but not
// another connection, and it goes on once they answer.
// Owner: protocol server reading.
#[tokio::test(start_paused = true)]
async fn only_requests_not_meant_to_wait_stop_a_connection() {
    let count = UNANSWERED_REQUESTS as i64;
    let session = || serde_json::json!({"session": "s"});
    let prompt = serde_json::json!({
        "session": "s",
        "content": [{"type": "text", "text": "hi"}],
        "environment": {},
    });
    let refused = |id| {
        Seen::Response((
            Some(RequestId::Number(id)),
            Err(Some(ErrorCode::SessionNotFound)),
        ))
    };

    let service = HeldService::new(/*padding*/ 0, /*open*/ 0);
    let mut peer = Peer::connect(Arc::clone(&service));
    peer.send(hello_line(1, PROTOCOL_VERSION)).await;
    for id in 2..2 + 2 * count {
        peer.send(request_with_params(id, SESSION_PROMPT, prompt.clone()))
            .await;
    }
    assert!(reaches(&service.prompts, 2 * count as usize).await);
    peer.send(request_with_params(9_999, SESSION_CANCEL, session()))
        .await;
    let answers = peer.take(2 + 2 * count as usize).await;
    assert!(answers.contains(&refused(9_999)));

    // The same connection, with as many lists that hang.
    for id in 10_000..10_000 + count {
        peer.send(request_line(id, SESSION_LIST)).await;
    }
    assert!(reaches(&service.began, count as usize).await);
    peer.send(request_with_params(20_000, SESSION_CANCEL, session()))
        .await;
    // timing-ok: the clock is paused.
    let read = tokio::time::timeout(Duration::from_secs(1), peer.read()).await;
    assert!(read.is_err(), "read past the limit: {read:?}");

    let mut other = Peer::connect(Arc::clone(&service));
    other.send(hello_line(1, PROTOCOL_VERSION)).await;
    other
        .send(request_with_params(2, SESSION_CANCEL, session()))
        .await;
    assert_eq!(other.take(2).await, vec![answered(1), refused(2)]);

    service.gate.add_permits(count as usize);
    let answers = peer.take(1 + count as usize).await;
    assert!(answers.contains(&refused(20_000)));
}
