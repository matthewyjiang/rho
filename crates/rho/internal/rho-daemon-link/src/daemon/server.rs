//! The daemon's listener and accept loop. What the daemon answers comes
//! from the [`Service`] its caller passes to [`BoundDaemon::serve`]. A
//! restart ends in [`Restarting::relaunch`], which runs the daemon's binary
//! again as the platform restarts a daemon; where that keeps the listener
//! and the lock, the new run serves them again ([`rebind`]).

use std::{
    ffi::OsString,
    fs,
    future::Future,
    io,
    net::TcpListener,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use rho_local_ipc::Listen;
use rho_protocol::{BuildId, DaemonInfo, FrameError, Service, PROTOCOL_VERSION};
use rho_sdk::CancellationToken;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    task::JoinSet,
};

use super::{
    executable::Executable,
    lock::{self, DaemonLock, DaemonRecord},
    paths::DaemonPaths,
    pipe::{PipeListener, Piped},
    platform::{self, Accepted, Listener},
    reverse::{self, Opened, ReverseChannels, ReverseKey},
    served_here::ServedHere,
    shutdown::{Ending, Shutdown},
};
use rho_other_agents::accept::Accepting;

/// A daemon that owns its socket and is ready to serve.
pub struct BoundDaemon {
    listener: Listener,
    paths: DaemonPaths,
    started_at: u64,
    /// What a reverse channel to this daemon opens with.
    reverse_key: ReverseKey,
    // Handed to the caller in [`Served`] once serving ends.
    lock: DaemonLock,
}

/// How [`BoundDaemon::serve`] ended. It still holds the daemon lock, so the
/// caller can finish its own shutdown, such as saving the turns it hosts,
/// before another daemon may start and before `rho daemon stop` reports the
/// daemon gone.
#[must_use = "dropping Served releases the daemon lock"]
pub enum Served {
    /// Serving ended for a stop, or failed; the socket is gone.
    Stopped {
        result: io::Result<()>,
        lock: DaemonLock,
    },
    /// Serving ended for a restart. Boxed: it carries the daemon's paths.
    Restarting(Box<Restarting>),
}

/// A daemon that stopped serving to restart: it still holds the listener,
/// whose backlog keeps the clients that connect meanwhile waiting.
pub struct Restarting {
    pub(super) lock: DaemonLock,
    pub(super) listener: Listener,
    pub(super) paths: DaemonPaths,
    /// Until the listener goes, what of this process connects to it is told
    /// that no daemon runs.
    pub(super) here: ServedHere,
}

impl Served {
    /// Releases the daemon lock, after removing the socket and info file a
    /// restart kept, and returns whether serving failed.
    pub fn release(self) -> io::Result<()> {
        match self {
            Self::Stopped { result, lock } => {
                drop(lock);
                result
            }
            Self::Restarting(restarting) => {
                restarting.release();
                Ok(())
            }
        }
    }
}

impl Restarting {
    /// Stops listening, removes the socket and the info file, and releases
    /// the lock, so the next client starts a new daemon.
    pub(super) fn release(self) {
        let Self {
            lock,
            listener,
            paths,
            here,
        } = self;
        drop(listener);
        remove_daemon_files(&paths);
        drop(here);
        drop(lock);
    }

    /// Runs `executable` again in this daemon's place, with the arguments
    /// `args` makes of the handoff token, if the platform's restart passes
    /// the new run one. `Ok` once another process is that run, and this one
    /// should exit; where the restart replaces this process instead, it
    /// returns only an error. Either way an error comes once the lock is
    /// released and the socket removed, so the next client starts a new
    /// daemon.
    ///
    /// The new run also gets the sockets of `network`, the addresses this
    /// daemon listened on, where the platform's restart passes them; the
    /// caller hands them only to a binary that knows how to take them
    /// ([`Executable::takes_network_sockets`]).
    pub fn relaunch(
        self,
        executable: &Executable,
        network: Vec<TcpListener>,
        args: impl FnOnce(Option<String>) -> Vec<OsString>,
    ) -> io::Result<()> {
        platform::relaunch(self, executable.path(), network, args)
    }
}

/// What a restarted daemon takes over from its predecessor.
pub struct Handed {
    pub lock: DaemonLock,
    /// The daemon's listener; none where a restart keeps none, and the
    /// caller binds one as any daemon does.
    pub socket: Option<Inherited>,
    /// The sockets the predecessor listened on for the network, whichever
    /// addresses they are on.
    pub network: Vec<TcpListener>,
}

/// Takes over what the handoff `token` names, for a daemon its predecessor
/// restarted with one, before anything else this process starts could
/// inherit it.
pub fn take_handoff(paths: &DaemonPaths, token: &str) -> io::Result<Handed> {
    let platform::TakenOver {
        lock,
        socket,
        network,
    } = platform::take_handoff(paths, token)?;
    Ok(Handed {
        lock: DaemonLock::adopt(lock)?,
        socket: socket.map(Inherited),
        network,
    })
}

/// The listener a restarted daemon inherited, checked to be this home's;
/// [`rebind`] serves it.
pub struct Inherited(Listener);

/// Binds the daemon socket and publishes the info file.
///
/// Taking the [`DaemonLock`] proves no other daemon serves this rho home, and
/// the socket and info file belong to this home alone, so the ones a crashed
/// daemon left behind are removed before binding. The runtime directory must
/// already be prepared.
pub fn bind(paths: &DaemonPaths, lock: DaemonLock) -> io::Result<BoundDaemon> {
    match fs::remove_file(&paths.info_file) {
        Ok(()) => {
            tracing::info!(target: "rho_coding_agent::daemon::server", path = %paths.info_file.display(), "removed stale daemon file");
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    // Before the socket, so no bridge that reached it reads an older key.
    let reverse_key = ReverseKey::mint(&paths.reverse_key)?;
    let listener = Listener::bind(paths)?;
    publish(paths, listener, reverse_key, lock, "rho daemon listening")
}

/// Serves the listener the daemon this process restarted from handed it,
/// with its lock, and publishes this binary's info file. Connections that
/// waited in the listener's backlog meanwhile are accepted first.
pub fn rebind(
    paths: &DaemonPaths,
    lock: DaemonLock,
    Inherited(listener): Inherited,
) -> io::Result<BoundDaemon> {
    // The key the listener's daemon minted, which a bridge that reached
    // the socket meanwhile, its connection waiting in the backlog, sent.
    let reverse_key = match ReverseKey::read(&paths.reverse_key) {
        Ok(key) => key,
        Err(error) => {
            tracing::warn!(target: "rho_coding_agent::daemon::server", %error, "could not read the reverse channel key; minting a new one");
            ReverseKey::mint(&paths.reverse_key)?
        }
    };
    publish(
        paths,
        listener,
        reverse_key,
        lock,
        "rho daemon re-executed in place",
    )
}

/// Writes the info file for the daemon `listener` serves.
fn publish(
    paths: &DaemonPaths,
    listener: Listener,
    reverse_key: ReverseKey,
    lock: DaemonLock,
    message: &'static str,
) -> io::Result<BoundDaemon> {
    let started_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since_epoch| since_epoch.as_secs());
    lock::write_record(
        paths,
        &DaemonRecord {
            pid: std::process::id(),
            version: env!("RHO_APP_VERSION").to_owned(),
            protocol: PROTOCOL_VERSION,
            started_at,
            socket: paths.socket.clone(),
            session: platform::login_session(),
        },
    )?;
    tracing::info!(target: "rho_coding_agent::daemon::server",
        pid = std::process::id(),
        version = env!("RHO_APP_VERSION"),
        socket = %paths.socket.display(),
        "{message}"
    );
    Ok(BoundDaemon {
        listener,
        paths: paths.clone(),
        started_at,
        reverse_key,
        lock,
    })
}

impl Listen for Listener {
    type Connection = Accepted;

    fn accept(&mut self) -> impl Future<Output = io::Result<Accepted>> + Send {
        Listener::accept(self)
    }
}

impl BoundDaemon {
    /// Unix seconds when the daemon bound its socket, as published in the
    /// info file.
    pub fn started_at(&self) -> u64 {
        self.started_at
    }

    /// Accepts connections and routes their requests to `service` until
    /// `shutdown` is requested, by the service (on `rho/daemon/stop` or
    /// `rho/daemon/restart`) or by the caller (for example on a signal).
    /// A connection that opens as a reverse channel goes to `reverse`
    /// instead ([`super::reverse`]), which owns it from then on. What `pipes`
    /// opens is served as a connection is, until shutdown is requested, from
    /// when opening one fails.
    ///
    /// Shutdown is graceful: stop accepting, await `before_closing` with how
    /// the daemon ends, which may still use the open connections, as linked
    /// machines' goodbyes do, let every connection answer the requests it
    /// has already read, giving up after a second on those that only read
    /// ([`rho_protocol::serve_connection`]), then remove the socket and info
    /// file.
    /// A restart keeps both, and the listener, in the returned [`Served`],
    /// which holds the lock until the caller releases it or re-executes.
    pub async fn serve<Svc: Service + 'static, Before: std::future::Future<Output = ()>>(
        self,
        service: Arc<Svc>,
        shutdown: Shutdown,
        mut pipes: PipeListener,
        reverse: ReverseChannels,
        before_closing: impl FnOnce(Ending) -> Before,
    ) -> Served {
        let Self {
            mut listener,
            paths,
            started_at: _,
            reverse_key,
            lock,
        } = self;
        let here = ServedHere::new(&paths.socket, shutdown.token().clone());
        let reverse_key = Arc::new(reverse_key);
        let info = Arc::new(DaemonInfo {
            version: env!("RHO_APP_VERSION").to_owned(),
            pid: std::process::id(),
            build: reported_build(),
        });
        let mut accepting = Accepting::new(
            |notice| tracing::warn!(target: "rho_coding_agent::daemon::server", "{notice}"),
        );
        let mut connections = JoinSet::new();
        // Ends the connections, once the listener is closed or held. A
        // client reconnects as soon as its connection ends, so one that
        // ended first could reach a listener this daemon is about to close.
        let closing = CancellationToken::new();
        let result = loop {
            tokio::select! {
                // First, so a connection made once shutdown was requested is
                // never accepted only to be closed: it waits in the backlog
                // for a restarted daemon, or finds the socket gone.
                biased;
                () = shutdown.requested() => break Ok(()),
                Some(_) = connections.join_next(), if !connections.is_empty() => {}
                Some(piped) = pipes.next() => match piped {
                    Piped::Client(stream) => {
                        let client = serve_client(
                            stream,
                            Arc::clone(&info),
                            Arc::clone(&service),
                            closing.clone(),
                        );
                        connections.spawn(client);
                    }
                    Piped::Reverse { peer, stream } => reverse(peer, stream),
                },
                accepted = accepting.next(&mut listener) => match accepted {
                    Ok(stream) => {
                        let service = Arc::clone(&service);
                        let info = Arc::clone(&info);
                        let closing = closing.clone();
                        let reverse = Arc::clone(&reverse);
                        let reverse_key = Arc::clone(&reverse_key);
                        connections.spawn(async move {
                            let opened = tokio::select! {
                                opened = reverse::sort(stream, &reverse_key) => opened,
                                () = closing.cancelled() => return,
                            };
                            let stream = match opened {
                                Ok(Opened::Client(stream)) => stream,
                                Ok(Opened::Reverse { peer, stream }) => {
                                    reverse(peer, Box::new(stream));
                                    return;
                                }
                                Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                                    tracing::warn!(target: "rho_coding_agent::daemon::server", %error, "dropped a reverse channel");
                                    return;
                                }
                                Err(error) => {
                                    tracing::debug!(target: "rho_coding_agent::daemon::server", %error, "dropped a connection that opened wrongly");
                                    return;
                                }
                            };
                            serve_client(stream, info, service, closing).await;
                        });
                    }
                    Err(error) => {
                        tracing::error!(target: "rho_coding_agent::daemon::server", %error, "accept failed; shutting down");
                        shutdown.request(Ending::Stop, |_| {});
                        break Err(error);
                    }
                },
            }
        };
        // Whoever opens a pipe from here on hears that the daemon ends.
        drop(pipes);
        // A stopping daemon closes its socket now, so a client that
        // connects meanwhile finds nothing listening and waits for the lock
        // instead. A restarting one holds it as the platform's restart
        // needs: where the new run inherits the socket, that client waits in
        // its backlog.
        let ending = shutdown.ending();
        let listener = match (&result, ending) {
            (Ok(()), Ending::Restart) => {
                tracing::info!(target: "rho_coding_agent::daemon::server", "rho daemon restarting");
                listener.hold_for_restart();
                Some(listener)
            }
            (_, Ending::Stop | Ending::Restart | Ending::Replace) => {
                tracing::info!(target: "rho_coding_agent::daemon::server", "rho daemon shutting down");
                drop(listener);
                None
            }
        };
        before_closing(ending).await;
        // Connections stop reading now, so this waits only for the requests
        // they have already read: without limit for one that may change
        // something, which the service logs.
        closing.cancel();
        while connections.join_next().await.is_some() {}
        tracing::info!(target: "rho_coding_agent::daemon::server", "rho daemon stopped serving");
        match listener {
            Some(listener) => Served::Restarting(Box::new(Restarting {
                lock,
                listener,
                paths,
                here,
            })),
            None => {
                remove_daemon_files(&paths);
                Served::Stopped { result, lock }
            }
        }
    }
}

/// Serves one client's connection until it ends, or `closing` ends it.
async fn serve_client<S, Svc>(
    stream: S,
    info: Arc<DaemonInfo>,
    service: Arc<Svc>,
    closing: CancellationToken,
) where
    S: AsyncRead + AsyncWrite + Send + 'static,
    Svc: Service + 'static,
{
    match rho_protocol::serve_connection(stream, &info, service, closing.cancelled()).await {
        Ok(()) => {}
        // A budget a client can hit is logged where it is seen.
        Err(error @ FrameError::Stalled { .. }) => {
            tracing::warn!(target: "rho_coding_agent::daemon::server", %error, "dropped a client that stopped reading");
        }
        Err(error) => {
            tracing::debug!(target: "rho_coding_agent::daemon::server", %error, "connection closed with an error")
        }
    }
}

/// The build this process reports as a daemon in every hello's answer: the
/// one its protocol crate was built with. A debug build reports
/// `RHO_TUI_TEST_BUILD_ID` instead when it is set, so a test can run a
/// daemon of another build; an auto-started daemon gets it from the client
/// that starts it, as it gets the other fixture variables.
fn reported_build() -> BuildId {
    #[cfg(debug_assertions)]
    if let Ok(build) = std::env::var("RHO_TUI_TEST_BUILD_ID") {
        return BuildId::new(build);
    }
    BuildId::of_this_crate()
}

/// Removes the socket and the info file, which no daemon serves any more.
fn remove_daemon_files(paths: &DaemonPaths) {
    let removed = [
        (&paths.socket, platform::remove_endpoint(paths)),
        (&paths.info_file, fs::remove_file(&paths.info_file)),
    ];
    for (path, removed) in removed {
        if let Err(error) = removed {
            if error.kind() != io::ErrorKind::NotFound {
                tracing::warn!(target: "rho_coding_agent::daemon::server", path = %path.display(), %error, "could not remove daemon file");
            }
        }
    }
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
