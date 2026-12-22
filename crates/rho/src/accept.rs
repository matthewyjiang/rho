//! The rule every accept loop that serves people follows when an accept
//! fails: whether that was one connection's doing, a shortage the server
//! waits out, or a broken listener, which ends the server. The daemon's
//! endpoint, `rho daemon serve --http` and `rho mcp serve --http` share it.

use std::{fmt, future::Future, io, net::SocketAddr, pin::pin, time::Duration};

use tokio::{
    net::{TcpListener, TcpStream},
    time::{sleep_until, Instant},
};

/// How long an accept loop waits, once the process or the machine ran out of
/// something accepting needs, before it tries again.
//
// The connection it could not take stays in the listener's queue, so the
// next accept fails at once too, and a loop that did not wait would use a
// whole core. Nothing tells a process when the files that ran out are free
// again: other processes, or any part of this one, may hold them. So the loop
// asks 10 times a second, each a system call that fails within a microsecond
// (Linux). A client waits at most this much longer than it has to, well within
// the 5 s a Windows client waits for a busy pipe (`PIPE_BUSY_TIMEOUT`).
const RETRY_INTERVAL: Duration = Duration::from_millis(100);

/// What an accept loop says about a shortage: once as it starts, however
/// many accepts it fails, and once as it ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Notice {
    /// No connection can be taken until some of this is free again.
    Out(Shortage),
    /// Connections are taken again.
    Resumed,
}

impl fmt::Display for Notice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Out(shortage) => write!(
                f,
                "out of {shortage}; new connections wait until some are free"
            ),
            Self::Resumed => f.write_str("taking new connections again"),
        }
    }
}

/// What ran out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Shortage {
    /// This process has as many files open as it may, `limit`.
    ProcessFiles { limit: String },
    /// Every process on the machine together has.
    #[cfg(unix)]
    MachineFiles,
    /// The memory or handles the system keeps connections in.
    SystemResources,
}

impl fmt::Display for Shortage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ProcessFiles { limit } => {
                write!(f, "open files for this process (its limit is {limit})")
            }
            #[cfg(unix)]
            Self::MachineFiles => f.write_str("open files on the whole machine"),
            Self::SystemResources => f.write_str("system resources for connections"),
        }
    }
}

impl Shortage {
    #[cfg(unix)]
    fn of(error: &io::Error) -> Option<Self> {
        match error.raw_os_error()? {
            libc::EMFILE => Some(Self::ProcessFiles {
                limit: open_file_limit(),
            }),
            libc::ENFILE => Some(Self::MachineFiles),
            libc::ENOBUFS | libc::ENOMEM => Some(Self::SystemResources),
            _ => None,
        }
    }

    /// A named pipe fails with the `ERROR_*` codes, as it creates the
    /// instance the client after this one connects to; a TCP socket with the
    /// `WSA*` ones. Windows caps a process at some 16 million handles, so
    /// memory runs out first.
    #[cfg(windows)]
    fn of(error: &io::Error) -> Option<Self> {
        use windows_sys::Win32::{
            Foundation::{
                ERROR_COMMITMENT_LIMIT, ERROR_NOT_ENOUGH_MEMORY, ERROR_NOT_ENOUGH_QUOTA,
                ERROR_NO_SYSTEM_RESOURCES, ERROR_OUTOFMEMORY, ERROR_TOO_MANY_OPEN_FILES,
            },
            Networking::WinSock::{WSAEMFILE, WSAENOBUFS},
        };
        let code = error.raw_os_error()?;
        if code == WSAEMFILE || code == ERROR_TOO_MANY_OPEN_FILES as i32 {
            return Some(Self::ProcessFiles {
                limit: "set by Windows".to_owned(),
            });
        }
        let resources = [
            ERROR_COMMITMENT_LIMIT,
            ERROR_NOT_ENOUGH_MEMORY,
            ERROR_NOT_ENOUGH_QUOTA,
            ERROR_NO_SYSTEM_RESOURCES,
            ERROR_OUTOFMEMORY,
        ];
        (code == WSAENOBUFS || resources.iter().any(|&resource| code == resource as i32))
            .then_some(Self::SystemResources)
    }
}

/// The files this process may have open, for people.
#[cfg(unix)]
fn open_file_limit() -> String {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` is a valid rlimit for the call to fill in.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return "unknown".to_owned();
    }
    limit.rlim_cur.to_string()
}

/// Accept errors caused by one connection rather than by the listener.
fn is_one_connections(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::Interrupted
            | io::ErrorKind::WouldBlock
    )
}

/// What an accept loop listens on. `accept` must be cancel safe, and must
/// fail, not wait, while a shortage keeps it from taking a connection.
pub(crate) trait Listen {
    type Connection;

    /// The next connection.
    fn accept(&mut self) -> impl Future<Output = io::Result<Self::Connection>> + Send;
}

impl Listen for &TcpListener {
    type Connection = (TcpStream, SocketAddr);

    fn accept(&mut self) -> impl Future<Output = io::Result<Self::Connection>> + Send {
        TcpListener::accept(self)
    }
}

/// One accept loop's connections, taken through [`Self::next`]. It tells
/// `notify` each [`Notice`].
pub(crate) struct Accepting<N> {
    notify: N,
    /// When to try again, while something is out.
    retry_at: Option<Instant>,
}

impl<N: FnMut(Notice)> Accepting<N> {
    pub(crate) fn new(notify: N) -> Self {
        Self {
            notify,
            retry_at: None,
        }
    }

    /// The next connection on `listener`. It skips a connection that failed
    /// on its own and waits out a shortage; an error means the listener is
    /// broken. Cancel safe: a wait cut short goes on in the next call.
    pub(crate) async fn next<L: Listen>(&mut self, listener: &mut L) -> io::Result<L::Connection> {
        loop {
            if let Some(retry_at) = self.retry_at {
                sleep_until(retry_at).await;
            }
            let mut accepted = pin!(listener.accept());
            let accepted = tokio::select! {
                biased;
                accepted = &mut accepted => accepted,
                // It found no connection waiting rather than fail, so
                // nothing is out any more.
                () = std::future::ready(()), if self.retry_at.is_some() => {
                    self.resumed();
                    accepted.await
                }
            };
            match accepted {
                Ok(connection) => {
                    self.resumed();
                    return Ok(connection);
                }
                Err(error) if is_one_connections(&error) => {
                    tracing::debug!(%error, "accept failed");
                }
                Err(error) => {
                    let Some(shortage) = Shortage::of(&error) else {
                        return Err(error);
                    };
                    let retry_at = Instant::now() + RETRY_INTERVAL;
                    if self.retry_at.replace(retry_at).is_none() {
                        (self.notify)(Notice::Out(shortage));
                    }
                }
            }
        }
    }

    fn resumed(&mut self) {
        if self.retry_at.take().is_some() {
            (self.notify)(Notice::Resumed);
        }
    }
}

#[cfg(test)]
#[path = "accept_tests.rs"]
mod tests;
