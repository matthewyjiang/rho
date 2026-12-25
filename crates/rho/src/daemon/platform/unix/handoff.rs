//! Restarting in place (#1713): the daemon re-executes its binary as the
//! same process and hands it its lock and its listening sockets, as open
//! descriptors the exec keeps.
//!
//! Holding both through the exec is what makes the restart invisible: no
//! other daemon can take the lock in the gap, and a client that connects
//! meanwhile waits in the socket's backlog until the new binary accepts it,
//! instead of finding nothing listening.

use std::{
    ffi::OsString,
    fmt,
    fs::{self, File},
    io,
    net::TcpListener,
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd},
        unix::{fs::MetadataExt, net::UnixListener as StdUnixListener, process::CommandExt},
    },
    path::Path,
    process::Command,
    str::FromStr,
};

use tokio::net::UnixListener;

use super::endpoint::Listener;
use crate::daemon::{own_service, paths::DaemonPaths, platform::TakenOver, server::Restarting};

/// The descriptors a re-executed daemon inherits, as the handoff token
/// `<lock>:<socket>` names them, in the form its [`fmt::Display`] and
/// [`FromStr`] agree on. A daemon that listens on the network adds those
/// sockets, `<lock>:<socket>:<fd>,<fd>`; without any the token is the one
/// every rho reads. An earlier rho reads no other, so only one that knows
/// them is handed any ([`Executable::takes_network_sockets`]).
///
/// [`Executable::takes_network_sockets`]: crate::daemon::Executable::takes_network_sockets
#[derive(Clone, Debug, PartialEq, Eq)]
struct Handoff {
    lock: RawFd,
    socket: RawFd,
    network: Vec<RawFd>,
}

impl fmt::Display for Handoff {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}:{}", self.lock, self.socket)?;
        for (at, fd) in self.network.iter().enumerate() {
            write!(formatter, "{}{fd}", if at == 0 { ':' } else { ',' })?;
        }
        Ok(())
    }
}

impl FromStr for Handoff {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let parse = |fd: &str| {
            fd.parse::<RawFd>()
                .ok()
                .filter(|fd| *fd > 2)
                .ok_or_else(|| format!("{fd:?} is not an inherited descriptor"))
        };
        let (lock, sockets) = value
            .split_once(':')
            .ok_or_else(|| format!("expected <lock>:<socket>, got {value:?}"))?;
        let (socket, network) = match sockets.split_once(':') {
            Some((socket, network)) => (socket, network.split(',').map(parse).collect()),
            None => (sockets, Ok(Vec::new())),
        };
        Ok(Self {
            lock: parse(lock)?,
            socket: parse(socket)?,
            network: network?,
        })
    }
}

/// Re-executes `executable` as this process with the arguments `args` makes
/// of the handoff token that passes it the daemon lock, the listening
/// socket and the `network` sockets. Returns only if that failed, once it
/// released the lock and removed the socket, so the next client starts a new
/// daemon.
pub(in crate::daemon) fn relaunch(
    restarting: Restarting,
    executable: &Path,
    network: Vec<TcpListener>,
    args: impl FnOnce(Option<String>) -> Vec<OsString>,
) -> io::Result<()> {
    let lock = AsRef::<File>::as_ref(&restarting.lock).as_fd();
    let socket = restarting.listener.socket.as_fd();
    let handoff = Handoff {
        lock: lock.as_raw_fd(),
        socket: socket.as_raw_fd(),
        network: network.iter().map(AsRawFd::as_raw_fd).collect(),
    };
    let kept = [socket, lock]
        .into_iter()
        .chain(network.iter().map(AsFd::as_fd))
        .try_for_each(|fd| set_close_on_exec(fd, /*close*/ false));
    let error = match kept {
        Ok(()) => {
            reap_exited_children();
            tracing::info!(executable = %executable.display(), "re-executing the rho daemon");
            let mut command = Command::new(executable);
            command.args(args(Some(handoff.to_string())));
            own_service::pass_on(&mut command);
            command.exec()
        }
        Err(error) => error,
    };
    tracing::error!(
        executable = %executable.display(),
        %error,
        "could not re-execute the rho daemon; exiting"
    );
    drop(network);
    restarting.release();
    Err(error)
}

/// Runs `copy`, a copy of this rho, as this process, with its arguments.
/// Returns only if that failed.
pub(in crate::daemon) fn run_copy(copy: &Path, _: &DaemonPaths) -> io::Result<()> {
    let mut command = Command::new(copy);
    command.args(std::env::args_os().skip(1));
    own_service::pass_on(&mut command);
    Err(command.exec())
}

/// Reaps the children that already exited, which the exec would leave as
/// zombies: the new binary never waits for what this one started. Also
/// used by `rho mcp serve` re-executing itself.
pub(crate) fn reap_exited_children() {
    loop {
        // SAFETY: a null status pointer is allowed; `WNOHANG` returns at
        // once with 0 while children still run, and -1 once none is left.
        let reaped = unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) };
        if reaped <= 0 {
            return;
        }
    }
}

/// Takes over the lock file and the listening socket the handoff `token`
/// names, for the daemon re-executed with it, before anything else this
/// process starts could inherit them. The lock file is this home's, and the
/// socket is the one of `paths`; connections that waited in its backlog
/// meanwhile are accepted first. A network socket that cannot be taken over
/// is left out, as the daemon can listen on its address anew.
pub(in crate::daemon) fn take_handoff(paths: &DaemonPaths, token: &str) -> io::Result<TakenOver> {
    let handoff: Handoff = token
        .parse()
        .map_err(|error: String| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    // First, so that a daemon that fails here leaves none of them open in
    // what it starts.
    let network = handoff
        .network
        .iter()
        .filter_map(|fd| {
            adopt_network_socket(*fd)
                .inspect_err(|error| {
                    tracing::warn!(%error, fd, "could not take over a network socket");
                })
                .ok()
        })
        .collect();
    let lock = File::from(adopt(handoff.lock)?);
    let inherited = lock.metadata()?;
    let on_disk = fs::symlink_metadata(&paths.lock)?;
    if (inherited.dev(), inherited.ino()) != (on_disk.dev(), on_disk.ino()) {
        return Err(io::Error::other(format!(
            "the inherited lock is not the daemon lock {}",
            paths.lock.display()
        )));
    }
    let listener = StdUnixListener::from(adopt(handoff.socket)?);
    let address = listener.local_addr()?;
    if address.as_pathname() != Some(paths.socket.as_path()) {
        return Err(io::Error::other(format!(
            "inherited descriptor {} is not the daemon socket {}",
            handoff.socket,
            paths.socket.display()
        )));
    }
    listener.set_nonblocking(true)?;
    let listener = Listener::serving(UnixListener::from_std(listener)?);
    Ok(TakenOver {
        lock,
        socket: Some(listener),
        network,
    })
}

fn adopt_network_socket(fd: RawFd) -> io::Result<TcpListener> {
    let listener = TcpListener::from(adopt(fd)?);
    listener.local_addr()?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// Takes ownership of inherited descriptor `fd`, once it is open, and marks
/// it close-on-exec again, so the processes this one starts, such as the
/// daemon's sessions, do not inherit it. Callers adopt each descriptor a
/// predecessor handed them once, at startup: the daemon its lock and
/// socket, and `rho mcp serve` its listening socket.
pub(crate) fn adopt(fd: RawFd) -> io::Result<OwnedFd> {
    // SAFETY: `fcntl(F_GETFD)` takes no pointers; on a descriptor that is
    // not open it fails with EBADF and touches nothing.
    if unsafe { libc::fcntl(fd, libc::F_GETFD) } == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` is open, and nothing else in this process owns it: the
    // predecessor left it open across the exec for this process alone, and
    // each is adopted once, at startup.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    set_close_on_exec(owned.as_fd(), true)?;
    Ok(owned)
}

/// Sets or clears `FD_CLOEXEC` on `fd`. The handoff clears it right before
/// the exec, so the exec keeps the descriptor open.
pub(crate) fn set_close_on_exec(fd: BorrowedFd<'_>, close: bool) -> io::Result<()> {
    let raw = fd.as_raw_fd();
    // SAFETY: `fcntl` with these commands takes no pointers.
    let flags = unsafe { libc::fcntl(raw, libc::F_GETFD) };
    if flags == -1 {
        return Err(io::Error::last_os_error());
    }
    let flags = if close {
        flags | libc::FD_CLOEXEC
    } else {
        flags & !libc::FD_CLOEXEC
    };
    // SAFETY: as above.
    if unsafe { libc::fcntl(raw, libc::F_SETFD, flags) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
