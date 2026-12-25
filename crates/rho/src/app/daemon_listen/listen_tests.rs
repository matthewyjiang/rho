use std::{
    net::SocketAddr,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use futures_util::SinkExt as _;
use pretty_assertions::assert_eq;
use rho_protocol::{
    BridgeToken, ClientEnvironment, DaemonId, DaemonIdentity, NetworkAddress, NetworkService,
    NetworkStatus,
};
use rho_providers::credentials::{
    CredentialError, CredentialResult, CredentialStore, CredentialStoreBackend,
    MemoryCredentialStore,
};
use tokio::{
    io::AsyncReadExt as _,
    net::{TcpListener, TcpStream},
    sync::mpsc,
};
use tokio_tungstenite::{
    tungstenite::{client::IntoClientRequest, Error as WsError, Message as WsMessage},
    MaybeTlsStream, WebSocketStream,
};

use super::{take_over, AddressState, NetworkState, Now, RecordedAddresses};
use crate::{
    app::{
        daemon_http::{bridge_store, hosted::HostedBridge, tokens::DaemonTokenSet},
        http_newcomers::Newcomers,
        mcp_server::{shared_reads::READ_PATIENCE, token_store::Accounts},
        mesh::store::{DialToken, LinkSet, Linked},
        server_log::ServerLog,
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
    let hosted = bridge
        .on(address.ip(), &[], &[], ClientEnvironment::default())
        .unwrap();
    let listening = tokio::spawn({
        let shutdown = shutdown.clone();
        async move {
            let newcomers = Newcomers::with_limit(ServerLog::Stderr("test"), 4);
            hosted
                .serve(&listener, &newcomers, shutdown.requested())
                .await
        }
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

/// A store that answers nothing while it is locked, as an OS keyring, or
/// that holds tokens that do not read.
#[derive(Default)]
struct LockedStore {
    inner: MemoryCredentialStore,
    failing: Mutex<Option<CredentialError>>,
}

impl LockedStore {
    fn fails(&self, error: Option<CredentialError>) {
        *self.failing.lock().unwrap() = error;
    }
}

impl CredentialStore for LockedStore {
    fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
        match &*self.failing.lock().unwrap() {
            Some(CredentialError::StoreUnavailable(why)) => {
                Err(CredentialError::StoreUnavailable(why.clone()))
            }
            Some(CredentialError::InvalidData(saved)) => Ok(Some(saved.clone())),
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

// Covers: an address whose credential store is locked as the daemon starts
// listens all the same, refusing a device and saying why, and takes the
// device once the store is unlocked, on the same socket. Tokens that do not
// read are said without quoting them, as any device reads the status.
// Owner: daemon_listen, over the bridge's token reads.
#[tokio::test]
async fn a_locked_store_refuses_devices_until_it_is_unlocked() {
    let home = tempfile::tempdir().unwrap();
    let store = Arc::new(LockedStore::default());
    let accounts = Accounts::at(store.clone(), home.path().to_owned());
    let token = accounts
        .update(|tokens: &mut DaemonTokenSet| tokens.rotate("phone"))
        .unwrap();
    store.fails(Some(CredentialError::StoreUnavailable("locked".to_owned())));

    // Kept, unserved, so a device let in finds the daemon there.
    let (pipes, _pipe_listener) = daemon::pipes();
    let bridge = HostedBridge::new(pipes, accounts, home.path().to_owned());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let state = NetworkState {
        addresses: vec![Arc::new(AddressState {
            asked: address,
            serves: vec![NetworkService::Bridge],
            now: Mutex::new(Now::Listening(address)),
        })],
        problem: None,
        tokens: OnceLock::from(bridge.problem()),
    };
    let hosted = bridge
        .on(address.ip(), &[], &[], ClientEnvironment::default())
        .unwrap();
    let serving = tokio::spawn(async move {
        let newcomers = Newcomers::with_limit(ServerLog::Stderr("test"), 4);
        hosted
            .serve(&listener, &newcomers, std::future::pending())
            .await
    });
    let sign_in = async || match socket(address, "ws", token.secret()).await {
        Ok(_) => 101,
        Err(WsError::Http(refused)) => refused.status().as_u16(),
        Err(error) => panic!("{error}"),
    };
    let reported = |problem: Option<&str>| {
        NetworkStatus::new(vec![NetworkAddress::new(
            address.to_string(),
            vec![NetworkService::Bridge],
            /*listening*/ true,
        )
        .with_problem(problem.map(str::to_owned))])
    };

    assert_eq!(sign_in().await, 500);
    assert_eq!(
        state.report(),
        reported(Some("refusing connections: locked"))
    );

    store.fails(Some(CredentialError::InvalidData(
        r#"{"tokens": "sEcret"}"#.to_owned(),
    )));
    assert_eq!(sign_in().await, 500);
    assert_eq!(
        state.report(),
        reported(Some("refusing connections: the saved tokens are damaged"))
    );

    store.fails(None);
    assert_eq!(sign_in().await, 101);
    assert_eq!(state.report(), reported(None));
    serving.abort();
}

/// A store whose reads say they began and then hang until they are let go.
struct HangingStore {
    began: mpsc::UnboundedSender<()>,
    go: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl CredentialStore for HangingStore {
    fn get_secret(&self, _: &str) -> CredentialResult<Option<String>> {
        self.began.send(()).unwrap();
        self.go.lock().unwrap().recv().unwrap();
        Ok(None)
    }

    fn set_secret(&self, _: &str, _: &str) -> CredentialResult<()> {
        unreachable!("only read")
    }

    fn delete_secret(&self, _: &str) -> CredentialResult<bool> {
        unreachable!("only read")
    }
}

// Covers: a read of the tokens that hangs, as at a keychain's dialog, is a
// problem while it does, though it neither fails nor returns, and none once
// it returns.
// Owner: daemon_http::hosted, which the status asks.
#[tokio::test(start_paused = true)]
async fn a_credential_store_that_does_not_answer_is_a_problem_until_it_does() {
    let home = tempfile::tempdir().unwrap();
    let (began, mut reads) = mpsc::unbounded_channel();
    let (go, wait) = std::sync::mpsc::channel();
    let store = Arc::new(HangingStore {
        began,
        go: Mutex::new(wait),
    });
    let (pipes, _pipe_listener) = daemon::pipes();
    let bridge = HostedBridge::new(
        pipes,
        Accounts::at(store, home.path().to_owned()),
        home.path().to_owned(),
    );
    let mut problem = bridge.problem();
    let watching = tokio::spawn(bridge.watch_tokens());

    reads.recv().await.unwrap();
    assert_eq!(*problem.borrow(), None);
    tokio::time::advance(READ_PATIENCE).await;
    problem.wait_for(Option::is_some).await.unwrap();

    go.send(()).unwrap();
    problem.wait_for(Option::is_none).await.unwrap();
    watching.abort();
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
    let recorded = RecordedAddresses {
        state_dir: home.path().to_owned(),
        backend: CredentialStoreBackend::File,
        addresses: Arc::new(Mutex::new(Some(Vec::new()))),
    };
    let listening = || bridge_store::recorded(home.path()).unwrap().unwrap();
    let address = |port| SocketAddr::from(([127, 0, 0, 1], port));
    recorded.add(address(1)).await.unwrap();
    let before = listening();
    recorded.withdraw().await;
    let withdrawn = listening();
    assert_ne!(withdrawn, before);

    assert!(recorded.add(address(2)).await.is_err());
    assert_eq!(listening(), withdrawn);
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
        () = bridge.watch_tokens() => {}
    }
    while reads.try_recv().is_ok() {
        count += 1;
    }

    assert_eq!(count, if cfg!(target_os = "macos") { 1 } else { 2 });
}
