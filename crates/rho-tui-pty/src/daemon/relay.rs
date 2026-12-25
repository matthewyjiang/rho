//! A relay between the sandbox's clients and its daemon, to stop the world at
//! one request: a test then kills the daemon or the client exactly before the
//! daemon hears of it, or after it answered and before the client does.

use std::{
    fs,
    io::{self, BufRead, BufReader, Write},
    net::Shutdown,
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result};

use crate::env::IsolatedHome;

/// Where the relay stops passing messages on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CatchAt {
    /// With the request: the daemon never gets it.
    Request,
    /// With its answer: the daemon did it, and the client never hears so.
    Answer,
}

/// Listens where the daemon did. Once it caught the request, new connections
/// reach the daemon's own socket again.
pub(crate) struct Relay {
    caught: mpsc::Receiver<()>,
}

struct Shared {
    method: String,
    at: CatchAt,
    /// Where clients connect, and where the daemon's own socket is meanwhile.
    socket: PathBuf,
    moved: PathBuf,
    caught: mpsc::Sender<()>,
}

impl Relay {
    /// Takes the running daemon's socket over until a client sends `method`.
    pub(crate) fn catch(home: &IsolatedHome, method: &str, at: CatchAt) -> Result<Self> {
        let socket = home.daemon_socket().context("no daemon listens")?;
        let moved = socket.with_file_name("moved.sock");
        fs::rename(&socket, &moved)?;
        let listener = UnixListener::bind(&socket)?;
        // rho refuses a socket that others could open.
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
        let (sender, caught) = mpsc::channel();
        let shared = Arc::new(Shared {
            method: method.into(),
            at,
            socket,
            moved,
            caught: sender,
        });
        std::thread::spawn(move || {
            for client in listener.incoming().map_while(io::Result::ok) {
                let Ok(daemon) = UnixStream::connect(&shared.moved) else {
                    return;
                };
                shared.pass(client, daemon);
            }
        });
        Ok(Self { caught })
    }

    pub(crate) fn wait_until_caught(&self, timeout: Duration) -> Result<()> {
        self.caught
            .recv_timeout(timeout)
            .context("the client never sent the request to catch")
    }
}

impl Shared {
    fn pass(self: &Arc<Self>, client: UnixStream, daemon: UnixStream) {
        let (Ok(from_client), Ok(from_daemon)) = (client.try_clone(), daemon.try_clone()) else {
            return;
        };
        // The id of the request caught, once there is one.
        let caught = Arc::new(Mutex::new(None));
        let (shared, id) = (Arc::clone(self), Arc::clone(&caught));
        std::thread::spawn(move || {
            pass_lines(from_client, daemon, |message| {
                let mut id = id.lock().expect("no relay thread panics");
                if id.is_some() {
                    return false;
                }
                if message["method"] != shared.method.as_str() {
                    return true;
                }
                *id = Some(message["id"].clone());
                if shared.at == CatchAt::Request {
                    shared.give_the_socket_back();
                }
                shared.at == CatchAt::Answer
            });
        });
        let shared = Arc::clone(self);
        std::thread::spawn(move || {
            pass_lines(from_daemon, client, |message| {
                let id = caught.lock().expect("no relay thread panics");
                let Some(id) = id.as_ref() else {
                    return true;
                };
                if shared.at == CatchAt::Answer && message["id"] == *id {
                    shared.give_the_socket_back();
                }
                false
            });
        });
    }

    fn give_the_socket_back(&self) {
        fs::rename(&self.moved, &self.socket).expect("the daemon's socket moves back");
        // The test that waits for it may have failed meanwhile.
        let _ = self.caught.send(());
    }
}

/// Passes each line on that `passes` says to, and the end of the stream.
fn pass_lines(
    from: UnixStream,
    mut to: UnixStream,
    mut passes: impl FnMut(&serde_json::Value) -> bool,
) {
    for line in BufReader::new(from).split(b'\n').map_while(io::Result::ok) {
        let message = serde_json::from_slice(&line).unwrap_or_default();
        if passes(&message) && to.write_all(&[&line[..], b"\n"].concat()).is_err() {
            break;
        }
    }
    let _ = to.shutdown(Shutdown::Both);
}
