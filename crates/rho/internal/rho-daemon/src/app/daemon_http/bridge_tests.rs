use std::{collections::BTreeSet, future::Future, time::Duration};

use pretty_assertions::assert_eq;
use rho_protocol::{DaemonId, DaemonIdentity, MAX_LINE_BYTES};
use serde_json::{json, Map, Value};

use futures_util::{SinkExt, StreamExt};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt},
    time::Instant,
};
use tokio_tungstenite::{
    tungstenite::{
        protocol::{
            frame::{coding::CloseCode, CloseFrame},
            Role,
        },
        Message as WsMessage,
    },
    WebSocketStream,
};

use crate::app::server_log::ServerLog;
use rho_daemon_link::daemon::Opener;

use super::{
    close_frame, prepare_daemon_line, relay_websocket, Flow, Relayed as Relay, TooLarge,
    CUT_OFF_CLOSE, CUT_OFF_DRAIN, DRAIN_WRITE, ENVIRONMENT_METHODS, IDLE_TIMEOUT,
};

/// The opener of a device's WebSocket.
fn phone() -> Opener {
    Opener::Device("phone".to_owned(), "gen".to_owned())
}

/// A linked machine's daemon id, and one a client forges.
const MAC: &str = "6f1c2a9e-4d0b-4b8e-9a51-0c77e3a2b41d";
const DECOY: &str = "9d8c7b6a-5f4e-4d3c-8b2a-1f0e9d8c7b6a";

fn sample_host_env() -> Map<String, Value> {
    Map::from_iter([
        ("PATH".to_owned(), json!("/usr/local/bin:/usr/bin")),
        ("HOME".to_owned(), json!("/home/host")),
    ])
}

/// `line` without its trailing `\n`, which must be its only newline.
fn one_line(mut line: Vec<u8>) -> Vec<u8> {
    assert_eq!(line.pop(), Some(b'\n'));
    assert!(!line.contains(&b'\n') && !line.contains(&b'\r'));
    line
}

// Covers: incoming WebSocket text frames are compacted to one NDJSON line,
// environment-bearing methods inherit host_env with client overrides, malformed
// non-object environment values pass through for daemon validation, and raw
// newlines in invalid JSON cannot smuggle a second JSON-RPC line.
// Owner: daemon_http::bridge.
#[test]
fn prepare_daemon_line_compacts_overlays_env_and_prevents_smuggling() {
    let host_env = sample_host_env();
    let host_env = Relay {
        log: ServerLog::Stderr("test"),
        host_env: &host_env,
        opener: &phone(),
        flow: Flow::Asks,
    };

    // 1. Omitted environment on rho/session/new gets host_env.
    let line = prepare_daemon_line(
        r#"{"jsonrpc":"2.0","id":1,"method":"rho/session/new","params":{"cwd":"/tmp"}}"#,
        &host_env,
    )
    .unwrap();
    let parsed: Value = serde_json::from_slice(&one_line(line.bytes)).unwrap();
    assert_eq!(
        parsed,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "rho/session/new",
            "params": {
                "cwd": "/tmp",
                "environment": {
                    "HOME": "/home/host",
                    "PATH": "/usr/local/bin:/usr/bin"
                }
            }
        })
    );

    // 2. Client environment overlays host_env (client wins on collision).
    let line = prepare_daemon_line(
        r#"{"jsonrpc":"2.0","id":2,"method":"rho/session/prompt","params":{"session":"s1","content":[],"environment":{"PATH":"/custom/bin","EXTRA":"1"}}}"#,
        &host_env,
    )
    .unwrap();
    let parsed: Value = serde_json::from_slice(&line.bytes).unwrap();
    assert_eq!(
        parsed["params"]["environment"],
        json!({
            "HOME": "/home/host",
            "PATH": "/custom/bin",
            "EXTRA": "1"
        })
    );

    // 3. Non-object environment stays untouched so the daemon returns InvalidParams.
    let line = prepare_daemon_line(
        r#"{"jsonrpc":"2.0","id":3,"method":"rho/auth/list","params":{"environment":"bad"}}"#,
        &host_env,
    )
    .unwrap();
    let parsed: Value = serde_json::from_slice(&line.bytes).unwrap();
    assert_eq!(parsed["params"]["environment"], json!("bad"));

    // 4. Pretty-printed non-environment method compacts to one line without
    // injecting an environment field.
    let pretty = "{\n  \"jsonrpc\": \"2.0\",\n  \"id\": 4,\n  \"method\": \"rho/daemon/status\",\n  \"params\": {}\n}";
    let line = prepare_daemon_line(pretty, &host_env).unwrap();
    let parsed: Value = serde_json::from_slice(&one_line(line.bytes)).unwrap();
    assert_eq!(parsed["params"], json!({}));

    // 5. Invalid JSON with embedded newline stays one single line (no smuggling).
    let smuggled = "not json\n{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"rho/daemon/stop\"}";
    one_line(prepare_daemon_line(smuggled, &host_env).unwrap().bytes);

    // 6. Oversized frame is rejected before reaching the daemon.
    let huge = "x".repeat(MAX_LINE_BYTES + 1);
    assert_eq!(
        prepare_daemon_line(&huge, &host_env),
        Err(TooLarge {
            bytes: MAX_LINE_BYTES + 1
        })
    );
}

// Covers: the daemon hears only the bridge's word for who opened a
// connection: a device's hello carries its token as `bridge_device`, and a
// linked machine's carries `bridge_peer` as an agent's with no capability,
// each replacing whatever the client sent of both, while a request that
// is not a hello keeps the fields as sent.
// Owner: daemon_http::bridge.
#[test]
fn a_hello_carries_the_bridges_opener_never_the_clients() {
    let env = Map::new();
    let phone = phone();
    let mac = Opener::Machine(DaemonIdentity::new(DaemonId::new(MAC).unwrap(), "mac"));
    let sent = |frame: Value, opener: &Opener| -> Value {
        let relayed = Relay {
            log: ServerLog::Stderr("test"),
            host_env: &env,
            opener,
            flow: Flow::Asks,
        };
        let line = prepare_daemon_line(&frame.to_string(), &relayed).unwrap();
        let sent: Value = serde_json::from_slice(&one_line(line.bytes)).unwrap();
        sent["params"].clone()
    };
    let hello =
        |params: Value| json!({"jsonrpc": "2.0", "id": 1, "method": "rho/hello", "params": params});
    let forged = json!({
        "role": "frontend",
        "capabilities": ["answer"],
        "bridge_device": "victim", "bridge_generation":"forged",
        "bridge_peer": {"id": DECOY, "name": "victim"},
    });
    let other = json!({"jsonrpc": "2.0", "id": 2, "method": "rho/daemon/status", "params": {"bridge_device": "x"}});
    assert_eq!(
        [
            sent(hello(forged.clone()), &phone),
            sent(hello(forged), &mac),
            sent(hello(json!(["not", "an", "object"])), &phone),
            sent(other, &mac),
        ],
        [
            json!({"role": "frontend", "capabilities": ["answer"], "bridge_device": "phone", "bridge_generation":"gen"}),
            json!({"role": "agent", "capabilities": [], "bridge_peer": {"id": MAC, "name": "mac"}}),
            json!({"bridge_device": "phone", "bridge_generation":"gen"}),
            json!({"bridge_device": "x"}),
        ]
    );
}

// Covers: a linked machine's request runs with this machine's environment
// alone, whatever environment it sent, so it cannot bring its own project
// trust or credentials, while a device's entries still overlay it.
// Owner: daemon_http::bridge.
#[test]
fn a_linked_machines_environment_is_this_machines() {
    let host_env = sample_host_env();
    let mac = Opener::Machine(DaemonIdentity::new(DaemonId::new(MAC).unwrap(), "mac"));
    let phone = phone();
    let sent = |opener: &Opener, environment: Value| -> Value {
        let relayed = Relay {
            log: ServerLog::Stderr("test"),
            host_env: &host_env,
            opener,
            flow: Flow::Asks,
        };
        let frame = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "rho/session/new",
            "params": {"cwd": "/tmp", "environment": environment},
        });
        let line = prepare_daemon_line(&frame.to_string(), &relayed).unwrap();
        let sent: Value = serde_json::from_slice(&one_line(line.bytes)).unwrap();
        sent["params"]["environment"].clone()
    };
    let mut overlaid = host_env.clone();
    overlaid.insert("HOME".to_owned(), json!("/elsewhere"));
    assert_eq!(
        [
            sent(&mac, json!({"HOME": "/elsewhere"})),
            sent(&mac, json!("not an object")),
            sent(&phone, json!({"HOME": "/elsewhere"})),
        ],
        [
            Value::Object(host_env.clone()),
            Value::Object(host_env.clone()),
            Value::Object(overlaid),
        ]
    );
}

// Covers: the bridge overlays the host environment on exactly the methods
// whose params carry `environment`, so a method that gains one cannot
// silently miss the overlay.
// Owner: daemon_http::bridge.
#[test]
fn environment_methods_are_the_methods_whose_params_carry_an_environment() {
    let schema = rho_protocol::schema::document();
    let definitions = &schema["$defs"];
    let carrying: BTreeSet<&str> = schema["methods"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(_, method)| {
            let params = method["params"]["$ref"]
                .as_str()
                .and_then(|reference| reference.rsplit('/').next())
                .map_or(&Value::Null, |name| &definitions[name]);
            params["properties"].get("environment").is_some()
        })
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(carrying, BTreeSet::from(ENVIRONMENT_METHODS));
}

/// `line` as one client text frame, which must be masked; a zero mask
/// leaves the payload as is.
fn masked_text_frame(line: &[u8]) -> Vec<u8> {
    let length = u8::try_from(line.len()).ok().filter(|length| *length < 126);
    let mut frame = vec![0x81, 0x80 | length.expect("a one-byte length"), 0, 0, 0, 0];
    frame.extend_from_slice(line);
    frame
}

// Covers: a client is alive while any of its bytes arrive, so one frame
// trickling in slower than IDLE_TIMEOUT (a large message on a slow uplink)
// reaches the daemon whole, and a client that then sends nothing is dropped
// IDLE_TIMEOUT after its last byte.
// Owner: daemon_http::bridge.
#[tokio::test(start_paused = true)]
async fn a_client_lives_while_its_bytes_arrive_and_goes_once_silent() {
    let (mut client, socket) = tokio::io::duplex(64 * 1024);
    let (mut daemon, daemon_side) = tokio::io::duplex(64 * 1024);
    let relay = tokio::spawn(async move {
        let (draining, cut_off) = (std::future::pending(), std::future::pending());
        let empty = Map::new();
        let relayed = Relay {
            log: ServerLog::Stderr("test"),
            host_env: &empty,
            opener: &phone(),
            flow: Flow::Asks,
        };
        relay_websocket(socket, daemon_side, &relayed, draining, cut_off).await;
    });
    let line = br#"{"jsonrpc":"2.0","id":1,"method":"rho/daemon/status"}"#;

    for (at, byte) in masked_text_frame(line).into_iter().enumerate() {
        if at > 0 {
            tokio::time::sleep(IDLE_TIMEOUT * 3 / 4).await;
        }
        client.write_all(&[byte]).await.unwrap();
    }
    let mut forwarded = vec![0; line.len() + 1];
    daemon.read_exact(&mut forwarded).await.unwrap();
    assert_eq!(forwarded, [&line[..], b"\n"].concat());

    let quiet = Instant::now();
    let mut after = Vec::new();
    daemon.read_to_end(&mut after).await.unwrap();
    assert_eq!(after, b"");
    assert_eq!(quiet.elapsed(), IDLE_TIMEOUT);
    relay.await.unwrap();
}

// Covers: a client that sends nothing but takes what the bridge sends it,
// slower than one frame per IDLE_TIMEOUT (a large message on a slow
// downlink), stays connected to the daemon.
// Owner: daemon_http::bridge.
#[tokio::test(start_paused = true)]
async fn a_client_lives_while_it_takes_a_large_message_slowly() {
    let (mut client, socket) = tokio::io::duplex(4 * 1024);
    let (mut daemon, daemon_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let (draining, cut_off) = (std::future::pending(), std::future::pending());
        let empty = Map::new();
        let relayed = Relay {
            log: ServerLog::Stderr("test"),
            host_env: &empty,
            opener: &phone(),
            flow: Flow::Asks,
        };
        relay_websocket(socket, daemon_side, &relayed, draining, cut_off).await;
    });
    let message = format!(r#"{{"pad":"{}"}}"#, "x".repeat(64 * 1024));
    daemon.write_all(message.as_bytes()).await.unwrap();
    daemon.write_all(b"\n").await.unwrap();

    let mut taken = 0;
    while taken < message.len() {
        tokio::time::sleep(IDLE_TIMEOUT * 3 / 4).await;
        let mut chunk = [0; 4 * 1024];
        taken += client.read(&mut chunk).await.unwrap();
    }

    // Still connected, though taking it took far longer than IDLE_TIMEOUT:
    // the daemon's side is open, with nothing to read.
    let mut byte = [0; 1];
    let read = tokio::time::timeout(Duration::from_secs(1), daemon.read(&mut byte)).await;
    assert!(
        read.is_err(),
        "the bridge closed the daemon connection: {read:?}"
    );
}

/// A relay of `client` to `daemon` by a phone, until `draining` or `cut_off`.
fn relaying(
    client: tokio::io::DuplexStream,
    daemon: tokio::io::DuplexStream,
    draining: impl Future<Output = ()> + Send + 'static,
    cut_off: impl Future<Output = CloseFrame> + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let empty = Map::new();
        let relayed = Relay {
            host_env: &empty,
            opener: &phone(),
            flow: Flow::Asks,
            log: ServerLog::Stderr("test"),
        };
        relay_websocket(client, daemon, &relayed, draining, cut_off).await;
    })
}

/// A request larger than the pipe to the daemon, so that forwarding it waits
/// for the daemon.
fn long_request() -> String {
    json!({"jsonrpc": "2.0", "id": 1, "method": "x", "params": {"pad": "x".repeat(4096)}})
        .to_string()
}

// Covers: revoking a client's token ends its connection although the daemon
// reads no request of its: a client that reads gets the close, and one that
// takes nothing is gone all the same.
// Owner: daemon_http::bridge.
#[tokio::test(start_paused = true)]
async fn a_revoked_client_goes_while_the_daemon_reads_no_requests() {
    for reads in [true, false] {
        let (client, socket) = tokio::io::duplex(64 * 1024);
        let (mut daemon, daemon_side) = tokio::io::duplex(1024);
        let (revoke, revoked) = tokio::sync::oneshot::channel::<()>();
        let relay = relaying(socket, daemon_side, std::future::pending(), async move {
            let _ = revoked.await;
            close_frame(CloseCode::Policy, "revoked".to_owned())
        });
        let mut client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
        client.send(WsMessage::text(long_request())).await.unwrap();
        // The daemon took the first byte and no more, and, for a client that
        // takes nothing, answers more than fits on the way to it.
        daemon.read_u8().await.unwrap();
        let (_unread, mut answers) = tokio::io::split(daemon);
        let answering = tokio::spawn(async move {
            while !reads && answers.write_all(b"{\"id\":0}\n").await.is_ok() {}
        });
        // timing-ok: the clock is paused, so everything has come to a stop.
        tokio::time::sleep(Duration::from_millis(1)).await;

        revoke.send(()).unwrap();
        let asked = Instant::now();
        if reads {
            let close = loop {
                match client.next().await {
                    Some(Ok(WsMessage::Close(frame))) => break frame.map(|frame| frame.code),
                    Some(Ok(_)) => {}
                    other => panic!("no close: {other:?}"),
                }
            };
            assert_eq!(close, Some(CloseCode::Policy));
        }
        relay.await.unwrap();
        assert!(
            asked.elapsed() <= CUT_OFF_DRAIN + CUT_OFF_CLOSE,
            "{:?}",
            asked.elapsed()
        );
        answering.await.unwrap();
    }
}

// Covers: a client that answers pings stays connected however long the
// daemon reads no requests, and its requests arrive once it does; one that
// takes nothing meanwhile goes after IDLE_TIMEOUT.
// Owner: daemon_http::bridge.
#[tokio::test(start_paused = true)]
async fn only_a_client_that_takes_nothing_goes_while_the_daemon_reads_no_requests() {
    let (client, socket) = tokio::io::duplex(64 * 1024);
    let (mut daemon, daemon_side) = tokio::io::duplex(1024);
    let _relay = relaying(
        socket,
        daemon_side,
        std::future::pending(),
        std::future::pending(),
    );
    let mut client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
    let request = long_request();
    for _ in 0..2 {
        client.send(WsMessage::text(request.clone())).await.unwrap();
    }
    // Reading is what answers the pings.
    let (answered, answer) = tokio::sync::oneshot::channel();
    let reading = tokio::spawn(async move {
        let mut answered = Some(answered);
        while let Some(Ok(message)) = client.next().await {
            if let WsMessage::Text(text) = message {
                answered.take().unwrap().send(text.len()).unwrap();
            }
        }
    });
    tokio::time::sleep(IDLE_TIMEOUT * 3).await;
    // The first write to it that has to wait for room, after far longer than
    // IDLE_TIMEOUT in which nobody listened to it.
    let large = "x".repeat(256 * 1024);
    daemon.write_all(&sent(large.as_bytes())).await.unwrap();
    assert_eq!(answer.await.unwrap(), large.len());
    let mut arrived = vec![0; 2 * (request.len() + 1)];
    daemon.read_exact(&mut arrived).await.unwrap();
    assert_eq!(arrived, sent(request.as_bytes()).repeat(2));
    let more = tokio::time::timeout(IDLE_TIMEOUT * 3, daemon.read_u8()).await;
    assert!(more.is_err(), "the healthy client was dropped: {more:?}");
    reading.abort();

    let (client, socket) = tokio::io::duplex(1024);
    let (daemon, daemon_side) = tokio::io::duplex(1024);
    let relay = relaying(
        socket,
        daemon_side,
        std::future::pending(),
        std::future::pending(),
    );
    let mut client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
    let (_unread, mut answers) = tokio::io::split(daemon);
    tokio::spawn(async move { while answers.write_all(b"{\"id\":0}\n").await.is_ok() {} });
    client.send(WsMessage::text(request)).await.unwrap();
    let quiet = Instant::now();
    relay.await.unwrap();
    assert_eq!(quiet.elapsed(), IDLE_TIMEOUT);
}

// Covers: a bridge that drains while a request is on its way to the daemon
// delivers it whole to a daemon that reads, and does not wait for one that
// does not.
// Owner: daemon_http::bridge.
#[tokio::test(start_paused = true)]
async fn a_drain_delivers_the_request_on_its_way_unless_the_daemon_reads_none() {
    for reads in [true, false] {
        let (client, socket) = tokio::io::duplex(64 * 1024);
        let (mut daemon, daemon_side) = tokio::io::duplex(1024);
        let (drain, draining) = tokio::sync::oneshot::channel::<()>();
        let draining = async move {
            let _ = draining.await;
        };
        let relay = relaying(socket, daemon_side, draining, std::future::pending());
        let mut client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
        let request = long_request();
        client.send(WsMessage::text(request.clone())).await.unwrap();
        let mut arrived = vec![daemon.read_u8().await.unwrap()];

        drain.send(()).unwrap();
        // timing-ok: the clock is paused, so the relay has seen the drain.
        let waits = if reads { Duration::ZERO } else { DRAIN_WRITE };
        tokio::time::sleep(waits + Duration::from_millis(1)).await;
        // The end comes once the bridge gave up or delivered it.
        daemon.read_to_end(&mut arrived).await.unwrap();
        let whole = sent(request.as_bytes());
        assert_eq!(arrived == whole, reads, "{} bytes arrived", arrived.len());
        drop(daemon);
        let close = loop {
            match client.next().await {
                Some(Ok(WsMessage::Close(frame))) => break frame.map(|frame| frame.code),
                Some(Ok(_)) => {}
                other => panic!("no close: {other:?}"),
            }
        };
        assert_eq!(close, Some(CloseCode::Away));
        relay.await.unwrap();
    }
}

/// A `rho/hello` with `id`, offering zstd.
fn offering_hello(id: i64) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "rho/hello",
        "params": {"protocol": {"major": 0, "minor": 1}, "compression": ["zstd"]},
    })
}

/// The daemon's success answer to request `id`, naming `codec` if any.
fn answer(id: i64, codec: Option<&str>) -> Vec<u8> {
    let mut result = json!({"protocol": {"major": 0, "minor": 1}});
    if let Some(codec) = codec {
        result["compression"] = json!(codec);
    }
    json!({"jsonrpc": "2.0", "id": id, "result": result})
        .to_string()
        .into_bytes()
}

/// `line` and its newline.
fn sent(line: &[u8]) -> Vec<u8> {
    [line, b"\n"].concat()
}

// Covers: requests reach the daemon whole, compression offers included; only
// the daemon's answer to a forwarded hello, in order, naming a codec switches
// what follows to binary frames that join into exactly the bytes it sent,
// including bytes that arrived with the answer; an answer naming none, an
// error answer, or another request's answer keeps text frames; and the
// daemon closing ends either mode with `Normal`.
// Owner: daemon_http::bridge.
#[tokio::test]
async fn only_a_hello_answer_naming_a_codec_relays_the_rest_as_binary_frames() {
    struct Case {
        name: &'static str,
        requests: Vec<Value>,
        /// What the daemon sends, one write each.
        writes: Vec<Vec<u8>>,
        relayed: Vec<Relayed>,
    }
    let stream = vec![0x28, 0xb5, 0x2f, 0xfd, 0xff, b'\n', 0x00];
    let line = br#"{"jsonrpc":"2.0","method":"rho/job/changed","params":{}}"#.to_vec();
    let refused = br#"{"jsonrpc":"2.0","id":7,"error":{"code":-32000,"message":"no"}}"#.to_vec();
    let status = json!({"jsonrpc": "2.0", "id": 8, "method": "rho/daemon/status"});
    let cases = [
        Case {
            name: "a codec named",
            requests: vec![offering_hello(7)],
            writes: vec![
                [sent(&answer(7, Some("zstd"))), stream.clone()].concat(),
                stream.clone(),
            ],
            relayed: vec![
                Relayed::Text(answer(7, Some("zstd"))),
                Relayed::Binary([&stream[..], &stream[..]].concat()),
            ],
        },
        Case {
            name: "no codec named",
            requests: vec![offering_hello(7)],
            writes: vec![[sent(&answer(7, None)), sent(&line)].concat()],
            relayed: vec![Relayed::Text(answer(7, None)), Relayed::Text(line.clone())],
        },
        Case {
            name: "another request's answer",
            requests: vec![offering_hello(7), status],
            writes: vec![[sent(&answer(8, Some("zstd"))), sent(&line)].concat()],
            relayed: vec![
                Relayed::Text(answer(8, Some("zstd"))),
                Relayed::Text(line.clone()),
            ],
        },
        Case {
            name: "an error answer, then a retry",
            requests: vec![offering_hello(7), offering_hello(8)],
            writes: vec![[
                sent(&refused),
                sent(&answer(8, Some("zstd"))),
                stream.clone(),
            ]
            .concat()],
            relayed: vec![
                Relayed::Text(refused.clone()),
                Relayed::Text(answer(8, Some("zstd"))),
                Relayed::Binary(stream.clone()),
            ],
        },
    ];
    for case in cases {
        let (client, socket) = tokio::io::duplex(64 * 1024);
        let (daemon, daemon_side) = tokio::io::duplex(64 * 1024);
        let relay = tokio::spawn(async move {
            let (draining, cut_off) = (std::future::pending(), std::future::pending());
            let empty = Map::new();
            let relayed = Relay {
                log: ServerLog::Stderr("test"),
                host_env: &empty,
                opener: &phone(),
                flow: Flow::Asks,
            };
            relay_websocket(socket, daemon_side, &relayed, draining, cut_off).await;
        });
        let mut client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
        for request in &case.requests {
            client
                .send(WsMessage::text(request.to_string()))
                .await
                .unwrap();
        }
        let mut daemon = tokio::io::BufReader::new(daemon);
        for request in &case.requests {
            let mut forwarded = String::new();
            daemon.read_line(&mut forwarded).await.unwrap();
            let forwarded: Value = serde_json::from_str(&forwarded).unwrap();
            // As sent, but for the device the bridge names on a hello.
            let mut expected = request.clone();
            if expected["method"] == "rho/hello" {
                expected["params"]["bridge_device"] = json!("phone");
                expected["params"]["bridge_generation"] = json!("gen");
            }
            assert_eq!(forwarded, expected, "{}", case.name);
        }
        for write in &case.writes {
            daemon.get_mut().write_all(write).await.unwrap();
        }
        drop(daemon);

        let mut relayed = Vec::new();
        let mut close = None;
        while let Some(Ok(message)) = client.next().await {
            match (message, relayed.last_mut()) {
                (WsMessage::Text(text), _) => relayed.push(Relayed::Text(text.as_bytes().to_vec())),
                (WsMessage::Binary(payload), Some(Relayed::Binary(joined))) => {
                    joined.extend_from_slice(&payload);
                }
                (WsMessage::Binary(payload), _) => relayed.push(Relayed::Binary(payload.to_vec())),
                (WsMessage::Close(frame), _) => {
                    close = frame.map(|frame| frame.code);
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(relayed, case.relayed, "{}", case.name);
        assert_eq!(close, Some(CloseCode::Normal), "{}", case.name);
        relay.await.unwrap();
    }
}

/// What the client got: a text frame, or consecutive binary frames joined.
#[derive(Debug, PartialEq, Eq)]
enum Relayed {
    Text(Vec<u8>),
    Binary(Vec<u8>),
}

// Covers: a WebSocket cut off, as when its token was revoked, stops
// relaying the client's requests at once but still gets the daemon's
// answers to those it sent, then the cut-off's close; a daemon that never
// finishes answering holds the close back at most CUT_OFF_DRAIN.
// Owner: daemon_http::bridge.
#[tokio::test(start_paused = true)]
async fn a_cut_off_websocket_gets_its_answers_then_the_close() {
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": "rho/daemon/status"});
    let answer = br#"{"jsonrpc":"2.0","id":1,"result":{}}"#.to_vec();
    for daemon_finishes in [true, false] {
        let (client, socket) = tokio::io::duplex(64 * 1024);
        let (daemon, daemon_side) = tokio::io::duplex(64 * 1024);
        let (cut, cut_off) = tokio::sync::oneshot::channel::<()>();
        let relay = tokio::spawn(async move {
            let empty = Map::new();
            let relayed = Relay {
                log: ServerLog::Stderr("test"),
                host_env: &empty,
                opener: &phone(),
                flow: Flow::Asks,
            };
            let cut_off = async move {
                let _ = cut_off.await;
                close_frame(CloseCode::Policy, "the bearer token was revoked".to_owned())
            };
            relay_websocket(
                socket,
                daemon_side,
                &relayed,
                std::future::pending(),
                cut_off,
            )
            .await;
        });
        let mut client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
        client
            .send(WsMessage::text(request.to_string()))
            .await
            .unwrap();
        let mut daemon = tokio::io::BufReader::new(daemon);
        let mut forwarded = String::new();
        daemon.read_line(&mut forwarded).await.unwrap();

        cut.send(()).unwrap();
        let cut_at = Instant::now();
        // The bridge stops sending once cut off, so the daemon reads the end.
        let mut rest = String::new();
        assert_eq!(daemon.read_line(&mut rest).await.unwrap(), 0);
        daemon.get_mut().write_all(&sent(&answer)).await.unwrap();
        let _still_answering = if daemon_finishes {
            drop(daemon);
            None
        } else {
            Some(daemon)
        };

        let mut texts = Vec::new();
        let close = loop {
            match client.next().await {
                Some(Ok(WsMessage::Text(text))) => texts.push(text.as_bytes().to_vec()),
                Some(Ok(WsMessage::Close(frame))) => break frame.map(|frame| frame.code),
                Some(Ok(_)) => {}
                other => panic!("expected a close, got {other:?}"),
            }
        };
        let held = if daemon_finishes {
            Duration::ZERO
        } else {
            CUT_OFF_DRAIN
        };
        assert_eq!(
            (texts, close, cut_at.elapsed()),
            (vec![answer.clone()], Some(CloseCode::Policy), held),
            "daemon finishes: {daemon_finishes}"
        );
        relay.await.unwrap();
    }
}
