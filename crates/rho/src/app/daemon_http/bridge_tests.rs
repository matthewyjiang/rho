use std::{collections::BTreeSet, time::Duration};

use pretty_assertions::assert_eq;
use rho_protocol::MAX_LINE_BYTES;
use serde_json::{json, Map, Value};

use futures_util::{SinkExt, StreamExt};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::Instant,
};
use tokio_tungstenite::{
    tungstenite::{protocol::Role, Message as WsMessage},
    WebSocketStream,
};

use super::{prepare_daemon_line, relay_websocket, TooLarge, ENVIRONMENT_METHODS, IDLE_TIMEOUT};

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
        relay_websocket(socket, daemon_side, &Map::new(), draining, cut_off).await;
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
        relay_websocket(socket, daemon_side, &Map::new(), draining, cut_off).await;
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

// Covers: a hello offering a codec reaches the daemon whole, and once the
// daemon answers it naming one, what follows reaches the client as binary
// frames that join into exactly the bytes the daemon sent, including bytes
// that arrived with the answer; an answer naming none keeps text frames.
// Owner: daemon_http::bridge.
#[tokio::test]
async fn an_answer_naming_a_codec_relays_the_rest_as_binary_frames() {
    struct Case {
        compression: Option<&'static str>,
        /// What the daemon sends after the answer: the first part in the
        /// same read as the answer, the rest in reads of their own.
        follows: Vec<Vec<u8>>,
        relayed: Relayed,
    }
    let stream = vec![0x28, 0xb5, 0x2f, 0xfd, 0xff, b'\n', 0x00];
    let line = br#"{"jsonrpc":"2.0","method":"rho/job/changed","params":{}}"#.to_vec();
    let cases = [
        Case {
            compression: Some("zstd"),
            follows: vec![stream.clone(), stream.clone()],
            relayed: Relayed::Binary([&stream[..], &stream[..]].concat()),
        },
        Case {
            compression: None,
            follows: vec![[&line[..], b"\n"].concat()],
            relayed: Relayed::Text(line.clone()),
        },
    ];
    for case in cases {
        let (client, socket) = tokio::io::duplex(64 * 1024);
        let (mut daemon, daemon_side) = tokio::io::duplex(64 * 1024);
        let relay = tokio::spawn(async move {
            let (draining, cut_off) = (std::future::pending(), std::future::pending());
            relay_websocket(socket, daemon_side, &Map::new(), draining, cut_off).await;
        });
        let mut client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
        let hello = json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "rho/hello",
            "params": {"protocol": {"major": 0, "minor": 1}, "compression": ["zstd"]},
        });
        client
            .send(WsMessage::text(hello.to_string()))
            .await
            .unwrap();
        let mut forwarded = Vec::new();
        while !forwarded.ends_with(b"\n") {
            forwarded.push(daemon.read_u8().await.unwrap());
        }
        assert_eq!(serde_json::from_slice::<Value>(&forwarded).unwrap(), hello);

        let mut result = json!({"protocol": {"major": 0, "minor": 1}});
        if let Some(codec) = case.compression {
            result["compression"] = json!(codec);
        }
        let answer = json!({"jsonrpc": "2.0", "id": 7, "result": result}).to_string();
        let (first, rest) = case.follows.split_first().unwrap();
        daemon
            .write_all(&[answer.as_bytes(), b"\n", first].concat())
            .await
            .unwrap();
        for part in rest {
            daemon.write_all(part).await.unwrap();
        }
        drop(daemon);

        let mut relayed = Vec::new();
        while let Some(Ok(message)) = client.next().await {
            match (message, relayed.last_mut()) {
                (WsMessage::Text(text), _) => relayed.push(Relayed::Text(text.as_bytes().to_vec())),
                (WsMessage::Binary(payload), Some(Relayed::Binary(joined))) => {
                    joined.extend_from_slice(&payload);
                }
                (WsMessage::Binary(payload), _) => relayed.push(Relayed::Binary(payload.to_vec())),
                (WsMessage::Close(_), _) => break,
                _ => {}
            }
        }
        assert_eq!(relayed, [Relayed::Text(answer.into_bytes()), case.relayed]);
        relay.await.unwrap();
    }
}

/// What the client got: a text frame, or consecutive binary frames joined.
#[derive(Debug, PartialEq, Eq)]
enum Relayed {
    Text(Vec<u8>),
    Binary(Vec<u8>),
}
