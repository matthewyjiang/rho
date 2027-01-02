use pretty_assertions::assert_eq;
use serde_json::json;
use tokio::io::{duplex, AsyncWriteExt, ReadHalf, WriteHalf};

use super::*;
use crate::{ProtocolVersion, RefusedConnection, RestartCost, VersionFix};

fn client_hello() -> ClientHello {
    ClientHello::frontend(ClientInfo {
        name: "test".into(),
        version: "0".into(),
    })
}

fn fake_status() -> DaemonStatus {
    DaemonStatus {
        pid: 1,
        version: "test".into(),
        protocol: PROTOCOL_VERSION,
        started_at: 0,
        uptime_secs: 0,
        jobs: 0,
        in_progress: 0,
        socket: "/tmp/rho-test.sock".into(),
        credential_store: CredentialStoreStatus {
            store: CredentialStoreKind::Os,
            selected_by: crate::StoreSelectedBy::Default,
            unreachable: Some("no session D-Bus".into()),
        },
        upgrade: None,
    }
}

type DaemonReader = MessageReader<ReadHalf<tokio::io::DuplexStream>>;
type DaemonWriter = WriteHalf<tokio::io::DuplexStream>;

async fn write_lines(write: &mut DaemonWriter, lines: &[serde_json::Value]) {
    for line in lines {
        write
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
    }
}

async fn read_request(reader: &mut DaemonReader) -> Request {
    let line = reader.read_line().await.unwrap().expect("a request");
    match Message::parse(&line).unwrap() {
        Message::Request(request) => request,
        other => panic!("expected a request, got {other:?}"),
    }
}

/// Reads the hello and accepts it, as a compatible daemon does.
async fn accept_hello(reader: &mut DaemonReader, write: &mut DaemonWriter) {
    let hello = read_request(reader).await;
    write_lines(
        write,
        &[json!({
            "jsonrpc": "2.0",
            "id": hello.id,
            "result": {
                "protocol": PROTOCOL_VERSION,
                "daemon": {"version": "test", "pid": 1, "build": "daemon build"},
                "capabilities": [],
            },
        })],
    )
    .await;
}

// Covers: a selector retained across reconnect must not reach an older daemon
// that would silently remove its singleton instead.
// Owner: the protocol client on the actual sending connection.
#[tokio::test]
async fn an_old_daemon_never_receives_a_targeted_bot_request() {
    let (client, server) = duplex(64 * 1024);
    let daemon = tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(server);
        let mut reader = MessageReader::new(read);
        accept_hello(&mut reader, &mut write).await;
        assert_eq!(read_request(&mut reader).await.method, BOT_GET);
    });
    let (client, _, _) = Client::handshake(client, client_hello()).await.unwrap();
    let params = BotRemoveParams::default().for_bot(BotId::new("previous"));
    let err = client.request::<BotRemove>(&params).await.unwrap_err();
    assert_eq!(err.error_code(), Some(ErrorCode::InvalidParams));
    let create = BotDiscordAddParams::new(SecretValue::new("fixture")).create_only();
    let err = client.request::<BotDiscordAdd>(&create).await.unwrap_err();
    assert_eq!(err.error_code(), Some(ErrorCode::InvalidParams));
    let _ = client.request::<BotGet>(&BotGetParams::default()).await;
    daemon.await.unwrap();
}

// Covers: the client keeps what the daemon's hello answer names it does: an
// earlier daemon names nothing, so a client relies on no feature, and one a
// newer daemon names that this crate does not know reads as unknown.
// Owner: protocol client handshake.
#[tokio::test]
async fn the_hello_answer_names_the_daemons_features() {
    let cases = [
        (None, BTreeSet::new()),
        (
            Some(json!(["prompt_retries"])),
            BTreeSet::from([DaemonFeature::PromptRetries]),
        ),
        (
            Some(json!(["from_a_newer_daemon", "prompt_retries"])),
            BTreeSet::from([DaemonFeature::Unknown, DaemonFeature::PromptRetries]),
        ),
    ];
    for (features, expected) in cases {
        let (client, server) = duplex(64 * 1024);
        let daemon = tokio::spawn(async move {
            let (read, mut write) = tokio::io::split(server);
            let mut reader = MessageReader::new(read);
            let hello = read_request(&mut reader).await;
            let mut result = json!({
                "protocol": PROTOCOL_VERSION,
                "daemon": {"version": "test", "pid": 1, "build": "daemon build"},
            });
            if let Some(features) = features {
                result["features"] = features;
            }
            write_lines(
                &mut write,
                &[json!({"jsonrpc": "2.0", "id": hello.id, "result": result})],
            )
            .await;
            (reader, write)
        });
        let (client, _notifications, _) = Client::handshake(client, client_hello()).await.unwrap();
        let _daemon = daemon.await.unwrap();
        assert_eq!(client.daemon_features(), &expected);
    }
}

// Covers: a hello answer naming a codec the client did not offer, or does
// not know, fails the handshake, since nothing past it can be read.
// Owner: protocol client handshake.
#[tokio::test]
async fn an_answer_naming_a_codec_not_offered_fails_the_handshake() {
    let cases = [
        (HandshakeOptions::default(), "zstd"),
        (HandshakeOptions::compressed(), "from_a_newer_daemon"),
    ];
    for (options, codec) in cases {
        let (client, server) = duplex(64 * 1024);
        let daemon = tokio::spawn(async move {
            let (read, mut write) = tokio::io::split(server);
            let mut reader = MessageReader::new(read);
            let hello = read_request(&mut reader).await;
            let result = json!({
                "protocol": PROTOCOL_VERSION,
                "daemon": {"version": "test", "pid": 1, "build": "daemon build"},
                "compression": codec,
            });
            write_lines(
                &mut write,
                &[json!({"jsonrpc": "2.0", "id": hello.id, "result": result})],
            )
            .await;
            (reader, write)
        });
        let handshake = Client::handshake_with_options(client, client_hello(), options).await;
        let _daemon = daemon.await.unwrap();
        assert!(
            matches!(handshake, Err(ClientError::InvalidMessage(_))),
            "{codec}: {:?}",
            handshake.map(drop)
        );
    }
}

// Covers: the wire form of a version mismatch (a rejected hello's error data,
// or an accepted hello naming an incompatible version) becomes a typed error
// that says which side to fix and, from an older daemon, what restarting it
// would cost.
// Owner: protocol client handshake.
#[tokio::test]
async fn handshake_maps_incompatible_daemons_to_version_mismatch() {
    let newer = ProtocolVersion::new(PROTOCOL_VERSION.major + 1, 0);
    let older = ProtocolVersion::new(0, 0);
    let mismatch = |daemon, fix, restart| VersionMismatch {
        daemon,
        client: PROTOCOL_VERSION,
        fix,
        restart,
    };
    let in_use = RestartCost {
        in_progress: 2,
        clients: 1,
    };
    let cases = [
        (
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "error": {
                    "code": -32001,
                    "message": "incompatible",
                    "data": {
                        "daemon": newer,
                        "client": PROTOCOL_VERSION,
                        "fix": "update_client",
                    },
                },
            }),
            Some(mismatch(newer, VersionFix::UpdateClient, None)),
        ),
        (
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "error": {
                    "code": -32001,
                    "message": "incompatible",
                    "data": {
                        "daemon": older,
                        "client": PROTOCOL_VERSION,
                        "fix": "restart_daemon",
                        "restart": {"in_progress": 2, "clients": 1},
                    },
                },
            }),
            Some(mismatch(older, VersionFix::RestartDaemon, Some(in_use))),
        ),
        (
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "protocol": newer,
                    "daemon": {"version": "9.0.0", "pid": 1, "build": "daemon build"},
                    "capabilities": [],
                },
            }),
            Some(mismatch(newer, VersionFix::UpdateClient, None)),
        ),
        // A daemon of this version from before hellos named a build.
        (
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "protocol": PROTOCOL_VERSION,
                    "daemon": {"version": "9.0.0", "pid": 1},
                },
            }),
            None,
        ),
    ];
    for (reply, expected) in cases {
        let (client, server) = duplex(64 * 1024);
        let daemon = tokio::spawn(async move {
            let (read, mut write) = tokio::io::split(server);
            let mut reader = MessageReader::new(read);
            reader.read_line().await.unwrap().expect("hello");
            write_lines(&mut write, &[reply]).await;
            // Hold the stream open until the client has read the reply.
            reader.read_line().await.unwrap();
        });

        let error = Client::handshake(client, client_hello())
            .await
            .err()
            .expect("mismatch");

        let mismatch = match error {
            ClientError::VersionMismatch(mismatch) => Some(mismatch),
            ClientError::UnreadableHello(_) => None,
            other => panic!("expected an incompatible daemon, got {other:?}"),
        };
        assert_eq!(mismatch, expected);
        daemon.await.unwrap();
    }
}

// Covers: an older daemon that refuses this client's version but says the
// connection still serves restarting it leaves a client that restarts it on
// that connection; a refusal that says nothing of it is the version error
// `handshake` gives.
// Owner: protocol client handshake.
#[tokio::test]
async fn a_refused_connection_that_serves_a_restart_is_kept() {
    let older = ProtocolVersion::new(0, 0);
    let refusing = move |connection: Option<Value>| {
        let mut data = json!({
            "daemon": older,
            "client": PROTOCOL_VERSION,
            "fix": "restart_daemon",
        });
        if let Some(connection) = connection {
            data["connection"] = connection;
        }
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": {"code": -32001, "message": "incompatible", "data": data},
        })
    };

    let (client, server) = duplex(64 * 1024);
    let daemon = tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(server);
        let mut reader = MessageReader::new(read);
        reader.read_line().await.unwrap().expect("hello");
        write_lines(&mut write, &[refusing(Some(json!({"restart": true})))]).await;
        let line = reader.read_line().await.unwrap().expect("a restart");
        let Message::Request(request) = Message::parse(&line).unwrap() else {
            panic!("expected a request");
        };
        write_lines(
            &mut write,
            &[json!({"jsonrpc": "2.0", "id": request.id, "result": {}})],
        )
        .await;
        request.method
    });
    let Handshaken::Refused(refused, refusal) =
        Client::handshake_or_refused(client, client_hello())
            .await
            .unwrap()
    else {
        panic!("expected a refused connection");
    };
    refused.restart().await.unwrap();
    assert_eq!(
        refusal.connection,
        Some(RefusedConnection::new(false, true))
    );
    assert_eq!(daemon.await.unwrap(), DAEMON_RESTART);

    let (client, server) = duplex(64 * 1024);
    let daemon = tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(server);
        let mut reader = MessageReader::new(read);
        reader.read_line().await.unwrap().expect("hello");
        write_lines(&mut write, &[refusing(None)]).await;
        reader.read_line().await.unwrap();
    });
    let error = Client::handshake_or_refused(client, client_hello())
        .await
        .err()
        .expect("a version error");
    assert!(
        matches!(error, ClientError::VersionMismatch(_)),
        "{error:?}"
    );
    daemon.await.unwrap();
}

// Covers: overlapping requests each get their own response although the
// daemon answers them in reverse order, notifications sent between the
// responses reach `Notifications` in order, and the stream ends once the
// connection closes.
// Owner: protocol client routing.
#[tokio::test]
async fn overlapping_requests_pair_by_id_and_notifications_interleave() {
    let (client, server) = duplex(64 * 1024);
    let daemon = tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(server);
        let mut reader = MessageReader::new(read);
        accept_hello(&mut reader, &mut write).await;
        // Both requests are pending before either is answered.
        let first = read_request(&mut reader).await;
        let second = read_request(&mut reader).await;
        let answer = |request: &Request| {
            let result = match request.method.as_str() {
                DAEMON_STATUS => serde_json::to_value(fake_status()).unwrap(),
                JOB_LIST => json!({"jobs": []}),
                other => panic!("unexpected request {other}"),
            };
            json!({"jsonrpc": "2.0", "id": request.id, "result": result})
        };
        write_lines(
            &mut write,
            &[
                json!({"jsonrpc": "2.0", "method": SESSION_EVENT, "params": {
                    "session": "s", "seq": 1, "event": {"type": "notice", "text": "hi"},
                }}),
                answer(&second),
                json!({"jsonrpc": "2.0", "method": SESSION_DETACHED, "params": {
                    "session": "s", "reason": "lagged",
                }}),
                json!({"jsonrpc": "2.0", "method": "rho/later/thing", "params": {}}),
                json!({"jsonrpc": "2.0", "method": BROWSER_FRAME, "params": {
                    "watch": "w1", "seq": 1, "mime": "image/jpeg", "data": "aGk=",
                    "width": 640, "height": 400, "at": 1_792_133_984_000_u64,
                }}),
                json!({"jsonrpc": "2.0", "method": BROWSER_CURSOR, "params": {
                    "watch": "w1", "cursor": "not-allowed",
                }}),
                json!({"jsonrpc": "2.0", "method": SHARED_CHANGED, "params": {}}),
                answer(&first),
            ],
        )
        .await;
        // Hold the stream open until the client leaves.
        reader.read_line().await.unwrap();
    });
    let (client, mut notifications, _) = Client::handshake(client, client_hello()).await.unwrap();

    fn concurrent<T: Send + Sync>(request: T) -> T {
        request
    }
    let every_job = JobListParams::default();
    let (status, jobs) = tokio::join!(
        concurrent(client.request::<Status>(&StatusParams {})),
        client.request::<JobList>(&every_job),
    );

    assert_eq!(status.unwrap(), fake_status());
    assert_eq!(jobs.unwrap(), JobListResponse { jobs: Vec::new() });
    drop(client);
    let mut received = Vec::new();
    while let Some(notification) = notifications.recv().await {
        received.push(notification);
    }
    assert_eq!(
        received,
        vec![
            DaemonNotification::SessionEvent(SessionEventParams {
                session: SessionId::new("s"),
                seq: Seq(1),
                event: SessionEvent::Notice { text: "hi".into() },
            }),
            DaemonNotification::SessionDetached(SessionDetachedParams {
                session: SessionId::new("s"),
                reason: DetachReason::Lagged,
            }),
            DaemonNotification::Unknown {
                method: "rho/later/thing".into(),
            },
            DaemonNotification::BrowserFrame(BrowserFrameParams::new(
                BrowserWatchId::new("w1"),
                1,
                "image/jpeg",
                "aGk=",
                640,
                400,
                1_792_133_984_000,
            )),
            DaemonNotification::BrowserCursor(BrowserCursorParams::new(
                BrowserWatchId::new("w1"),
                BrowserCursor::NotAllowed,
            )),
            DaemonNotification::SharedChanged(SharedChangedParams::default()),
        ]
    );
    daemon.await.unwrap();
}

/// Polls `future` once, as a caller does to queue its request.
async fn poll_once<F: Future + Unpin>(future: &mut F) {
    std::future::poll_fn(|context| {
        let _ = std::pin::Pin::new(&mut *future).poll(context);
        std::task::Poll::Ready(())
    })
    .await;
}

// Covers: a request goes out on its future's first poll, so requests go out
// in the order they were first polled, not the order they were made or
// awaited in. A client sending browser input without waiting for answers
// would otherwise have its keys and clicks run out of order.
// Owner: protocol client writes.
#[tokio::test]
async fn requests_go_out_in_the_order_they_were_first_polled() {
    let (client, server) = duplex(64 * 1024);
    let daemon = tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(server);
        let mut reader = MessageReader::new(read);
        accept_hello(&mut reader, &mut write).await;
        let mut sent = Vec::new();
        for _ in 0..3 {
            let request = read_request(&mut reader).await;
            let params: BrowserInputParams =
                serde_json::from_value(request.params.unwrap()).unwrap();
            write_lines(
                &mut write,
                &[json!({"jsonrpc": "2.0", "id": request.id, "result": {}})],
            )
            .await;
            sent.push(params.input);
        }
        sent
    });
    let (client, _notifications, _) = Client::handshake(client, client_hello()).await.unwrap();
    let client = &client;
    let input = |text: &str| {
        let params = BrowserInputParams::new(
            SessionId::new("s"),
            "tab-1",
            BrowserInput::Text { text: text.into() },
        );
        Box::pin(async move { client.request::<BrowserInputMethod>(&params).await })
    };
    let (mut a, mut b, mut c) = (input("a"), input("b"), input("c"));

    poll_once(&mut c).await;
    poll_once(&mut a).await;
    poll_once(&mut b).await;
    let answers = tokio::join!(a, b, c);

    assert!(matches!(answers, (Ok(_), Ok(_), Ok(_))), "{answers:?}");
    let text = |text: &str| BrowserInput::Text { text: text.into() };
    assert_eq!(daemon.await.unwrap(), vec![text("c"), text("a"), text("b")]);
}

/// How a request failed, reduced to what the tests compare.
#[derive(Debug, PartialEq)]
enum Failure {
    Closed,
    Rpc(Option<ErrorCode>),
    Invalid,
}

// Covers: a pending request fails, rather than waiting forever, when the
// daemon closes the connection, rejects a line it could not read (a `null`
// id names no request), or sends a line this client cannot read.
// Owner: protocol client routing.
#[tokio::test]
async fn pending_requests_fail_when_the_daemon_cannot_answer_them() {
    let cases = [
        ("the daemon closes the connection", None, Failure::Closed),
        (
            "the daemon rejects an unreadable line",
            Some(json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": {"code": -32700, "message": "invalid JSON"},
            })),
            Failure::Rpc(Some(ErrorCode::ParseError)),
        ),
        (
            "the daemon sends a notification with the wrong params",
            Some(json!({"jsonrpc": "2.0", "method": SESSION_EVENT, "params": {"session": 1}})),
            Failure::Invalid,
        ),
    ];
    for (name, reply, expected) in cases {
        let (client, server) = duplex(64 * 1024);
        let daemon = tokio::spawn(async move {
            let (read, mut write) = tokio::io::split(server);
            let mut reader = MessageReader::new(read);
            accept_hello(&mut reader, &mut write).await;
            read_request(&mut reader).await;
            let Some(reply) = reply else {
                return;
            };
            write_lines(&mut write, &[reply]).await;
            // Hold the stream open until the client leaves.
            reader.read_line().await.unwrap();
        });
        let (client, _notifications, _) = Client::handshake(client, client_hello()).await.unwrap();

        let failure = match client.request::<Status>(&StatusParams {}).await {
            Err(ClientError::Closed) => Failure::Closed,
            Err(ClientError::Rpc { error, .. }) => Failure::Rpc(error.error_code()),
            Err(ClientError::InvalidMessage(_)) => Failure::Invalid,
            other => panic!("{name}: unexpected outcome {other:?}"),
        };

        assert_eq!(failure, expected, "{name}");
        drop(client);
        daemon.await.unwrap();
    }
}

/// Polls `future` to completion on this thread, outside any Tokio runtime,
/// as a browser's executor runs one. Panics if it takes 10 s, which only a
/// future that never ends does here: these finish in milliseconds.
fn block_on_without_tokio<F: Future>(future: F) -> F::Output {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    struct Unpark(std::thread::Thread);
    impl std::task::Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = std::task::Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = std::task::Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        if let std::task::Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        // timing-ok: the 10 s tripwire of a helper that polls a future to its end.
        assert!(!left.is_zero(), "the future didn't finish within 10 s");
        std::thread::park_timeout(left);
    }
}

// Covers: a client whose caller runs its I/O, with no Tokio runtime to spawn
// on, handshakes and gets its answers, and the I/O ends once the client is
// dropped and the daemon closes.
// Owner: protocol client handshake.
#[test]
fn handshake_with_io_runs_on_the_callers_executor() {
    let (client, server) = duplex(64 * 1024);
    let (handshake, io) = Client::handshake_with_io(client, client_hello());
    let daemon = async move {
        let (read, mut write) = tokio::io::split(server);
        let mut reader = MessageReader::new(read);
        accept_hello(&mut reader, &mut write).await;
        let status = read_request(&mut reader).await;
        let result = serde_json::to_value(fake_status()).unwrap();
        write_lines(
            &mut write,
            &[json!({"jsonrpc": "2.0", "id": status.id, "result": result})],
        )
        .await;
        // Wait for the client to leave, then close.
        assert_eq!(reader.read_line().await.unwrap(), None);
    };
    let frontend = async move {
        let (client, _notifications, _) = handshake.await.unwrap();
        client.request::<Status>(&StatusParams {}).await.unwrap()
    };

    let ((), (), status) = block_on_without_tokio(async { tokio::join!(io, daemon, frontend) });

    assert_eq!(status, fake_status());
}

// Covers: a caller that drops the connection's I/O while a request it sent
// awaits its answer gets `Closed`, rather than waiting forever, as a browser
// tab that drops a connection's task on reconnect does.
// Owner: protocol client routing.
#[test]
fn dropping_the_io_fails_requests_already_sent() {
    let (client, server) = duplex(64 * 1024);
    let (handshake, io) = Client::handshake_with_io(client, client_hello());
    let (read, mut write) = tokio::io::split(server);
    let mut reader = MessageReader::new(read);

    let outcome = block_on_without_tokio(async move {
        // Boxed, so `drop` drops the I/O itself.
        let mut io = Box::pin(io);
        let (client, _notifications) = tokio::select! {
            biased;
            (connected, ()) = async {
                tokio::join!(handshake, accept_hello(&mut reader, &mut write))
            } => {
                let (client, notifications, _) = connected.unwrap();
                (client, notifications)
            }
            () = &mut io => panic!("the I/O ended before the handshake"),
        };
        let mut status = std::pin::pin!(client.request::<Status>(&StatusParams {}));
        tokio::select! {
            biased;
            _ = read_request(&mut reader) => {}
            _ = &mut status => panic!("an answer the daemon never sent"),
            () = &mut io => panic!("the I/O ended while the request went out"),
        }
        drop(io);
        status.await
    });

    assert!(
        matches!(outcome, Err(ClientError::Closed)),
        "expected Closed, got {outcome:?}"
    );
}

// Covers: a connection-wide error must not consume a late begin, and an
// unrecognizable handle must not start any file reads. Owner: client reader.
#[cfg(not(target_family = "wasm"))]
#[tokio::test]
async fn upload_observes_correlated_begin_even_after_a_null_id_error() {
    struct Unopened;
    impl crate::UploadSource for Unopened {
        type Reader = tokio::io::Empty;
        fn descriptor(&self) -> UploadFile {
            UploadFile {
                bytes: 0,
                extension: None,
            }
        }
        fn name(&self) -> Option<&str> {
            Some("coast-guide.pdf")
        }
        async fn open(self) -> std::io::Result<Self::Reader> {
            panic!("opened after failed begin")
        }
    }
    let (stream, server) = duplex(64 * 1024);
    let daemon = tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(server);
        let mut reader = MessageReader::new(read);
        accept_hello(&mut reader, &mut write).await;
        let id = "01234567-89ab-cdef-0123-456789abcdef";
        let first = read_request(&mut reader).await;
        // This daemon advertises uploads but refuses unknown fields.
        serde_json::from_value::<UploadBeginParams>(first.params.unwrap()).unwrap();
        write_lines(
            &mut write,
            &[json!({"jsonrpc":"2.0","id":first.id,"result":[id,1]})],
        )
        .await;
        let second = read_request(&mut reader).await;
        write_lines(&mut write, &[
            json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"invalid request"}}),
            json!({"jsonrpc":"2.0","id":second.id,"result":{"upload":id,"max_chunk_bytes":1}}),
            json!({"jsonrpc":"2.0","method":"test/after_begin"}),
        ]).await;
        let abort = read_request(&mut reader).await;
        assert_eq!(abort.method, HOST_UPLOAD_ABORT);
        assert_eq!(abort.params, Some(json!({"upload":id})));
    });
    let (mut client, mut notifications, _) =
        Client::handshake(stream, client_hello()).await.unwrap();
    client.features.insert(DaemonFeature::SessionUploads);
    let upload = || {
        client.upload_attachments(
            SessionId::new("s"),
            vec![Unopened],
            std::future::pending(),
            |_| {},
        )
    };
    assert!(matches!(
        upload().await,
        Err(crate::UploadError::InvalidResponse)
    ));
    assert!(matches!(
        upload().await,
        Err(crate::UploadError::Rejected(_))
    ));
    // The reader has now seen the late answer. Close the sender so the
    // fake daemon sees EOF instead of waiting forever if no abort was sent.
    assert!(notifications.recv().await.is_some());
    drop(client);
    daemon.await.unwrap();
}

// Covers: cancelling at progress must not leave an extra write on the wire.
// Owner: native client request ordering.
#[cfg(not(target_family = "wasm"))]
#[tokio::test]
async fn upload_cancel_from_progress_precedes_the_next_ready_chunk() {
    struct Ready;
    impl crate::UploadSource for Ready {
        type Reader = &'static [u8];
        fn descriptor(&self) -> UploadFile {
            UploadFile {
                bytes: 3,
                extension: None,
            }
        }
        async fn open(self) -> std::io::Result<Self::Reader> {
            Ok(&[1, 2, 3])
        }
    }
    for stop in [0, 2] {
        let (stream, server) = duplex(64 * 1024);
        let daemon = tokio::spawn(async move {
            let (read, mut write) = tokio::io::split(server);
            let mut reader = MessageReader::new(read);
            accept_hello(&mut reader, &mut write).await;
            let begin = read_request(&mut reader).await;
            write_lines(&mut write,&[json!({"jsonrpc":"2.0","id":begin.id,"result":{"upload":"01234567-89ab-cdef-0123-456789abcdef","max_chunk_bytes":2}})]).await;
            if stop != 0 {
                let chunk = read_request(&mut reader).await;
                assert_eq!(chunk.method, HOST_UPLOAD_WRITE);
                write_lines(
                    &mut write,
                    &[json!({"jsonrpc":"2.0","id":chunk.id,"result":{"next_offset":stop}})],
                )
                .await;
            }
            assert_eq!(read_request(&mut reader).await.method, HOST_UPLOAD_ABORT);
        });
        let (mut client, _, _) = Client::handshake(stream, client_hello()).await.unwrap();
        client.features.insert(DaemonFeature::SessionUploads);
        let cancel = tokio::sync::Notify::new();
        let result = client
            .upload_attachments(
                SessionId::new("s"),
                vec![Ready],
                cancel.notified(),
                |progress| {
                    if progress.acknowledged == stop {
                        cancel.notify_one();
                    }
                },
            )
            .await;
        assert!(matches!(result, Err(crate::UploadError::Cancelled)));
        drop(client);
        daemon.await.unwrap();
    }
}
