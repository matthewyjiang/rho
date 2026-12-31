//! The rho daemon: one long-lived process per user and rho home that frontends
//! reach over a private local endpoint using the `rho-protocol` JSON-RPC
//! protocol.
//!
//! This module owns the daemon's process plumbing: file layout and
//! permissions ([`DaemonPaths`]), the single-instance lock, the listener and
//! accept loop, client connection and auto-spawn, and restarting in place
//! (#1713): noticing that its executable was replaced ([`Executable`]) and
//! running the replacement in its place. The daemon never learns what a session is:
//! what the daemon answers comes from the `rho_protocol::Service` its caller
//! passes in, which `app::daemon_host` implements. Protocol framing and the
//! handshake live in `rho-protocol`; `app::daemon_cli` wires the host to this
//! transport.
//!
//! Everything that differs between operating systems sits behind the
//! `platform` module: the endpoint, private files, detaching and stopping
//! the process, how a restart hands over, and what an installer may do to
//! a running daemon's executable.
//!
//! Configuration is read per session when a session is created, so config
//! edits apply to new sessions without a restart. Daemon-level settings (the
//! `RHO_LOG` filter, the socket location) are read once at startup and need a
//! restart.

mod client;
mod executable;
mod executable_copy;
mod lock;
mod login_session;
mod paths;
mod pipe;
mod platform;
pub mod reverse;
mod served_here;
mod server;
mod service;
mod shutdown;
mod spawn;
mod spawn_env;
mod stop;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

pub(crate) use client::is_incompatible_handshake;
pub use client::{
    connect, connect_raw, connect_restarting, ConnectAs, ConnectError, Connection,
    DAEMON_RESTART_TIMEOUT,
};
pub use executable::{probe_version, Executable, ProbeError};
pub use executable_copy::stage as stage_executable_copy;
#[cfg(unix)]
pub use lock::runs_for;
pub use lock::{
    acquire as acquire_lock, holder as lock_holder, successor_runs, DaemonLock, LockHolder,
};
use lock::{terminate_recorded_daemon, wait_until_released};
pub use login_session::{restart_moves_into_gui, LoginSession};
pub use paths::{DaemonPaths, SocketFound};
pub use pipe::{pipes, Opener, Pipes};
pub use platform::Stream as RawStream;
pub use served_here::ending_here;
// For an HTTP server an upgrade started on Windows (`app::http_upgrade`).
#[cfg(windows)]
pub use platform::wait_for_exit;
// For the bridge's service (`app::daemon_http::setup`).
pub use platform::{current_user_sid, end_process, keep_user_services_running};
// For Scoop's check of what runs from its folder (`update`).
#[cfg(windows)]
pub use platform::process_image;
// Named outside this module only by the Unix tests of what `rho doctor`
// reports.
#[cfg(all(any(test, feature = "test-support"), unix))]
pub use platform::DaemonPathError;
pub use platform::{
    account_lock_path, create_private_file, limit_memory_arenas, lock_account_file,
    raise_open_file_limit, release_freed_memory, stderr_is_journal_stream, StopRequests,
    REPLACEABLE_WHILE_RUNNING, STARTS_BESIDE_A_STOPPED_ONE,
};
#[cfg(unix)]
pub use platform::{adopt, reap_exited_children, set_close_on_exec};
pub use server::{bind, rebind, take_handoff, Handed, Served};
pub use service::{
    find_services, xml_escape, xml_unescape, ServiceFiles, ServiceManager, TASK_FOLDER,
};
#[cfg(any(test, feature = "test-support"))]
pub use service::{DAEMON_HTTP_LAUNCHD_LABEL, DAEMON_HTTP_SYSTEMD_UNIT, DAEMON_HTTP_TASK};
pub use service::{LAUNCHD_LABEL, SYSTEMD_UNIT};
pub use shutdown::{Ending, Shutdown};
pub use spawn::{
    connect_or_spawn, DaemonSpawner, ProcessSpawner, RunFrom, SpawnError, SpawnFuture,
};
pub use spawn_env::{differing_variables, VariableKind};
pub use stop::{stop, AfterStop};
