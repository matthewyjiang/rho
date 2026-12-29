use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use pretty_assertions::assert_eq;
use rho_protocol::SecretValue;
use serde_json::{json, Value};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpListener,
};
use tokio_tungstenite::tungstenite::protocol::CloseFrame;

use super::{super::Hosts, greet, next, Api, Ended, Next, Session, WsMessage};

/// What stays to be resumed after `frames`, as `session` and `seq`, and why
/// the connection ended, if it did.
fn after(frames: &[WsMessage]) -> (Option<(String, u64)>, Option<Ended>) {
    let api = Api::new(
        Hosts::discord(),
        SecretValue::new("fake"),
        crate::web_client::upgrade_builder,
        "test",
    )
    .unwrap();
    let mut session: Option<Session> = None;
    let mut ended = None;
    for frame in frames {
        if let Next::End(why) = next(Some(Ok(frame.clone())), &api, &mut session, &mut |_| {}) {
            ended = Some(why);
        }
    }
    (session.map(|session| (session.id, session.seq)), ended)
}

fn frame(frame: &Value) -> WsMessage {
    WsMessage::text(frame.to_string())
}

fn ready(gateway: &str) -> WsMessage {
    let data = json!({ "session_id": "s", "resume_gateway_url": gateway });
    frame(&json!({ "op": 0, "t": "READY", "s": 1, "d": data }))
}

fn close(code: u16) -> WsMessage {
    WsMessage::Close(Some(CloseFrame {
        code: code.into(),
        reason: "".into(),
    }))
}

// Covers: a lost session resumed forever, a good one thrown away, and the
// token sent to a host that isn't Discord's to resume
// Owner: pure unit
#[test]
fn only_a_session_discord_still_has_is_resumed() {
    let ours = ready("wss://gateway-us-east1-b.discord.gg");
    let event = frame(&json!({ "op": 0, "t": "TYPING_START", "s": 7, "d": {} }));
    let kept = Some(("s".to_owned(), 7));
    for (what, last, session) in [
        (
            "it asks to connect again",
            frame(&json!({ "op": 7 })),
            kept.clone(),
        ),
        (
            "a session it can go on with",
            frame(&json!({ "op": 9, "d": true })),
            kept.clone(),
        ),
        (
            "a session that is gone",
            frame(&json!({ "op": 9, "d": false })),
            None,
        ),
        ("an unknown error", close(4000), kept),
        ("a session that timed out", close(4009), None),
    ] {
        let (left, ended) = after(&[ours.clone(), event.clone(), last]);
        assert_eq!(left, session, "{what}");
        assert!(matches!(ended, Some(Ended::Lost(_))), "{what}");
    }
    let elsewhere = ready("wss://gateway.example.com");
    assert_eq!(after(&[elsewhere]), (None, None));
    for code in [4004, 4013] {
        let (_, ended) = after(&[ours.clone(), close(code)]);
        assert!(matches!(ended, Some(Ended::Refused(_))), "{code}");
    }
}

// Covers: a live connection no WebSocket server takes, or one held with
// something that is none
// Owner: transport contract
#[tokio::test]
async fn the_live_connection_is_a_websocket_opened_over_http() {
    let api = Api::new(
        Hosts::discord(),
        SecretValue::new("fake"),
        crate::web_client::upgrade_builder,
        "test",
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());

    let server = async {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        let hello = json!({ "op": 10, "d": { "heartbeat_interval": 41_250 } });
        socket.send(frame(&hello)).await.unwrap();
        socket.next().await.unwrap().unwrap()
    };
    let client = async {
        let (mut socket, beat_every) = greet(&api, &url).await.unwrap();
        socket.send(WsMessage::text("said")).await.unwrap();
        beat_every
    };
    let (heard, beat_every) = tokio::join!(server, client);
    assert_eq!(heard, WsMessage::text("said"));
    assert_eq!(beat_every, Duration::from_millis(41_250));

    let switching = "101 x\r\nconnection: upgrade\r\nupgrade: websocket\r\nsec-websocket-accept: x";
    for answer in ["200 x\r\nconnection: close\r\ncontent-length: 0", switching] {
        let server = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            stream.read_u8().await.unwrap();
            let answer = format!("HTTP/1.1 {answer}\r\n\r\n");
            stream.write_all(answer.as_bytes()).await.unwrap();
            stream
        };
        let (_open, greeted) = tokio::join!(server, greet(&api, &url));
        assert!(greeted.is_err(), "{answer}");
    }
}
