use std::{
    convert::Infallible,
    future::Future,
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{body::Incoming, Request, Response, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo};
use pretty_assertions::assert_eq;
use rho_protocol::{
    self as wire, open_push, InputRequestId, PushContent, PushEnvironment, Resolution, SealedPush,
    SessionId,
};
use tokio::sync::mpsc;

use super::{
    jwt::{tests::verified, Signer},
    sender::{ApnsSender, Endpoints},
    test_key::{TEST_KEY_ID, TEST_KEY_PEM, TEST_TEAM_ID},
    Push, PushContext, Target,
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

/// Devices in memory, a zero or small grace, and the registrations dropped.
struct MemoryContext {
    targets: Mutex<Vec<Target>>,
    grace: Duration,
    dropped: Mutex<Vec<String>>,
}

impl MemoryContext {
    fn new(grace: Duration) -> Arc<Self> {
        Arc::new(Self {
            targets: Mutex::new(vec![Target {
                device: "phone".to_owned(),
                token: "aabbccdd".to_owned(),
                environment: PushEnvironment::Production,
                key: DEVICE_PUBLIC.to_owned(),
            }]),
            grace,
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

    fn grace(&self) -> Pin<Box<dyn Future<Output = Duration> + Send + '_>> {
        Box::pin(std::future::ready(self.grace))
    }
}

fn signer() -> Signer {
    Signer::new(TEST_KEY_PEM, TEST_KEY_ID, TEST_TEAM_ID).unwrap()
}

/// Push on, sending to `apns`.
fn push_to(apns: &FakeApns) -> Push {
    let push = Push::default();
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

fn resolved(id: u64) -> wire::SessionEvent {
    wire::SessionEvent::InputResolved {
        id: InputRequestId(id),
        resolution: Resolution::Answered,
    }
}

fn title() -> Option<String> {
    Some("Fix the flaky test".to_owned())
}

// Covers: a waiting spell sends one POST to the device's environment, with
// APNs's headers and a provider token that verifies with the key's public
// half, whose sealed content opens with the device's key to the session,
// request, title, question and choices; the clear alert holds none of it.
// A second request in the same spell sends nothing.
// Owner: push (fake HTTP/2 APNs).
#[tokio::test]
async fn a_waiting_spell_sends_one_sealed_push() {
    let mut apns = FakeApns::start(Vec::new()).await;
    let push = push_to(&apns);
    let context = MemoryContext::new(Duration::ZERO);
    let session = SessionId::new("sess-1");
    let sending = push.notice_then(&session, &[approval(7)], context.clone(), title);
    sending.expect("a spell starts").await.unwrap();
    let received = apns.next().await;
    let second = push.notice_then(&session, &[approval(8)], context, title);
    assert!(
        second.is_none(),
        "a second request in the spell starts no push"
    );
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
        Ok(
            PushContent::new("sess-1", 7, "Fix the flaky test", "Run cargo test")
                .with_choices(vec!["Allow once".to_owned(), "Deny".to_owned()])
        )
    );
}

// Covers: a request answered within the grace period sends nothing, and
// with push off nothing is sent or scheduled at all.
// Owner: push (fake HTTP/2 APNs).
#[tokio::test]
async fn an_answer_in_the_grace_period_or_push_off_sends_nothing() {
    let mut apns = FakeApns::start(Vec::new()).await;
    let push = push_to(&apns);
    let context = MemoryContext::new(Duration::from_millis(300));
    let session = SessionId::new("sess-1");
    let waiting = push.notice_then(&session, &[approval(1)], context.clone(), title);
    push.notice(&session, &[resolved(1)], context.clone(), title);
    // The push wakes after the grace period, finds the request answered,
    // and ends without sending.
    waiting.expect("a spell starts").await.unwrap();
    apns.nothing_more();

    let off = Push::default();
    assert!(!off.is_on());
    assert!(off
        .notice_then(&session, &[approval(2)], context, title)
        .is_none());
    apns.nothing_more();
}

// Covers: APNs refusing the device's token as gone drops that device's
// registration, a 5xx is retried until it passes, and neither logs or
// keeps anything else.
// Owner: push (fake HTTP/2 APNs).
#[tokio::test]
async fn a_dead_token_drops_its_registration_and_5xx_retries() {
    let mut apns = FakeApns::start(vec![(503, "ServiceUnavailable"), (410, "Unregistered")]).await;
    let push = push_to(&apns);
    let context = MemoryContext::new(Duration::ZERO);
    let session = SessionId::new("sess-1");
    let sending = push.notice_then(&session, &[approval(1)], context.clone(), title);
    sending.expect("a spell starts").await.unwrap();
    apns.next().await;
    apns.next().await;
    apns.nothing_more();
    assert_eq!(*context.dropped.lock().unwrap(), ["phone"]);
    assert!(context.targets().unwrap().is_empty());
}
