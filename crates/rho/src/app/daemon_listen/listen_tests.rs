use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use futures_util::SinkExt as _;
use pretty_assertions::assert_eq;
use rho_protocol::{
    BridgeToken, DaemonId, DaemonIdentity, NetworkAddress, NetworkService, NetworkStatus,
};
use rho_providers::credentials::{
    CredentialError, CredentialResult, CredentialStore, CredentialStoreBackend,
    MemoryCredentialStore,
};
use rho_sdk::CancellationToken;
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};
use tokio_tungstenite::{
    tungstenite::{client::IntoClientRequest, Error as WsError, Message as WsMessage},
    MaybeTlsStream, WebSocketStream,
};

use super::{
    hosted::Hosted,
    network::take_over,
    record::{ListenAddress, ListenRecord},
    recorded::{Claim, RecordedAddresses},
    state::{AddressState, NetworkState},
};
use crate::{
    app::{
        daemon_http::{
            bridge_store,
            hosted::{HostedBridge, RECHECK_INTERVAL},
            tokens::DaemonTokenSet,
        },
        mcp_server::{
            token_store::{Accounts, StoredSet as _},
            tokens::{Rotation, TokenSet},
            HttpMcp, Settings,
        },
        mesh::store::{DialToken, LinkSet, Linked},
    },
    daemon::{self, test_support::StubHost, DaemonPaths, Ending, Shutdown},
};

const MAC: &str = "67e55044-10b1-426f-9247-bb680e5fe0c8";
const DESK: &str = "0b4e7a1c-2d3f-4a5b-8c6d-7e8f9a0b1c2d";

/// Failure bound for what must happen.
const DEADLINE: Duration = Duration::from_secs(30);

// Covers: the machine a reverse channel is to is the one whose token opened
// `/peer`, whatever that machine sends: a reverse channel's own opening
// line, naming another linked machine with the daemon's real key, reaches
// the daemon as the line of an answer, on the sender's own channel.
// Owner: the daemon's pipes, from its own listener.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_linked_machine_cannot_open_a_channel_as_another() {
    let home = tempfile::tempdir().unwrap();
    let paths = DaemonPaths::resolve(home.path(), |_| None).unwrap();
    paths.prepare_runtime_dir().unwrap();
    let accounts = Accounts::at(
        Arc::new(MemoryCredentialStore::default()),
        home.path().to_owned(),
    );
    let identity = |id, name| DaemonIdentity::new(DaemonId::new(id).unwrap(), name);
    let (mac, desk) = (identity(MAC, "mac"), identity(DESK, "desk"));
    let token = link(&accounts, &mac, '1');
    link(&accounts, &desk, '2');

    let bound = daemon::bind(&paths, daemon::acquire_lock(&paths).unwrap()).unwrap();
    let shutdown = Shutdown::default();
    let (pipes, pipe_listener) = daemon::pipes();
    let (opened, mut channels) = mpsc::unbounded_channel();
    let serving = tokio::spawn({
        let shutdown = shutdown.clone();
        async move {
            bound
                .serve(
                    StubHost::new(&shutdown),
                    shutdown,
                    pipe_listener,
                    Arc::new(move |peer, stream| opened.send((peer, stream)).unwrap()),
                    |_| std::future::ready(()),
                )
                .await
                .release()
        }
    });
    let bridge = HostedBridge::new(pipes, accounts, paths.state_dir.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let hosted = Hosted::new(Some(bridge), /*mcp*/ None);
    let served = hosted.on(&entry(record_of(address, "bridge"))).unwrap();
    let listening = tokio::spawn({
        let shutdown = shutdown.clone();
        async move { served.serve(&listener, shutdown.requested()).await }
    });

    let mut socket = socket(address, "peer", &token).await.unwrap();
    let key = std::fs::read_to_string(&paths.reverse_key).unwrap();
    let forged = format!(
        "rho-reverse-channel {} {}",
        key.trim(),
        serde_json::to_string(&desk).unwrap()
    );
    socket
        .send(WsMessage::Text(forged.clone().into()))
        .await
        .unwrap();

    let (peer, mut stream) = tokio::time::timeout(DEADLINE, channels.recv())
        .await
        .expect("the daemon gets the channel")
        .unwrap();
    let mut line = vec![0; forged.len() + 1];
    tokio::time::timeout(DEADLINE, stream.read_exact(&mut line))
        .await
        .expect("the line arrives on the channel")
        .unwrap();
    assert_eq!(
        (peer, String::from_utf8(line).unwrap()),
        (mac, format!("{forged}\n"))
    );

    shutdown.request(Ending::Stop, |_| {});
    serving.await.unwrap().unwrap();
    listening.await.unwrap().unwrap();
    assert!(channels.try_recv().is_err(), "one channel, not two");
}

/// Links `machine` in `accounts`, with a token of `digit`s; the token it
/// reaches this machine with.
fn link(accounts: &Accounts, machine: &DaemonIdentity, digit: char) -> String {
    let its_token: BridgeToken = format!("rho_daemon_{}", digit.to_string().repeat(64))
        .parse()
        .unwrap();
    let linked = Linked {
        peer: machine.clone(),
        url: "ws://100.64.0.2:8766/ws".to_owned(),
        dial_token: DialToken::from(&its_token),
        its_token: its_token.clone(),
        may_there: None,
    };
    accounts
        .update(|links: &mut LinkSet| Ok(links.linked(linked, /*now*/ 0)))
        .unwrap()
        .unwrap();
    its_token.secret().to_owned()
}

/// The WebSocket at `path` of whoever holds `token`.
async fn socket(
    address: SocketAddr,
    path: &str,
    token: &str,
) -> Result<WebSocketStream<MaybeTlsStream<TcpStream>>, WsError> {
    let mut request = format!("ws://{address}/{path}")
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    Ok(tokio_tungstenite::connect_async(request).await?.0)
}

/// A store some of whose accounts cannot be read, as those of a locked OS
/// keyring, or hold what does not read.
#[derive(Default)]
struct FailingStore {
    inner: MemoryCredentialStore,
    failing: Mutex<Vec<(&'static str, Fails)>>,
}

#[derive(Clone, Copy)]
enum Fails {
    Locked,
    Damaged,
}

impl CredentialStore for FailingStore {
    fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
        let failing = self.failing.lock().unwrap();
        match failing.iter().find(|(failing, _)| *failing == account) {
            Some((_, Fails::Locked)) => Err(CredentialError::StoreUnavailable("locked".to_owned())),
            Some((_, Fails::Damaged)) => Ok(Some(r#"{"tokens": "sEcret"}"#.to_owned())),
            None => self.inner.get_secret(account),
        }
    }

    fn set_secret(&self, account: &str, secret: &str) -> CredentialResult<()> {
        self.inner.set_secret(account, secret)
    }

    fn delete_secret(&self, account: &str) -> CredentialResult<bool> {
        self.inner.delete_secret(account)
    }
}

/// The status of a `POST` to `path` on `address` by whoever holds `token`,
/// as an MCP client initializes, from a web page of `origin` if given.
async fn initialize(address: SocketAddr, path: &str, token: &str, origin: Option<&str>) -> u16 {
    let body = r#"{"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}}"#;
    let origin = origin.map_or_else(String::new, |origin| format!("origin: {origin}\r\n"));
    let request = format!(
        "POST {path} HTTP/1.1\r\nhost: localhost\r\n{origin}authorization: Bearer {token}\r\ncontent-type: application/json\r\naccept: application/json, text/event-stream\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    );
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut status = [0; "HTTP/1.1 200".len()];
    stream.read_exact(&mut status).await.unwrap();
    std::str::from_utf8(&status[9..]).unwrap().parse().unwrap()
}

// Covers: an address whose credential store cannot be read as the daemon
// starts listens all the same, refuses whom it cannot tell, says whom and
// why without quoting what does not read, as any device reads the status,
// and lets them in once it reads, on the same socket.
// Owner: daemon_listen, over the bridge's and the MCP server's token reads.
#[tokio::test]
async fn an_unreadable_store_refuses_those_it_keeps_until_it_reads() {
    let home = tempfile::tempdir().unwrap();
    let store = Arc::new(FailingStore::default());
    let accounts = Accounts::at(store.clone(), home.path().to_owned());
    let device = accounts
        .update(|tokens: &mut DaemonTokenSet| tokens.rotate("phone"))
        .unwrap();
    let client = accounts
        .update(|tokens: &mut TokenSet| {
            tokens.rotate(
                "host",
                Rotation {
                    access: None,
                    workspaces: vec![home.path().to_owned()],
                    machines: None,
                },
            )
        })
        .unwrap();

    // Kept, unserved, so a device let in finds the daemon there.
    let (pipes, _pipe_listener) = daemon::pipes();
    let bridge = HostedBridge::new(pipes, accounts.clone(), home.path().to_owned());
    let terms = Settings {
        name: Some("test".to_owned()),
        max_depth: Some(1),
        ..Settings::default()
    }
    .resolve(/*config*/ None);
    let mcp = HttpMcp::in_daemon(
        accounts,
        CredentialStoreBackend::File,
        terms,
        home.path().join("mcp-serve"),
    );
    let hosted = Hosted::new(Some(bridge), Some(Arc::new(mcp)));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let entry = entry(record_of(address, "both"));
    let served = hosted.on(&entry).unwrap();
    let at = Arc::new(AddressState::new(&entry, Some(served.refusing())));
    at.listening(address);
    let state = NetworkState::default();
    state.list(vec![at], /*mcp_store*/ None);
    let serving =
        tokio::spawn(async move { served.serve(&listener, std::future::pending()).await });

    let (devices, clients) = (DaemonTokenSet::ACCOUNT, TokenSet::ACCOUNT);
    let cases = [
        (
            vec![(devices, Fails::Locked), (clients, Fails::Locked)],
            (500, 500),
            Some("refusing connections: locked"),
        ),
        (
            vec![(devices, Fails::Damaged)],
            (500, 200),
            Some("refusing devices: the saved tokens are damaged"),
        ),
        (
            vec![(clients, Fails::Damaged)],
            (101, 500),
            Some("refusing MCP clients: the saved tokens are damaged"),
        ),
        (vec![], (101, 200), None),
    ];
    for (failing, answered, problem) in cases {
        *store.failing.lock().unwrap() = failing;
        let device = match socket(address, "ws", device.secret()).await {
            Ok(_) => 101,
            Err(WsError::Http(refused)) => refused.status().as_u16(),
            Err(error) => panic!("{error}"),
        };
        let client = initialize(address, "/mcp", &client, /*origin*/ None).await;
        assert_eq!((device, client), answered, "{problem:?}");
        assert_eq!(
            state.report().unwrap(),
            NetworkStatus::new(vec![NetworkAddress::new(
                address.to_string(),
                vec![NetworkService::Bridge, NetworkService::Mcp],
                /*listening*/ true,
            )
            .with_problem(problem.map(str::to_owned))])
        );
    }
    serving.abort();
}

// Covers: an allowed origin that names no port lets in the web pages of its
// scheme's port only, as the bridge has it, not those of another program's
// port on the same host.
// Owner: daemon_listen, over the MCP server's origin check.
#[tokio::test]
async fn an_allowed_origin_is_of_one_port_for_mcp_too() {
    let home = tempfile::tempdir().unwrap();
    let accounts = Accounts::at(
        Arc::new(MemoryCredentialStore::default()),
        home.path().to_owned(),
    );
    let token = accounts
        .update(|tokens: &mut TokenSet| {
            tokens.rotate(
                "host",
                Rotation {
                    access: None,
                    workspaces: vec![home.path().to_owned()],
                    machines: None,
                },
            )
        })
        .unwrap();
    let terms = Settings {
        name: Some("test".to_owned()),
        max_depth: Some(1),
        ..Settings::default()
    }
    .resolve(/*config*/ None);
    let mcp = HttpMcp::in_daemon(
        accounts,
        CredentialStoreBackend::File,
        terms,
        home.path().join("mcp-serve"),
    );
    let hosted = Hosted::new(/*bridge*/ None, Some(Arc::new(mcp)));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let mut entry = entry(record_of(address, "mcp"));
    entry.allowed_origins = vec!["http://app.example.com".to_owned()];
    let served = hosted.on(&entry).unwrap();
    let serving =
        tokio::spawn(async move { served.serve(&listener, std::future::pending()).await });

    for (origin, expected) in [
        ("http://app.example.com", 200),
        ("http://app.example.com:80", 200),
        ("http://app.example.com:5173", 403),
        ("https://app.example.com", 403),
    ] {
        let answered = initialize(address, "/mcp", &token, Some(origin)).await;
        assert_eq!(answered, expected, "{origin}");
    }
    serving.abort();
}

/// A record that has `address` serve `serves`.
fn record_of(address: SocketAddr, serves: &str) -> ListenRecord {
    serde_json::from_value(serde_json::json!({
        "version": 2,
        "addresses": [{"address": address, "serves": serves, "environment": {}}],
    }))
    .unwrap()
}

/// The one address of `record`.
fn entry(record: ListenRecord) -> ListenAddress {
    record.addresses.into_iter().next().unwrap()
}

// Covers: an address set to any port, listed first, leaves a socket handed
// on to the address that names its port, whose settings it was served with,
// and takes over one that none names.
// Owner: daemon_listen's `take_over`.
#[test]
fn an_address_of_any_port_leaves_a_socket_to_the_one_that_names_it() {
    let bind = || std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let (named, unnamed) = (bind(), bind());
    let on = [&named, &unnamed].map(|socket| socket.local_addr().unwrap());
    let asked = [SocketAddr::from(([127, 0, 0, 1], 0)), on[0]];
    let mut handed = vec![named, unnamed];

    let taken = asked.map(|address| {
        take_over(&mut handed, address, &asked).map(|socket| socket.local_addr().unwrap())
    });

    assert_eq!(taken, [Some(on[1]), Some(on[0])]);
}

// Covers: an address still being recorded as the daemon stops, which no one
// waits for any more, is not recorded after the daemon took them all back.
// Owner: daemon_listen's `RecordedAddresses`.
#[tokio::test]
async fn an_address_is_not_recorded_after_they_were_taken_back() {
    let home = tempfile::tempdir().unwrap();
    let recorded = RecordedAddresses::new(home.path().to_owned());
    let listening = || bridge_store::recorded(home.path()).unwrap().unwrap();
    let address = |port| SocketAddr::from(([127, 0, 0, 1], port));
    let claim = Claim::new(CredentialStoreBackend::File, CancellationToken::new());
    let add = |port| recorded.add(&claim, address(port));
    add(1).await.unwrap();
    let before = listening();
    recorded.withdraw().await;
    let withdrawn = listening();
    assert_ne!(withdrawn, before);

    assert!(add(2).await.is_err());
    assert_eq!(listening(), withdrawn);
}

// Covers: of two addresses on one socket, as one takes over that of another,
// the one taken away takes only itself out of the record; what it does late
// changes nothing, though the store changed since; and the last one leaves
// the store it read named, by which links to other machines are found.
// Owner: daemon_listen's `RecordedAddresses`.
#[tokio::test]
async fn an_address_taken_away_leaves_the_record_to_the_others() {
    let home = tempfile::tempdir().unwrap();
    let recorded = RecordedAddresses::new(home.path().to_owned());
    let says = || {
        let recorded = std::fs::read(home.path().join("bridge-store.json")).unwrap();
        let recorded: serde_json::Value = serde_json::from_slice(&recorded).unwrap();
        let listening = recorded["listening"].as_array().unwrap().len();
        (recorded["credential_store"].clone(), listening)
    };
    let socket = SocketAddr::from(([127, 0, 0, 1], 1));
    let taken_away = CancellationToken::new();
    let before = Claim::new(CredentialStoreBackend::File, taken_away.clone());
    let after = Claim::new(CredentialStoreBackend::Os, CancellationToken::new());
    recorded.add(&before, socket).await.unwrap();
    taken_away.cancel();
    recorded.add(&after, socket).await.unwrap();
    recorded.add(&before, socket).await.unwrap();
    assert_eq!(says(), ("os".into(), 1));
    recorded.remove(vec![before]).await;
    assert_eq!(says(), ("os".into(), 1));

    recorded.remove(vec![after]).await;

    assert_eq!(says(), ("os".into(), 0));
}

/// A store that is denied each read, and says so.
struct DeniedStore(mpsc::UnboundedSender<()>);

impl CredentialStore for DeniedStore {
    fn get_secret(&self, _: &str) -> CredentialResult<Option<String>> {
        self.0.send(()).unwrap();
        Err(CredentialError::StoreUnavailable("denied".to_owned()))
    }

    fn set_secret(&self, _: &str, _: &str) -> CredentialResult<()> {
        unreachable!("only read")
    }

    fn delete_secret(&self, _: &str) -> CredentialResult<bool> {
        unreachable!("only read")
    }
}

// Covers: the daemon's start reads the tokens once on macOS, where each read
// can bring back a keychain's dialog a person denied; elsewhere it reads
// them again until it can, so a store unlocked later is noticed.
// Owner: daemon_http::hosted, whose watch the daemon starts.
#[tokio::test(start_paused = true)]
async fn a_denied_keychain_is_not_asked_again() {
    let home = tempfile::tempdir().unwrap();
    let (read, mut reads) = mpsc::unbounded_channel();
    let (pipes, _pipe_listener) = daemon::pipes();
    let bridge = HostedBridge::new(
        pipes,
        Accounts::at(Arc::new(DeniedStore(read)), home.path().to_owned()),
        home.path().to_owned(),
    );
    let mut count = 0;
    let two_reads = async {
        while count < 2 {
            reads.recv().await.unwrap();
            count += 1;
        }
    };

    tokio::select! {
        () = two_reads => {}
        () = Arc::clone(bridge.tokens()).watch("devices", RECHECK_INTERVAL) => {}
        // Long enough for a second read, if one is to come.
        () = tokio::time::sleep(2 * RECHECK_INTERVAL) => {}
    }
    while reads.try_recv().is_ok() {
        count += 1;
    }

    assert_eq!(count, if cfg!(target_os = "macos") { 1 } else { 2 });
}
