//! Changing where a running daemon listens.

use std::{
    net::{SocketAddr, TcpListener},
    path::Path,
    sync::Arc,
    time::Duration,
};

use futures_util::{SinkExt as _, StreamExt as _};
use pretty_assertions::assert_eq;
use rho_protocol::{
    ClientInfo, DaemonStatus, JobListResponse, NetworkStatus, RestartCost, Service,
    SettingsService, PROTOCOL_VERSION,
};
use rho_providers::credentials::{CredentialStoreBackend, FileCredentialStore};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpStream,
    sync::Notify,
};
use tokio_tungstenite::tungstenite::{
    client::IntoClientRequest as _, protocol::frame::coding::CloseCode, Message as WsMessage,
};

use super::{record::ListenRecord, NetworkHandle, Stopping, WAITS};
use crate::{
    app::{
        daemon_http::{bridge_store, tokens::DaemonTokenSet},
        mcp_server::{
            running_http,
            token_store::Accounts,
            watch::{self, WatchStore},
        },
    },
    daemon::{self, test_support::StubHost, DaemonPaths, Ending, Pipes, Shutdown},
};

/// Failure bound for what must happen.
const DEADLINE: Duration = Duration::from_secs(30);

/// A daemon's listening.
struct Daemon {
    network: NetworkHandle,
    paths: DaemonPaths,
    shutdown: Shutdown,
    _home: TempDir,
}

impl Daemon {
    /// One with no daemon behind it.
    fn new() -> Self {
        Self::reached_through(daemon::pipes().0)
    }

    fn reached_through(pipes: Pipes) -> Self {
        let home = tempfile::tempdir().unwrap();
        let paths = DaemonPaths::resolve(home.path(), |_| None).unwrap();
        paths.prepare_runtime_dir().unwrap();
        daemon::create_private_dir(&paths.state_dir).unwrap();
        let shutdown = Shutdown::default();
        let network = NetworkHandle::read(
            &paths,
            Vec::new(),
            pipes,
            || CredentialStoreBackend::File,
            &shutdown,
        );
        Self {
            network,
            paths,
            shutdown,
            _home: home,
        }
    }

    fn file(&self) -> std::path::PathBuf {
        self.paths.state_dir.join("network.json")
    }

    /// Has the record ask for `record`, and the daemon follow it.
    async fn ask(&self, record: Value) {
        let record: ListenRecord = serde_json::from_value(record).unwrap();
        let changed = self.network.change(move |now| {
            *now = Some(record);
            Ok(())
        });
        within(changed).await.unwrap();
    }

    /// The same, until each address was tried, however long that takes: the
    /// change itself waits `TRY_TIMEOUT` only.
    async fn set(&self, record: Value) -> NetworkStatus {
        self.ask(record).await;
        until(|| {
            let mut addresses = self.network.status().addresses.into_iter();
            addresses.all(|address| address.listening || address.problem.is_some())
        })
        .await;
        self.network.status()
    }

    async fn apply(&self) -> NetworkStatus {
        within(self.network.apply()).await.unwrap()
    }
}

async fn within<T>(what: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(DEADLINE, what).await.expect("in time")
}

async fn until(holds: impl Fn() -> bool) {
    within(async {
        while !holds() {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

/// A record of `addresses`, on the file store, which is no keyring of this
/// machine's.
fn record(addresses: &[Value]) -> Value {
    json!({"version": 1, "credential_store": "file", "addresses": addresses})
}

/// An entry for `address`, told from others on it by the host it allows.
fn entry(address: &str, serves: &str, host: &str) -> Value {
    json!({"address": address, "serves": serves, "allowed_hosts": [host], "environment": {}})
}

/// Of each address, whether it listens, where, and what is wrong.
fn listed(status: &NetworkStatus) -> Vec<(bool, SocketAddr, Option<&str>)> {
    status
        .addresses
        .iter()
        .map(|at| {
            let address = at.address.parse().unwrap();
            (at.listening, address, at.problem.as_deref())
        })
        .collect()
}

/// Asks for a path nothing serves on `connection`, which stays open for the
/// next request; `false` once it is closed.
async fn answers(connection: &mut TcpStream) -> bool {
    let request = b"GET /nothing HTTP/1.1\r\nhost: localhost\r\n\r\n";
    if connection.write_all(request).await.is_err() {
        return false;
    }
    let mut answer = Vec::new();
    while !answer.ends_with(b"not found") {
        match within(connection.read_buf(&mut answer)).await {
            Ok(0) | Err(_) => return false,
            Ok(_) => {}
        }
    }
    true
}

/// Where the daemon is recorded as the bridge.
fn recorded(daemon: &Daemon) -> Vec<SocketAddr> {
    let recorded = std::fs::read(daemon.paths.state_dir.join("bridge-store.json")).unwrap();
    let recorded: Value = serde_json::from_slice(&recorded).unwrap();
    let listening = recorded["listening"].as_array().unwrap().iter();
    let mut addresses: Vec<SocketAddr> = listening
        .map(|listener| listener["address"].as_str().unwrap().parse().unwrap())
        .collect();
    addresses.sort();
    addresses
}

// Covers: a change leaves an address it does not touch, or whose URL for
// devices alone it changes, as it is, socket and connections; one whose
// settings change keeps its socket, on which a client connects right away,
// but not its connections; one taken away keeps neither, nor its place in
// the bridge's record; and one that cannot be listened on leaves the others
// alone. No record closes them all.
// Owner: daemon_listen's `apply`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_touches_only_the_addresses_it_changes() {
    let daemon = Daemon::new();
    let any = "127.0.0.1:0";
    let kept = entry(any, "bridge", "kept");
    let status = daemon
        .set(record(&[kept.clone(), entry(any, "bridge", "changed")]))
        .await;
    let before = listed(&status);
    let (kept_at, changed_at) = (before[0].1, before[1].1);
    let mut connections = Vec::new();
    for (listening, address, _) in &before {
        assert!(listening, "{before:?}");
        connections.push(TcpStream::connect(address).await.unwrap());
        assert!(answers(connections.last_mut().unwrap()).await);
    }

    // What devices are told is no reason to close anything.
    let mut told = kept.clone();
    told["url"] = json!("wss://rho.example.com/ws");
    let changed = entry(any, "bridge", "changed");
    let status = daemon.set(record(&[told, changed])).await;
    assert_eq!(listed(&status), before);
    for connection in &mut connections {
        assert!(answers(connection).await);
    }

    // On any port, so a socket bound anew would be on another.
    let changed = entry(any, "bridge", "changed-again");
    let status = daemon.set(record(&[kept.clone(), changed])).await;

    let both = [(true, kept_at, None), (true, changed_at, None)];
    assert_eq!(listed(&status), both);
    let mut open = Vec::new();
    for connection in &mut connections {
        open.push(answers(connection).await);
    }
    assert_eq!(open, [true, false]);
    assert!(answers(&mut TcpStream::connect(changed_at).await.unwrap()).await);
    let mut addresses = vec![kept_at, changed_at];
    addresses.sort();
    until(|| recorded(&daemon) == addresses).await;

    let taken = TcpListener::bind(any).unwrap();
    let taken_at = taken.local_addr().unwrap();
    let taken = entry(&taken_at.to_string(), "bridge", "taken");
    let status = daemon.set(record(&[taken, kept])).await;

    let mut now = listed(&status);
    assert!(now[0].2.take().is_some(), "why the taken one is not");
    assert_eq!(now, [(false, taken_at, None), (true, kept_at, None)]);
    assert!(answers(&mut connections[0]).await);
    assert!(TcpStream::connect(changed_at).await.is_err());
    until(|| recorded(&daemon) == [kept_at]).await;

    let deleted = daemon.network.change(|now| Ok(now.take().is_some()));
    let (was, status) = within(deleted).await.unwrap();
    assert_eq!(
        (was, status, daemon.network.report()),
        (true, NetworkStatus::new(Vec::new()), None)
    );
    until(|| recorded(&daemon).is_empty()).await;
    assert!(!daemon.network.is_set());
    assert!(TcpStream::connect(kept_at).await.is_err());
}

// Covers: a bridge that cannot be recorded, as another process holds the
// record's lock, holds up neither the answer to the change that asked for it
// nor the next change; and it listens once it can be recorded.
// Owner: daemon_listen's `apply`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_locked_bridge_record_does_not_hold_changes_up() {
    let daemon = Daemon::new();
    let lock = std::fs::File::create(daemon.paths.state_dir.join("bridge-store.lock")).unwrap();
    fs2::FileExt::lock_exclusive(&lock).unwrap();
    let bridge = entry("127.0.0.1:0", "bridge", "one");
    let mcp = entry("127.0.0.1:0", "mcp", "two");
    let listening = || -> Vec<bool> {
        let status = daemon.network.status();
        listed(&status).into_iter().map(|at| at.0).collect()
    };

    daemon.ask(record(std::slice::from_ref(&bridge))).await;
    daemon.ask(record(&[bridge, mcp])).await;
    until(|| listening() == [false, true]).await;

    drop(lock);
    until(|| listening() == [true, true]).await;
}

// Covers: a record that does not read, or is a newer rho's, changes nothing
// that is open, says so on each address, and is not overwritten; with none
// open, it is what keeps the daemon from listening. The note goes once the
// record reads again.
// Owner: daemon_listen's `apply` and `change`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_record_that_does_not_read_changes_nothing() {
    let daemon = Daemon::new();
    let unread = [r#"{"sEcret""#, r#"{"version": 2}"#];
    std::fs::write(daemon.file(), unread[0]).unwrap();
    let status = daemon.apply().await;
    assert_eq!((listed(&status), status.problem.is_some()), (vec![], true));
    std::fs::remove_file(daemon.file()).unwrap();
    let status = daemon
        .set(record(&[entry("127.0.0.1:0", "bridge", "one")]))
        .await;
    let address = listed(&status)[0].1;
    let mut connection = TcpStream::connect(address).await.unwrap();
    assert!(answers(&mut connection).await);
    let good = std::fs::read(daemon.file()).unwrap();

    for written in unread {
        std::fs::write(daemon.file(), written).unwrap();
        let status = daemon.apply().await;
        let why = super::record::read(&daemon.paths.state_dir).unwrap_err();
        let noted = status.addresses[0].problem.as_deref().unwrap();
        assert!(noted.contains(&why.to_string()), "{noted}");
        assert!(status.addresses[0].listening && status.problem.is_none());
        let refused = daemon.network.change(|now| {
            *now = None;
            Ok(())
        });
        within(refused).await.unwrap_err();
        assert_eq!(std::fs::read_to_string(daemon.file()).unwrap(), written);
    }
    std::fs::write(daemon.file(), good).unwrap();
    assert_eq!(listed(&daemon.apply().await), [(true, address, None)]);
    assert!(answers(&mut connection).await);
}

// Covers: a change that comes once the daemon was asked to stop fails and
// writes nothing; one written before that succeeds, for the next daemon to
// listen by, though this one no longer does.
// Owner: daemon_listen's `change`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_as_the_daemon_stops_fails_only_if_it_wrote_nothing() {
    let daemon = Daemon::new();
    let first = record(&[entry("127.0.0.1:0", "bridge", "first")]);
    let record: ListenRecord = serde_json::from_value(first).unwrap();
    // Has the change wait between writing the record and applying it.
    let turn = daemon.network.0.network.lock().await;
    let changing = tokio::spawn({
        let (network, record) = (daemon.network.clone(), record.clone());
        async move {
            network
                .change(move |now| {
                    *now = Some(record);
                    Ok(())
                })
                .await
        }
    });
    until(|| daemon.file().exists()).await;
    daemon.shutdown.request(Ending::Restart, |_| {});
    drop(turn);

    let ((), status) = within(changing).await.unwrap().unwrap();
    assert_eq!(status, NetworkStatus::new(Vec::new()));
    let late = daemon.network.change(|now| {
        *now = None;
        Ok(())
    });
    assert_eq!(
        within(late).await.unwrap_err().downcast_ref(),
        Some(&Stopping)
    );
    let applied = within(daemon.network.apply()).await;
    assert_eq!(applied.unwrap_err().downcast_ref(), Some(&Stopping));
    assert!(within(daemon.network.close()).await.is_empty());
    let kept = super::record::read(&daemon.paths.state_dir).unwrap();
    assert_eq!(kept, Some(record));
}

// Covers: a daemon about to restart hands on every socket it listens on.
// Owner: daemon_listen's `close`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_hands_on_the_sockets_of_what_is_open() {
    let daemon = Daemon::new();
    let any = "127.0.0.1:0";
    let status = daemon
        .set(record(&[
            entry(any, "bridge", "one"),
            entry(any, "bridge", "two"),
        ]))
        .await;
    let mut open: Vec<_> = listed(&status).into_iter().map(|at| at.1).collect();
    assert_eq!(open.len(), 2);
    daemon.shutdown.request(Ending::Restart, |_| {});

    let handed = within(daemon.network.close()).await;

    let mut handed: Vec<_> = handed
        .iter()
        .map(|socket| socket.local_addr().unwrap())
        .collect();
    open.sort();
    handed.sort();
    assert_eq!(handed, open);
}

/// Whether nobody keeps the webhook watches of `home`.
fn watches_are_free(home: &Path) -> bool {
    let store = WatchStore::new(home.join(watch::DIR));
    store.lock().unwrap().is_some()
}

// Covers: the MCP server and its webhook watches come with the first address
// that serves MCP and go with the last, whatever the bridge beside it does;
// while an address stays as it is, its store and MCP settings stay too, said
// on it, and what acts on the bridge's devices, or on the MCP server's
// tokens, is told that store.
// Owner: daemon_listen's `Services`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_service_lasts_as_long_as_an_address_that_serves_it() {
    let daemon = Daemon::new();
    let bridge = entry("127.0.0.1:0", "bridge", "one");
    let mcp = entry("127.0.0.1:0", "mcp", "two");
    let runs = || {
        (
            daemon.network.mcp_store().is_some(),
            watches_are_free(&daemon.paths.home),
        )
    };
    let notes = |status: &NetworkStatus| -> Vec<Option<String>> {
        let addresses = status.addresses.iter();
        addresses.map(|address| address.problem.clone()).collect()
    };
    let waits = Some(WAITS.to_owned());
    let on = |backend: &str, max_watches: u32, addresses: &[&Value]| {
        json!({
            "version": 1,
            "credential_store": backend,
            "mcp": {"name": "test", "max_depth": 1, "max_watches": max_watches},
            "addresses": addresses,
        })
    };
    daemon.set(on("file", 1, &[&bridge])).await;
    until(|| runs() == (false, true)).await;

    let status = daemon.set(on("file", 2, &[&bridge, &mcp])).await;
    assert_eq!((runs(), notes(&status)), ((true, false), vec![None, None]));

    let status = daemon.set(on("file", 3, &[&bridge, &mcp])).await;
    assert_eq!(notes(&status), [None, waits.clone()]);

    let status = daemon.set(on("os", 2, &[&bridge, &mcp])).await;
    assert_eq!(notes(&status), [waits.clone(), waits]);
    let recorded = bridge_store::recorded(&daemon.paths.state_dir).unwrap();
    assert_eq!(recorded.unwrap().backend, CredentialStoreBackend::File);
    let running = running_http(&daemon.paths.home.join(watch::DIR)).unwrap();
    let stores: Vec<_> = running
        .servers
        .iter()
        .map(|server| server.credential_store)
        .collect();
    assert_eq!(stores, [Some(CredentialStoreBackend::File)]);

    let status = daemon.set(on("file", 3, &[&bridge])).await;
    assert_eq!(notes(&status), [None]);
    until(|| runs() == (false, true)).await;

    let status = daemon.set(on("file", 3, &[&bridge, &mcp])).await;
    assert_eq!((runs(), notes(&status)), ((true, false), vec![None, None]));
}

/// A daemon that takes its addresses away as it is asked for its jobs, and
/// never answers what its status is.
struct Leaving {
    stub: Arc<StubHost>,
    network: NetworkHandle,
    asked_for_status: Notify,
}

impl SettingsService for Leaving {}

impl Service for Leaving {
    fn refused_newer(&self, client: rho_protocol::ProtocolVersion) -> RestartCost {
        self.stub.refused_newer(client)
    }

    fn skewed(&self, client: &ClientInfo, build: &rho_protocol::BuildId) -> RestartCost {
        self.stub.skewed(client, build)
    }

    async fn status(&self) -> DaemonStatus {
        self.asked_for_status.notify_one();
        std::future::pending().await
    }

    async fn stop(&self) {}

    async fn restart(&self) {}

    async fn list_jobs(&self) -> JobListResponse {
        self.network
            .change(|now| {
                *now = None;
                Ok(())
            })
            .await
            .expect("the change");
        JobListResponse { jobs: Vec::new() }
    }
}

// Covers: a device that asks for a change that takes its own address away
// gets the answer, then a close, on a daemon that runs on; and one still
// waiting for an answer that does not come is closed all the same, within
// `ANSWER_TIMEOUT`.
// Owner: daemon_listen, through the bridge's relay to the daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_that_closes_its_own_address_is_answered_first() {
    let (pipes, pipe_listener) = daemon::pipes();
    let daemon = Daemon::reached_through(pipes);
    let store = Arc::new(FileCredentialStore::with_rho_home(&daemon.paths.home).unwrap());
    let token = Accounts::at(store, daemon.paths.home.clone())
        .update(|tokens: &mut DaemonTokenSet| tokens.rotate("phone"))
        .unwrap();
    let host = Arc::new(Leaving {
        stub: StubHost::new(&daemon.shutdown),
        network: daemon.network.clone(),
        asked_for_status: Notify::new(),
    });
    let bound = daemon::bind(&daemon.paths, daemon::acquire_lock(&daemon.paths).unwrap()).unwrap();
    let serving = tokio::spawn({
        let (host, shutdown) = (Arc::clone(&host), daemon.shutdown.clone());
        async move {
            let ended = |_| std::future::ready(());
            bound
                .serve(host, shutdown, pipe_listener, Arc::new(|_, _| {}), ended)
                .await
        }
    });
    let status = daemon
        .set(record(&[entry("127.0.0.1:0", "bridge", "one")]))
        .await;
    let address = listed(&status)[0].1;
    let ask = |id: u32, method: &str, params: Value| {
        let asked = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        WsMessage::Text(asked.to_string().into())
    };
    let open = async || {
        let mut request = format!("ws://{address}/ws").into_client_request().unwrap();
        let bearer = format!("Bearer {}", token.secret()).parse().unwrap();
        request.headers_mut().insert("authorization", bearer);
        let mut socket = tokio_tungstenite::connect_async(request).await.unwrap().0;
        let hello = json!({
            "protocol": PROTOCOL_VERSION,
            "client": {"name": "test", "version": "0"},
            "role": "frontend",
            "capabilities": ["answer"],
        });
        socket.send(ask(1, "rho/hello", hello)).await.unwrap();
        socket
    };
    let mut waiting = open().await;
    let status = ask(2, "rho/daemon/status", json!({}));
    waiting.send(status).await.unwrap();
    within(host.asked_for_status.notified()).await;
    let mut asking = open().await;
    let change = ask(2, "rho/job/list", json!({}));
    asking.send(change).await.unwrap();

    let mut ended = Vec::new();
    for socket in [&mut asking, &mut waiting] {
        let mut answered = Vec::new();
        let close = loop {
            match within(socket.next()).await {
                Some(Ok(WsMessage::Text(text))) => {
                    let answer: Value = serde_json::from_str(&text).unwrap();
                    answered.push((answer["id"].clone(), answer.get("result").is_some()));
                }
                Some(Ok(WsMessage::Close(close))) => break close.map(|close| close.code),
                Some(Ok(_)) => {}
                None | Some(Err(_)) => break None,
            }
        };
        ended.push((answered, close));
    }

    assert_eq!(
        ended,
        [
            (
                vec![(json!(1), true), (json!(2), true)],
                Some(CloseCode::Away)
            ),
            (vec![(json!(1), true)], None),
        ]
    );
    assert!(TcpStream::connect(address).await.is_err());
    assert!(!daemon.shutdown.is_requested());
    serving.abort();
}
