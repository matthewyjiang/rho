//! The rho daemon: one long-lived process per user and rho home that frontends
//! reach over a private local endpoint using the `rho-protocol` JSON-RPC
//! protocol.
//!
//! This module owns the daemon's process plumbing: file layout and
//! permissions ([`DaemonPaths`]), the single-instance lock, the listener and
//! accept loop, client connection and auto-spawn, and restarting in place
//! (#1713): noticing that its executable was replaced ([`Executable`]) and
//! running the replacement in its place. It also reads the environment of
//! the user's login shell ([`user_login`]), which programs run for the user
//! get. It never learns what a session is:
//! what the daemon answers comes from the `rho_protocol::Service` its caller
//! passes in, which `app::daemon_host` implements. Protocol framing and the
//! handshake live in `rho-protocol`; `app::daemon_cli` wires the host to this
//! transport.
//!
//! Everything that differs between operating systems sits behind the
//! `platform` module: the endpoint, private files, detaching and stopping
//! the process, how a restart hands over, and what an installer may do to
//! a running daemon's executable. Nothing else here, in the host, or in a
//! client branches on the platform, but for [`user_login`]: Windows has no
//! login shell to ask.
//!
//! Configuration is read per session when a session is created, so config
//! edits apply to new sessions without a restart. Daemon-level settings (the
//! `RHO_LOG` filter, the socket location) are read once at startup and need a
//! restart.

mod client;
mod definition;
mod executable;
mod executable_copy;
mod lock;
mod login_session;
mod manager_request;
pub(crate) mod own_service;
mod paths;
mod pipe;
mod platform;
pub(crate) mod replaced_services;
pub(crate) mod reverse;
mod served_here;
mod server;
mod service;
mod shutdown;
mod spawn;
mod spawn_env;
mod stop;
#[cfg(debug_assertions)]
pub(crate) mod test_owner;
#[cfg(test)]
pub(crate) mod test_support;
pub(crate) mod user_login;

pub(crate) use client::{
    connect, connect_raw, connect_restarting, is_connection_lost, is_incompatible_handshake,
    request_restarting, ConnectAs, ConnectError, Connection, DAEMON_RESTART_TIMEOUT,
};
pub(crate) use definition::{utf8, Definition};
pub(crate) use executable::{probe_version, started_path, Executable, ProbeError};
pub(crate) use executable_copy::{is_copy, runs_rho, stage as stage_executable_copy};
pub(crate) use lock::{
    acquire as acquire_lock, holder as lock_holder, terminate_recorded_daemon, wait_until_released,
    DaemonLock, LockHolder,
};
pub(crate) use login_session::{restart_moves_into_gui, LoginSession};
pub(crate) use paths::{real_home, state_dir, DaemonPaths, SocketFound};
pub(crate) use pipe::{pipes, Opener, Pipes};
#[cfg(unix)]
pub(crate) use platform::login_account;
pub(crate) use platform::uploads::Dir as UploadDir;
pub(crate) use platform::Stream as RawStream;
pub(crate) use served_here::ending_here;
// For an HTTP server an upgrade started on Windows (`app::http_upgrade`).
#[cfg(windows)]
pub(crate) use platform::wait_for_exit;
// For the bridge's service (`app::daemon_http::setup`).
pub(crate) use platform::{current_user_sid, end_process, keep_user_services_running};
// For Scoop's check of what runs from its folder (`update`).
#[cfg(windows)]
pub(crate) use platform::process_image;
// Named outside this module only by the Unix tests of what `rho doctor`
// reports.
#[cfg(all(test, unix))]
pub(crate) use platform::DaemonPathError;
pub(crate) use platform::{
    account_lock_path, connect_local, create_private_dir, create_private_file, lock_account_file,
    prepare_private_dir, raise_open_file_limit, release_freed_memory, stderr_is_journal_stream,
    sync_dir, FileIdentity, LocalConnected, LocalListener, StopRequests, REPLACEABLE_WHILE_RUNNING,
};
#[cfg(unix)]
pub(crate) use platform::{adopt, reap_exited_children, set_close_on_exec};
pub(crate) use server::{bind, rebind, take_handoff, Handed, Served};
#[cfg(any(target_os = "macos", test))]
pub(crate) use service::xml_unescape;
pub(crate) use service::{
    find_services, xml_escape, RunningService, ServiceFiles, ServiceManager, TASK_FOLDER,
};
#[cfg(test)]
pub(crate) use service::{
    DAEMON_HTTP_LAUNCHD_LABEL, DAEMON_HTTP_SYSTEMD_UNIT, DAEMON_HTTP_TASK, LAUNCHD_LABEL,
    SYSTEMD_UNIT,
};
pub(crate) use shutdown::{Ending, Shutdown};
pub(crate) use spawn::{
    connect_or_spawn, DaemonSpawner, ProcessSpawner, RunFrom, SpawnError, SpawnFuture,
};
pub(crate) use spawn_env::{differing_variables, VariableKind};
pub(crate) use stop::{stop, AfterStop};
