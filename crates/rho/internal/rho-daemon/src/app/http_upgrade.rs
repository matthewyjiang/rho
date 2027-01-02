//! Upgrading an HTTP server (`rho mcp serve --http`, `rho daemon serve --http`)
//! in place, as the daemon upgrades (`daemon::Executable`): once `rho update`
//! replaced the server's executable with one that proves itself rho, the
//! server stops accepting connections, drains work under way, and moves onto
//! the replacement. On Unix it re-executes the replacement as the same
//! process, and hands the new binary its listening
//! socket (`--listener-fd`), so a client that connects meanwhile waits in the
//! backlog instead of finding nothing there, and a service manager sees the
//! same process.
//!
//! A replacement older than the running server, as after a rollback, may
//! predate `--listener-fd` and `--predecessor`, so it is told neither: the
//! server closes its socket as it moves, and the replacement listens anew.
//!
//! Windows can neither replace a process with another program nor hand a
//! child a listening socket, so there the server closes its socket, starts
//! the replacement as a new process with the same arguments, the console
//! and the output streams it has, and exits. The replacement waits for it
//! to exit (`--predecessor`), as a restarted daemon does, then listens
//! anew: a client that connects in between is refused and connects again.
//!
//! A server of a Scoop install runs from a copy instead ([`move_to_copy`]),
//! as the daemon does, since Scoop will not update rho while a process runs
//! from its directory. The copy watches the installed path (`--copy-of`),
//! and an upgrade runs that path, which moves onto a fresh copy in turn.

use std::{
    ffi::OsString,
    future::Future,
    io,
    net::{SocketAddr, TcpListener},
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use anyhow::Context as _;
use rho_sdk::CancellationToken;
use tokio::sync::{watch, Notify};

use rho_daemon_link::daemon::Executable;

/// The hidden flag that hands a re-executed server its listening socket.
const LISTENER_FD_FLAG: &str = "--listener-fd";

/// The hidden flag that names, on Windows, the server a relaunched one took
/// over from, whose exit it waits for before it listens.
const PREDECESSOR_FLAG: &str = "--predecessor";

/// The hidden flag that tells a server it runs a copy of the rho at the
/// path it names ([`move_to_copy`]), which it watches for upgrades in place
/// of its own file.
const COPY_OF_FLAG: &str = "--copy-of";

/// The flags a person never gives.
const HIDDEN_FLAGS: &[&str] = &[LISTENER_FD_FLAG, PREDECESSOR_FLAG, COPY_OF_FLAG];

/// The options a person gave this process after `serve`, for a shell.
pub fn serve_options() -> String {
    let options = without(std::env::args_os(), HIDDEN_FLAGS).into_iter();
    let options = options.skip_while(|arg| arg != "serve").skip(1);
    let options: Vec<_> = options
        .map(|option| crate::update::shell_quote(&option.to_string_lossy()))
        .collect();
    options.join(" ")
}

/// How often the server checks whether its executable was replaced.
//
// Matches the daemon's interval (`UPGRADE_CHECK_INTERVAL`): one `stat(2)` of
// the executable (~microseconds), bounding how long a server runs a replaced
// binary before it drains.
const CHECK_INTERVAL: Duration = Duration::from_secs(1);

/// How an HTTP server upgrades in place: its log label, the executable it
/// watches, and the arguments it re-executes the replacement with.
pub struct Upgrade {
    label: &'static str,
    executable: Executable,
    args: Vec<OsString>,
}

impl Upgrade {
    /// Upgrades of `executable`, re-executed with `args`, the arguments the
    /// server started with after its program.
    pub fn new(
        label: &'static str,
        executable: Executable,
        args: impl Iterator<Item = OsString>,
    ) -> Self {
        Self {
            label,
            executable,
            args: without(args, HIDDEN_FLAGS),
        }
    }

    /// Resolves with the replacement's version once the executable was
    /// replaced by a binary that proves itself rho. Keep one such future
    /// for the server's life: it runs each replacement once.
    pub(crate) async fn replaced(&self) -> String {
        let executable = &self.executable;
        let mut checks = tokio::time::interval(CHECK_INTERVAL);
        checks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // The replacement last probed to an answer, so each is run once; one
        // that could not run at all is tried again.
        let mut probed = None;
        loop {
            checks.tick().await;
            let Some(replacement) = executable.replacement() else {
                probed = None;
                continue;
            };
            if probed == Some(replacement.identity) {
                continue;
            }
            match executable.probe().await {
                Ok(version) => return version,
                Err(error) if error.is_transient() => {
                    tracing::debug!(target: "rho_coding_agent::app::http_upgrade", %error, "could not probe the server's replaced executable; trying again");
                }
                Err(error) => {
                    eprintln!(
                        "{}: {} was replaced by a file that is not rho ({error}); not upgrading",
                        self.label,
                        executable.path().display()
                    );
                    probed = Some(replacement.identity);
                }
            }
        }
    }

    /// Moves onto the replacement, `version`, handing it `listener` (Unix)
    /// or this process's pid (Windows) unless it is older than this server.
    /// Returns only with why that failed.
    pub(crate) fn relaunch(self, listener: TcpListener, version: &str) -> anyhow::Error {
        let running = env!("RHO_APP_VERSION");
        let older = rho_daemon_link::version::version_is_newer(running, version);
        if older {
            eprintln!(
                "{}: {version} is older than {running} and may not know how this server hands over; it listens anew",
                self.label
            );
        }
        let path = self.executable.path();
        #[cfg(unix)]
        let error = unix::relaunch((!older).then_some(&listener), path, self.args);
        #[cfg(windows)]
        let error = windows::relaunch(
            (self.label, version),
            listener,
            (!older).then(std::process::id),
            path,
            self.args,
        );
        anyhow::Error::new(error).context(format!("could not run {} to upgrade", path.display()))
    }
}

/// Moves a server onto a copy of `executable` staged in `dir`, as a Scoop
/// install's runs (`daemon::RunFrom::Copy`): runs the copy with `args`, the
/// arguments this server started with, and `--copy-of watched`, the path
/// the copy watches for upgrades. On Unix the copy re-executes as this
/// process; on Windows it starts in this process's console, with its output
/// streams, and this process exits. Returns only with why that failed.
///
/// Call it before [`take_over`]: the copy takes over what an upgrade handed
/// this process, as `--listener-fd` and `--predecessor` in `args` say, and
/// on Unix the socket stays open across the exec only until `take_over`
/// adopts it, which closes it on exec.
pub fn move_to_copy(
    label: &str,
    executable: &Path,
    watched: &Path,
    dir: &Path,
    args: impl Iterator<Item = OsString>,
) -> anyhow::Error {
    let copy = match rho_daemon_link::daemon::stage_executable_copy(executable, dir) {
        Ok(copy) => copy,
        Err(error) => {
            return anyhow::Error::new(error).context(format!(
                "could not copy {} to {} to run from",
                executable.display(),
                dir.display()
            ))
        }
    };
    let mut args: Vec<OsString> = args.collect();
    args.extend([COPY_OF_FLAG.into(), watched.into()]);
    let why = format!("so {} can be updated while it runs", watched.display());
    #[cfg(unix)]
    let error = {
        eprintln!("{label}: running from a copy, {}, {why}", copy.display());
        unix::relaunch(/*handed*/ None, &copy, args)
    };
    #[cfg(windows)]
    let error = windows::hand_over(&copy, args, |pid| {
        format!(
            "{label}: started a copy, {}, as process {pid} {why}; exiting",
            copy.display()
        )
    });
    anyhow::Error::new(error).context(format!("could not run {}", copy.display()))
}

/// What a server an upgrade started takes over from the one before it:
/// on Unix the listening socket handed as `listener_fd`, which it returns;
/// on Windows the wait for `predecessor` to exit. Call before anything this
/// process starts could inherit the socket.
pub async fn take_over(
    listener_fd: Option<i32>,
    predecessor: Option<u32>,
) -> anyhow::Result<Option<TcpListener>> {
    let listener = listener_fd
        .map(|fd| {
            inherit_listener(fd)
                .with_context(|| format!("could not take over the listening socket {fd}"))
        })
        .transpose()?;
    if let Some(pid) = predecessor {
        wait_for_predecessor(pid).await?;
    }
    Ok(listener)
}

/// The listening socket a re-executing server handed this one as `fd`,
/// with `--listener-fd`.
fn inherit_listener(fd: i32) -> io::Result<TcpListener> {
    #[cfg(unix)]
    {
        let listener = TcpListener::from(rho_daemon_link::daemon::adopt(fd)?);
        listener.local_addr()?;
        listener.set_nonblocking(true)?;
        Ok(listener)
    }
    #[cfg(not(unix))]
    Err(io::Error::other(format!(
        "a server hands on its listening socket only on Unix, not {LISTENER_FD_FLAG} {fd}"
    )))
}

/// Waits for the server this one took over from on Windows, process `pid`
/// (`--predecessor`), to exit, so nothing it still holds, as `rho mcp
/// serve`'s watch store, is held twice. It closed its listening socket
/// before it started this one, so a wait that runs out says so and goes
/// on: listening still fails loudly if the address is held.
async fn wait_for_predecessor(pid: u32) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        if let Err(error) =
            tokio::task::spawn_blocking(move || rho_daemon_link::daemon::wait_for_exit(pid)).await?
        {
            eprintln!("rho: taking over anyway: {error}");
        }
        Ok(())
    }
    #[cfg(not(windows))]
    anyhow::bail!(
        "a server takes over from another process only on Windows, not {PREDECESSOR_FLAG} {pid}"
    )
}

/// Validates that an inherited `socket` listens on `address` (allowing port
/// `0` as a wildcard for the requested port) and converts it to a Tokio
/// `TcpListener`.
pub(crate) fn adopted_listener(
    socket: TcpListener,
    address: SocketAddr,
) -> anyhow::Result<tokio::net::TcpListener> {
    let local = socket.local_addr()?;
    if local.ip() != address.ip() || (address.port() != 0 && local.port() != address.port()) {
        anyhow::bail!("the inherited listening socket is on {local}, not on --http {address}");
    }
    Ok(tokio::net::TcpListener::from_std(socket)?)
}

/// Draining an HTTP server for an upgrade: the calls under way, and the signal
/// that tells each connection to close after the call it serves.
pub(crate) struct Drain {
    calls: InFlight,
    begin: watch::Sender<bool>,
    /// Cancelled to end whatever settling left open, where the process goes
    /// on without the server.
    pub(crate) over: CancellationToken,
}

impl Drain {
    pub(crate) fn new() -> Self {
        Self {
            calls: InFlight::default(),
            begin: watch::Sender::new(false),
            over: CancellationToken::new(),
        }
    }

    /// The calls under way, for a connection to count its calls in, or itself
    /// for as long as it may carry one.
    pub(crate) fn calls(&self) -> InFlight {
        self.calls.clone()
    }

    /// Resolves once draining began, so a connection closes after the call
    /// it serves and the client's next call lands on the replacement.
    pub(crate) fn began(&self) -> impl Future<Output = ()> + Send + 'static {
        let mut begin = self.begin.subscribe();
        async move { drop(begin.wait_for(|began| *began).await) }
    }

    /// Tells every connection to close after the call it serves, then waits
    /// for the calls under way, at most `timeout`. Returns how many are still
    /// under way: zero once they all ended.
    pub(crate) async fn settle(&self, timeout: Duration) -> usize {
        self.begin.send_replace(true);
        self.calls.drained(timeout).await;
        self.calls.count()
    }

    /// Waits for the calls under way, at most `timeout`, then re-executes
    /// `upgrade`'s replacement, `version`, handing it `listener`, which the
    /// caller stopped accepting on. Returns only with why that failed.
    pub(crate) async fn finish(
        &self,
        upgrade: Upgrade,
        version: &str,
        listener: tokio::net::TcpListener,
        timeout: Duration,
    ) -> anyhow::Error {
        // Begun before announcing it, so a call that ends once a client sees
        // the announcement already finds its connection told to close.
        self.begin.send_replace(true);
        eprintln!(
            "{}: upgrading to {version} in place once the calls under way end",
            upgrade.label
        );
        let left = self.settle(timeout).await;
        if left > 0 {
            eprintln!(
                "{}: {left} still under way after {timeout:?}; cutting them short to upgrade",
                upgrade.label,
            );
        }
        match listener.into_std() {
            Ok(listener) => upgrade.relaunch(listener, version),
            Err(error) => {
                anyhow::Error::new(error).context("could not hand on the listening socket")
            }
        }
    }
}

/// The calls under way, which an upgrade waits for.
#[derive(Clone, Default)]
pub(crate) struct InFlight {
    count: Arc<AtomicUsize>,
    /// Wakes a drain each time a call ends.
    ended: Arc<Notify>,
}

/// One call under way, or a connection that may carry one, until dropped.
pub(crate) struct Call(InFlight);

impl InFlight {
    /// Counts a call under way until the returned guard drops.
    pub(crate) fn enter(&self) -> Call {
        self.count.fetch_add(1, Ordering::SeqCst);
        Call(self.clone())
    }

    fn count(&self) -> usize {
        self.count.load(Ordering::SeqCst)
    }

    /// Resolves once no call is under way, or after `timeout`.
    async fn drained(&self, timeout: Duration) {
        let _ = tokio::time::timeout(timeout, async {
            loop {
                let ended = self.ended.notified();
                if self.count() == 0 {
                    return;
                }
                ended.await;
            }
        })
        .await;
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        self.0.count.fetch_sub(1, Ordering::SeqCst);
        self.0.ended.notify_waiters();
    }
}

/// `args` without `flags`, hidden flags an earlier upgrade or move onto a
/// copy added, each with its value.
fn without(args: impl Iterator<Item = OsString>, flags: &[&str]) -> Vec<OsString> {
    let mut kept = Vec::new();
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        if flags.iter().any(|flag| arg == *flag) {
            args.next();
        } else {
            kept.push(arg);
        }
    }
    kept
}

#[cfg(unix)]
mod unix {
    use std::{
        ffi::OsString,
        io,
        net::TcpListener,
        os::{
            fd::{AsFd, AsRawFd},
            unix::process::CommandExt,
        },
        path::Path,
        process::Command,
    };

    use super::LISTENER_FD_FLAG;
    use rho_daemon_link::daemon::{reap_exited_children, set_close_on_exec};

    /// Re-executes `executable` as this process with `args`, handing it
    /// `handed`, the listening socket, if any; without one the exec closes
    /// the socket, unless this process has yet to adopt a socket it was
    /// handed itself, which stays open for the new program. Returns only if
    /// that failed.
    pub(super) fn relaunch(
        handed: Option<&TcpListener>,
        executable: &Path,
        args: Vec<OsString>,
    ) -> io::Error {
        let socket = handed.map(AsFd::as_fd);
        // From here until the exec, a child another thread starts inherits
        // the socket too, as with the daemon's handoff; the window is the
        // two calls below.
        if let Some(Err(error)) =
            socket.map(|socket| set_close_on_exec(socket, /*close*/ false))
        {
            return error;
        }
        reap_exited_children();
        let mut command = Command::new(executable);
        command.args(args);
        if let Some(socket) = socket {
            command
                .arg(LISTENER_FD_FLAG)
                .arg(socket.as_raw_fd().to_string());
        }
        let error = command.exec();
        if let Some(socket) = socket {
            let _ = set_close_on_exec(socket, /*close*/ true);
        }
        error
    }
}

#[cfg(windows)]
mod windows {
    use std::{ffi::OsString, io, net::TcpListener, path::Path, process::Command};

    use super::PREDECESSOR_FLAG;

    /// Closes `listener`, then starts `executable` with `args` in this
    /// process's console, with its output streams, and exits; `predecessor`,
    /// this process's pid, tells it to wait for that exit before it
    /// listens. `(label, version)` name the server and the replacement in
    /// the line saying so. Returns only if the replacement did not start.
    pub(super) fn relaunch(
        (label, version): (&str, &str),
        listener: TcpListener,
        predecessor: Option<u32>,
        executable: &Path,
        args: Vec<OsString>,
    ) -> io::Error {
        drop(listener);
        let mut args = args;
        if let Some(pid) = predecessor {
            args.extend([PREDECESSOR_FLAG.into(), pid.to_string().into()]);
        }
        hand_over(executable, args, |pid| {
            format!("{label}: started {version} as process {pid} to take over; exiting")
        })
    }

    /// Starts `executable` with `args` in this process's console, with its
    /// output streams, prints the line `started` makes of its pid, and
    /// exits. Returns only if it did not start.
    pub(super) fn hand_over(
        executable: &Path,
        args: Vec<OsString>,
        started: impl FnOnce(u32) -> String,
    ) -> io::Error {
        match Command::new(executable).args(args).spawn() {
            Ok(child) => {
                eprintln!("{}", started(child.id()));
                // As a Unix exec would, without running this process's
                // destructors: whatever it ran is done.
                std::process::exit(0)
            }
            Err(error) => error,
        }
    }
}

#[cfg(test)]
#[path = "http_upgrade_tests.rs"]
mod tests;
