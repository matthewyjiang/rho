use std::{sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use serde_json::json;
use tokio::{
    io::{duplex, AsyncReadExt, AsyncWriteExt},
    sync::watch,
};

use super::*;
use crate::methods::*;
use crate::server_outbox::{write_messages, Outbox, Outgoing};
use crate::{
    serve_connection, BuildId, Client, CredentialStoreKind, CredentialStoreStatus, DaemonInfo,
    HandshakeOptions, MessageWriter, ProtocolVersion, RequestId, Response, RestartCost, Service,
    SettingsService, StoreSelectedBy, PROTOCOL_VERSION,
};

/// What every zstd frame starts with: its magic number, little-endian.
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];

/// How long a test waits on the daemon before failing instead of hanging.
const DEADLINE: Duration = Duration::from_secs(10);

/// A daemon that answers its status and nothing it need not.
struct StatusOnly;

fn status() -> DaemonStatus {
    DaemonStatus {
        pid: 7,
        version: "test".into(),
        protocol: PROTOCOL_VERSION,
        started_at: 0,
        uptime_secs: 0,
        jobs: 0,
        in_progress: 0,
        socket: "/test/daemon.sock".into(),
        credential_store: CredentialStoreStatus {
            store: CredentialStoreKind::File,
            selected_by: StoreSelectedBy::Config,
            unreachable: None,
        },
        upgrade: None,
    }
}

impl Service for StatusOnly {
    fn refused_newer(&self, _: ProtocolVersion) -> RestartCost {
        RestartCost {
            in_progress: 0,
            clients: 0,
        }
    }

    fn skewed(&self, _: &ClientInfo, _: &BuildId) -> RestartCost {
        RestartCost {
            in_progress: 0,
            clients: 0,
        }
    }

    async fn status(&self) -> DaemonStatus {
        status()
    }

    async fn stop(&self) {}

    async fn restart(&self) {}

    async fn list_jobs(&self) -> JobListResponse {
        JobListResponse { jobs: Vec::new() }
    }
}

impl SettingsService for StatusOnly {}

// Covers: a client that offers zstd is answered with it, then reads every
// later message from a stream that is zstd past the answer's line, while a
// client that offers nothing reads plain lines.
// Owner: protocol server compression.
#[tokio::test]
async fn a_client_that_offers_zstd_reads_the_daemons_stream_compressed() {
    // The daemon compresses unless the shell running the tests turned it off.
    let daemon_compresses = Switch::from_env() == Switch::On;
    let offer_zstd = HandshakeOptions {
        compression: vec![Compression::Zstd],
        ..HandshakeOptions::default()
    };
    for (options, compressed) in [
        (offer_zstd, daemon_compresses),
        (HandshakeOptions::default(), false),
    ] {
        let (client_io, relay_client) = duplex(64 * 1024);
        let (relay_daemon, daemon_io) = duplex(64 * 1024);
        tokio::spawn(async move {
            let info = DaemonInfo {
                version: "test".into(),
                pid: 7,
                build: BuildId::of_this_crate(),
            };
            serve_connection(
                daemon_io,
                &info,
                Arc::new(StatusOnly),
                std::future::pending(),
            )
            .await
        });
        // Passes bytes both ways, keeping what the daemon sent.
        let (mut from_client, mut to_client) = tokio::io::split(relay_client);
        let (mut from_daemon, mut to_daemon) = tokio::io::split(relay_daemon);
        tokio::spawn(async move {
            tokio::io::copy(&mut from_client, &mut to_daemon)
                .await
                .unwrap();
            to_daemon.shutdown().await.unwrap();
        });
        let sent = tokio::spawn(async move {
            let mut sent = Vec::new();
            let mut buffer = [0; 4096];
            loop {
                let read = from_daemon.read(&mut buffer).await.unwrap();
                if read == 0 {
                    return sent;
                }
                sent.extend_from_slice(&buffer[..read]);
                to_client.write_all(&buffer[..read]).await.unwrap();
            }
        });

        let (client, _notifications, _) = tokio::time::timeout(
            DEADLINE,
            Client::handshake_with_options(client_io, ClientHello::command(client_info()), options),
        )
        .await
        .unwrap()
        .unwrap();
        let answered = tokio::time::timeout(DEADLINE, client.request::<Status>(&StatusParams {}))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(answered, status());
        drop(client);

        let sent = tokio::time::timeout(DEADLINE, sent).await.unwrap().unwrap();
        let answer_end = sent.iter().position(|byte| *byte == b'\n').unwrap() + 1;
        let answer: serde_json::Value = serde_json::from_slice(&sent[..answer_end]).unwrap();
        let named = answer["result"].get("compression").cloned();
        let zstd_magic = sent[answer_end..].starts_with(&ZSTD_MAGIC);
        assert_eq!(
            (named, zstd_magic),
            (compressed.then(|| json!("zstd")), compressed),
            "compressed: {compressed}"
        );
    }
}

fn client_info() -> ClientInfo {
    ClientInfo {
        name: "test".into(),
        version: "0".into(),
    }
}

// Covers: a connection compresses only with a slot, so past
// MAX_COMPRESSED_CONNECTIONS a client is sent plain lines and the daemon
// hears why, and a closed connection's slot serves the next one.
// Owner: protocol server compression.
#[test]
fn compression_is_declined_past_the_cap_and_when_off() {
    static TWO: Slots = Slots::new(2);
    let zstd = [Compression::Zstd];

    assert!(matches!(choose(&[], Switch::On, &TWO), Ok(None)));
    assert!(matches!(
        choose(&[Compression::Unknown], Switch::On, &TWO),
        Ok(None)
    ));
    assert_eq!(
        choose(&zstd, Switch::Off, &TWO).err(),
        Some(CompressionDeclined::TurnedOff)
    );

    let first = choose(&zstd, Switch::On, &TWO).unwrap();
    let _second = choose(&zstd, Switch::On, &TWO).unwrap();
    assert_eq!(
        choose(&zstd, Switch::On, &TWO).err(),
        Some(CompressionDeclined::AtCapacity { limit: 2 })
    );
    drop(first);
    assert!(matches!(choose(&zstd, Switch::On, &TWO), Ok(Some(_))));
}

// Covers: a hello's offer is read leniently, so a client that sends
// something other than a list of codecs, such as `null`, is answered
// uncompressed instead of refused.
// Owner: protocol server compression.
#[test]
fn a_malformed_offer_offers_nothing() {
    let cases = [
        (json!({}), vec![]),
        (json!({ "compression": null }), vec![]),
        (json!({"compression": "zstd"}), vec![]),
        (
            json!({"compression": ["brotli", "zstd"]}),
            vec![Compression::Unknown, Compression::Zstd],
        ),
    ];
    for (params, offered) in cases {
        assert_eq!(offer(Some(&params)), offered, "{params}");
    }
}

// Covers: answers that may carry credentials, by method or because the
// request carried a client's environment, are sealed in their own frame.
// Owner: protocol server compression.
#[test]
fn credential_bearing_messages_are_sealed() {
    let environment = json!({"environment": {"OPENAI_API_KEY": "sk"}});
    let cases = [
        ("rho/auth/list", None, CompressionContext::Sealed),
        (EXTENSIONS_LIST, None, CompressionContext::Sealed),
        (EXTENSIONS_PREPARE, None, CompressionContext::Sealed),
        (EXTENSIONS_APPLY, None, CompressionContext::Sealed),
        (EXTENSIONS_SET_ENABLED, None, CompressionContext::Sealed),
        (EXTENSIONS_SET_SETTING, None, CompressionContext::Sealed),
        ("rho/host/info", None, CompressionContext::Sealed),
        ("rho/mcp/config/get", None, CompressionContext::Sealed),
        ("rho/fs/read", None, CompressionContext::Sealed),
        (
            "rho/session/new",
            Some(&environment),
            CompressionContext::Sealed,
        ),
        ("rho/session/list", None, CompressionContext::Shared),
        ("rho/mcp/list", Some(&json!({})), CompressionContext::Shared),
    ];
    for (method, params, sealed) in cases {
        assert_eq!(response_context(method, params), sealed, "{method}");
    }
    assert_eq!(
        notification_context("rho/auth/login_prompt"),
        CompressionContext::Sealed
    );
    assert_eq!(
        notification_context("rho/session/event"),
        CompressionContext::Shared
    );
}

// Covers: an answer that may carry credentials ends the open zstd frame
// and its own, so it shares no compression context with the answers
// around it, while shared answers stay in one frame.
// Owner: protocol server compression.
#[tokio::test]
async fn a_sealed_answer_is_a_frame_of_its_own() {
    static ONE: Slots = Slots::new(1);
    let answer = |id| Response {
        id: Some(RequestId::Number(id)),
        outcome: Ok(json!({"text": "words every answer shares"})),
    };
    for (sealed, frames) in [
        (CompressionContext::Sealed, 3),
        (CompressionContext::Shared, 1),
    ] {
        let (outbox, inbox) = Outbox::new();
        let (daemon, mut client) = duplex(1 << 20);
        let (_closing, closing) = watch::channel(false);
        let compressing = choose(&[Compression::Zstd], Switch::On, &ONE).unwrap();
        outbox
            .send(Outgoing::Hello {
                answer: answer(1),
                compressing,
            })
            .unwrap();
        for (id, context) in [
            (2, CompressionContext::Shared),
            (3, sealed),
            (4, CompressionContext::Shared),
        ] {
            outbox.respond(answer(id), context).unwrap();
        }
        drop(outbox);
        write_messages(MessageWriter::new(daemon), inbox, closing.clone(), closing)
            .await
            .unwrap();

        let mut sent = Vec::new();
        client.read_to_end(&mut sent).await.unwrap();
        let answer_end = sent.iter().position(|byte| *byte == b'\n').unwrap() + 1;
        let starts = sent[answer_end..]
            .windows(ZSTD_MAGIC.len())
            .filter(|window| *window == ZSTD_MAGIC)
            .count();
        assert_eq!(starts, frames, "{sealed:?}");
    }
}
