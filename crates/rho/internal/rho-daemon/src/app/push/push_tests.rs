use std::{
    convert::Infallible,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{body::Incoming, Request, Response, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo};
use pretty_assertions::assert_eq;
use rho_protocol::{
    self as wire, open_push, InputRequestId, PushContent, PushEnvironment, RequestPush, SealedPush,
    SessionId,
};
use tokio::sync::mpsc;

use super::{
    jwt::{tests::verified, Signer},
    sender::{ApnsSender, Endpoints},
    test_key::{TEST_KEY_ID, TEST_KEY_PEM, TEST_TEAM_ID},
    trigger::{Category, Due},
    Notification, Push, PushContext, Target,
};

/// RFC 9180 A.2.1's receiver keys, as `docs/push.md`'s vector uses them:
/// the device's push key pair.
const DEVICE_PRIVATE: &str = "gFeZHu-PHxrxj0qUkdFqHOMz9pXU24442nWXXER44Ps";
const DEVICE_PUBLIC: &str = "QxDul9iMwfCIpVdsd6sM9cOseX89lROcbIS1QpxZZio";

const TOPIC: &str = "com.matthewyjiang.rho";

/// One request the fake APNs took.
#[derive(Debug)]
struct Received {
    path: String,
    headers: Vec<(String, String)>,
    body: serde_json::Value,
}

impl Received {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header == name)
            .map(|(_, value)| value.as_str())
    }
}

/// An HTTP/2 server in the process that answers like APNs: each request
/// sent on `received`, answered with the next of `answers`, then 200.
struct FakeApns {
    address: SocketAddr,
    received: mpsc::UnboundedReceiver<Received>,
}

impl FakeApns {
    async fn start(answers: Vec<(u16, &'static str)>) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (sent, received) = mpsc::unbounded_channel();
        let answers = Arc::new(Mutex::new(answers.into_iter()));
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let (sent, answers) = (sent.clone(), Arc::clone(&answers));
                tokio::spawn(async move {
                    let service = hyper::service::service_fn(move |request: Request<Incoming>| {
                        let (sent, answers) = (sent.clone(), Arc::clone(&answers));
                        async move {
                            let path = request.uri().path().to_owned();
                            let headers = request
                                .headers()
                                .iter()
                                .map(|(name, value)| {
                                    (name.to_string(), value.to_str().unwrap().to_owned())
                                })
                                .collect();
                            let body = request.into_body().collect().await.unwrap().to_bytes();
                            let _ = sent.send(Received {
                                path,
                                headers,
                                body: serde_json::from_slice(&body).unwrap(),
                            });
                            let (status, reason) =
                                answers.lock().unwrap().next().unwrap_or((200, ""));
                            let body = if reason.is_empty() {
                                Bytes::new()
                            } else {
                                Bytes::from(serde_json::json!({ "reason": reason }).to_string())
                            };
                            let mut response = Response::new(Full::new(body));
                            *response.status_mut() = StatusCode::from_u16(status).unwrap();
                            Ok::<_, Infallible>(response)
                        }
                    });
                    let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        });
        Self { address, received }
    }

    fn endpoints(&self) -> Endpoints {
        let base = format!("http://{}", self.address);
        Endpoints {
            sandbox: format!("{base}/sandbox"),
            production: base,
        }
    }

    /// The next request, within a bound.
    async fn next(&mut self) -> Received {
        tokio::time::timeout(Duration::from_secs(10), self.received.recv())
            .await
            .expect("the fake APNs hears a request")
            .unwrap()
    }

    /// Nothing more arrived. Call once every push task the test started
    /// has ended, so none is still in flight.
    fn nothing_more(&mut self) {
        assert!(self.received.try_recv().is_err(), "an unexpected request");
    }
}

/// Devices in memory, and the registrations dropped.
struct MemoryContext {
    targets: Mutex<Vec<Target>>,
    dropped: Mutex<Vec<String>>,
}

impl MemoryContext {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            targets: Mutex::new(vec![Target {
                device: "phone".to_owned(),
                token: "aabbccdd".to_owned(),
                environment: PushEnvironment::Production,
                key: DEVICE_PUBLIC.to_owned(),
            }]),
            dropped: Mutex::default(),
        })
    }
}

impl PushContext for MemoryContext {
    fn targets(&self) -> anyhow::Result<Vec<Target>> {
        Ok(self.targets.lock().unwrap().clone())
    }

    fn unregister(&self, device: &str, token: &str) -> anyhow::Result<()> {
        self.targets
            .lock()
            .unwrap()
            .retain(|target| !(target.device == device && target.token == token));
        self.dropped.lock().unwrap().push(device.to_owned());
        Ok(())
    }

    fn machine(&self) -> String {
        "devbox".to_owned()
    }
}

fn signer() -> Signer {
    Signer::new(TEST_KEY_PEM, TEST_KEY_ID, TEST_TEAM_ID).unwrap()
}

/// Push on, sending to `apns`.
fn push_to(apns: &FakeApns) -> Arc<Push> {
    let push = Arc::new(Push::default());
    let sender = ApnsSender::new(signer(), TOPIC.to_owned(), apns.endpoints())
        .unwrap()
        .with_first_gap(Duration::from_millis(10));
    push.set(Some(Arc::new(sender)));
    push
}

fn approval(id: u64) -> wire::SessionEvent {
    wire::SessionEvent::InputRequested {
        request: Box::new(wire::InputRequest {
            id: InputRequestId(id),
            ask: wire::Ask::Approval(wire::ApprovalAsk {
                source: wire::ApprovalSource::Rho,
                operation: wire::Operation::RunProcess {
                    program: "/bin/sh".into(),
                    args: Vec::new(),
                    shell_command: Some("cargo test".to_owned()),
                    cwd: "/repo".into(),
                },
                reason: String::new(),
            }),
            tool_call: None,
            timeout: None,
            asker: wire::InputAsker::Turn,
            subagent: None,
            told_starter: false,
            held_by: None,
        }),
    }
}

/// The fingerprint the pushed approval's content carries: its ask's, as
/// `docs/push.md`'s vector gives it.
const FINGERPRINT: &str = "EcYTbjOkUQSGXUGCQXDDTg";

/// The push a spell of `session` that `request` starts is due, as the feed
/// decides it.
fn due(session: &SessionId, request: &wire::SessionEvent) -> Due {
    let wire::SessionEvent::InputRequested { request } = request else {
        unreachable!("an opened request")
    };
    super::trigger::due_for(session, request)
}

fn title() -> Option<String> {
    Some("Fix the flaky test".to_owned())
}

// Covers: what the bot asks taking a tool approval, and its buttons, off the
// lock screen, as Apple replaces a notification by one with the same id
// Owner: push notification.
#[test]
fn what_the_bot_asks_replaces_no_other_request() {
    let session = SessionId::new("sess-1");
    let approval = due(&session, &approval(7));
    let of_bot = Due {
        category: Category::Bot,
        ..approval.clone()
    };
    let id = |due| Notification::request(due, "").collapse_id;
    assert_ne!(id(&of_bot), id(&approval));
}

// Covers: a waiting spell's push is one POST to the device's
// environment, with APNs's headers and a provider token that verifies with
// the key's public half, whose sealed content opens with the device's key
// to the session, request, fingerprint, title, question and choices; the
// clear alert holds none of it.
// Owner: push (fake HTTP/2 APNs).
#[tokio::test]
async fn a_waiting_spell_sends_one_sealed_push() {
    let mut apns = FakeApns::start(Vec::new()).await;
    let push = push_to(&apns);
    let (context, grace) = (MemoryContext::new(), Duration::ZERO);
    let session = SessionId::new("sess-1");
    let sending = push.schedule(
        due(&session, &approval(7)),
        context as _,
        Arc::default(),
        std::future::ready(grace),
        || true,
        title,
    );
    sending.expect("push is on").await.unwrap();
    let received = apns.next().await;
    apns.nothing_more();

    assert_eq!(received.path, "/3/device/aabbccdd");
    let headers: Vec<_> = [
        "apns-push-type",
        "apns-topic",
        "apns-collapse-id",
        "apns-priority",
    ]
    .into_iter()
    .map(|name| received.header(name))
    .collect();
    assert_eq!(
        headers,
        [Some("alert"), Some(TOPIC), Some("sess-1"), Some("10")]
    );
    let expiration: u64 = received.header("apns-expiration").unwrap().parse().unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert!(
        (now + 3500..=now + 3700).contains(&expiration),
        "{expiration}"
    );
    let token = received
        .header("authorization")
        .unwrap()
        .strip_prefix("bearer ")
        .unwrap();
    let (header, claims) = verified(token, &signer().public_key());
    assert_eq!(
        (header["kid"].as_str(), claims["iss"].as_str()),
        (Some(TEST_KEY_ID), Some(TEST_TEAM_ID))
    );

    let mut clear = received.body.clone();
    let sealed: SealedPush = serde_json::from_value(clear["rho"].take()).unwrap();
    assert_eq!(
        clear,
        serde_json::json!({
            "aps": {
                "alert": {"title": "devbox", "body": "Needs you"},
                "mutable-content": 1,
                "category": "rho.approval",
                "thread-id": "sess-1",
            },
            "rho": null,
        })
    );
    assert_eq!(
        open_push(DEVICE_PRIVATE, &sealed),
        Ok(PushContent::Request(
            RequestPush::new(
                SessionId::new("sess-1"),
                rho_protocol::InputRequestId(7),
                rho_protocol::AskFingerprint::new(FINGERPRINT),
                "Fix the flaky test",
                "Run cargo test"
            )
            .with_choices(vec!["Allow once".to_owned(), "Deny".to_owned()])
        ))
    );
}

// Covers: a request answered within the grace period sends nothing; with
// push off nothing is scheduled; push turned off during the grace period
// sends nothing; and push turned off and on again sends the next spell's
// push, as nothing about earlier spells is kept to go stale.
// Owner: push (fake HTTP/2 APNs)
// Each grace ends when the test opens its gate, after the change it makes
// within the grace.
#[tokio::test]
async fn an_answer_in_the_grace_period_or_push_off_sends_nothing() {
    // A grace that lasts until the returned sender fires or drops.
    fn gated_grace() -> (
        tokio::sync::oneshot::Sender<()>,
        impl std::future::Future<Output = Duration> + Send + 'static,
    ) {
        let (open, gate) = tokio::sync::oneshot::channel();
        (open, async move {
            let _ = gate.await;
            Duration::ZERO
        })
    }
    let mut apns = FakeApns::start(Vec::new()).await;
    let push = push_to(&apns);
    let context = MemoryContext::new();
    let session = SessionId::new("sess-1");
    let answered = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let begin = {
        let answered = Arc::clone(&answered);
        move || !answered.load(std::sync::atomic::Ordering::SeqCst)
    };
    let context: Arc<dyn PushContext> = context;
    let (end_grace, grace) = gated_grace();
    let waiting = push.schedule(
        due(&session, &approval(1)),
        context.clone(),
        Arc::default(),
        grace,
        begin,
        title,
    );
    answered.store(true, std::sync::atomic::Ordering::SeqCst);
    // The push wakes after the grace period, finds the request answered,
    // and ends without sending.
    end_grace.send(()).unwrap();
    waiting.expect("push is on").await.unwrap();

    let (end_grace, grace) = gated_grace();
    let turned_off = push.schedule(
        due(&session, &approval(2)),
        context.clone(),
        Arc::default(),
        grace,
        || true,
        title,
    );
    let sender = push.sender().expect("on");
    push.set(None);
    assert!(push
        .schedule(
            due(&session, &approval(3)),
            context.clone(),
            Arc::default(),
            std::future::ready(Duration::ZERO),
            || true,
            title
        )
        .is_none());
    end_grace.send(()).unwrap();
    turned_off.expect("scheduled while on").await.unwrap();
    apns.nothing_more();

    push.set(Some(sender));
    let back_on = push.schedule(
        due(&session, &approval(4)),
        context,
        Arc::default(),
        std::future::ready(Duration::ZERO),
        || true,
        title,
    );
    back_on.expect("push is on").await.unwrap();
    assert_eq!(apns.next().await.path, "/3/device/aabbccdd");
}

// Covers: APNs refusing the device's token as gone drops that device's
// registration, a 5xx is retried until it passes, an expired provider
// token after a retry is still renewed once, and none of it keeps
// anything else.
// Owner: push (fake HTTP/2 APNs).
#[tokio::test]
async fn a_dead_token_drops_its_registration_and_5xx_retries() {
    let mut apns = FakeApns::start(vec![
        (503, "ServiceUnavailable"),
        (403, "ExpiredProviderToken"),
        (410, "Unregistered"),
    ])
    .await;
    let push = push_to(&apns);
    let (context, grace) = (MemoryContext::new(), Duration::ZERO);
    let session = SessionId::new("sess-1");
    let sending = push.schedule(
        due(&session, &approval(1)),
        context.clone() as _,
        Arc::default(),
        std::future::ready(grace),
        || true,
        title,
    );
    sending.expect("push is on").await.unwrap();
    apns.next().await;
    let expired = apns.next().await;
    let renewed = apns.next().await;
    apns.nothing_more();
    assert_ne!(
        renewed.header("authorization"),
        expired.header("authorization")
    );
    assert_eq!(*context.dropped.lock().unwrap(), ["phone"]);
    assert!(context.targets().unwrap().is_empty());
}
