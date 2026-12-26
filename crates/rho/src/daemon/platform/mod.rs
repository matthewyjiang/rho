//! The daemon's platform boundary: everything that differs between the
//! operating systems the daemon runs on. The rest of `crate::daemon`, the
//! daemon's host, and its clients are written against the items re-exported
//! here and carry no `cfg` of their own.
//!
//! Each platform module exports the same items with the same signatures:
//!
//! | Concern | Items |
//! |---|---|
//! | Endpoint | [`Listener`], [`Stream`], [`connect`], [`connect_restarting`], [`remove_endpoint`], [`inspect_endpoint`] |
//! | Local endpoints | [`LocalListener`], [`LocalConnected`], [`connect_local`] |
//! | Private files | [`DaemonPathError`], [`create_private_dir`], [`prepare_private_dir`], [`create_private_file`], [`sync_dir`], [`open_lock_file`], [`open_log_file`], [`FileIdentity`], [`running_identity`], [`account_home`], [`account_lock_path`], [`lock_account_file`] |
//! | Process | [`spawn_detached`], [`MACHINE_VARIABLES`], [`is_variable`], [`request_stop`], [`StopRequests`], [`stderr_is_journal_stream`] |
//! | Login session | [`login_session`], [`session_of_new_daemon`] |
//! | Memory | [`release_freed_memory`] |
//! | Open files | [`raise_open_file_limit`] |
//! | Restart | [`relaunch`], [`run_copy`], [`take_handoff`], [`STARTS_BESIDE_A_STOPPED_ONE`]; on Unix, for any process re-executing itself: `adopt`, `set_close_on_exec`, `reap_exited_children`; on Windows, for a process started by one that exits to make way for it: `wait_for_exit` |
//! | Install | [`REPLACEABLE_WHILE_RUNNING`], [`stop_service`], [`start_service`], [`pause_service`], [`enable_service`], [`running_service`], [`reload_services`], [`keep_user_services_running`], [`user_services_keep_running`], [`current_user_sid`], [`end_process`]; on Windows `process_image` |
//! | Own service | [`service_manager`], [`own_service_enabled`], [`record_waiting`], [`register_own_service`], [`start_own_service`], [`stop_own_service`], [`unregister_own_service`], [`login_restarting_services`], [`unit_that_started`] |
//!
//! What each must guarantee:
//!
//! - **Endpoint.** Only the user who runs the daemon can connect to what
//!   [`Listener::bind`] listens on, and [`connect`] only ever reaches a
//!   daemon of that user. `Ok(None)` from [`connect`] means nothing listens.
//! - **Local endpoints.** Only the user who runs the daemon can connect to
//!   what [`LocalListener::bind_private`] listens on, at a fresh address
//!   nobody else made, and the endpoint is gone once the listener drops.
//! - **Private files.** A directory [`prepare_private_dir`] accepted and a
//!   file the `open_*` functions created are closed to other users.
//! - **Process.** A daemon started through [`spawn_detached`] outlives the
//!   client that started it and its terminal and, where the platform can
//!   move it, the service manager's unit the client runs in (a unit of the
//!   user's systemd manager on Linux); one it cannot move stays in that
//!   unit; on macOS, a client outside the user's GUI login starts it in that
//!   login while the user has one. [`request_stop`] reaches a daemon
//!   that cannot take a protocol request, and that daemon hears it from
//!   [`StopRequests`] and shuts down as gracefully as on `rho/daemon/stop`.
//! - **Login session.** [`login_session`] names the login session this
//!   process runs in where the OS has more than one kind (macOS), and
//!   [`session_of_new_daemon`] the one a daemon started from here would run
//!   in; both are `None` elsewhere.
//! - **Restart.** [`relaunch`] replaces a daemon that stopped serving with a
//!   new run of its executable. A platform that can keep the lock and the
//!   listener across the restart, and the sockets the daemon listens on for
//!   the network, passes them as a handoff token, which the
//!   new run gives back to [`take_handoff`]; clients then wait in the
//!   endpoint's backlog. One that cannot releases both and starts another
//!   process, whose token names what [`take_handoff`] waits for before it
//!   returns the lock file alone, for the new run to lock and bind as any
//!   daemon does, and [`connect_restarting`] waits for it instead. Either way
//!   `Listener::hold_for_restart` leaves no connection open to a client
//!   that nothing will serve. On Windows `wait_for_exit` returns once the
//!   process it names is gone, at once if it is already, and fails after
//!   `PREDECESSOR_EXIT_TIMEOUT`. [`STARTS_BESIDE_A_STOPPED_ONE`] says
//!   whether any daemon can start before the process of a stopped one is
//!   gone, which decides how long that one may finish a save.
//! - **Memory.** [`release_freed_memory`] returns memory the allocator holds
//!   free to the system where the allocator keeps it otherwise; it may do
//!   nothing.
//! - **Open files.** [`raise_open_file_limit`] lets a process that runs
//!   agents or serves clients hold the files and connections of all of them
//!   at once, as far as the system lets it; it may do nothing where nothing limits them.
//! - **Install.** [`REPLACEABLE_WHILE_RUNNING`] says whether an installer can put a
//!   new file at the daemon's path while the daemon runs, which decides
//!   whether an update restarts the daemon after installing or stops it
//!   before. [`stop_service`] asks the manager of a saved
//!   `rho mcp serve --http` service to stop it and not start it again;
//!   [`start_service`] to start one now and at every login;
//!   [`pause_service`] to stop one that starts again with the next login;
//!   [`enable_service`] to start one only then; [`running_service`] how it
//!   runs one now. On Windows,
//!   where stopping the bridge's task leaves the bridge that took over from
//!   the task's process running, [`end_process`] ends it.
//!   [`current_user_sid`] and [`end_process`] serve only Windows, and
//!   [`keep_user_services_running`] only systemd; each fails as unsupported
//!   elsewhere.
//! - **Own service.** Starting rho's own service never ends a process of
//!   it, and registering or unregistering it does only when the caller knows
//!   the daemon is elsewhere. [`record_waiting`] has the process that waits
//!   for that daemon be found there; only Windows needs it. [`login_restarting_services`] is the login
//!   since which the manager starts a stopped daemon by itself, where it does.
//!   [`unit_that_started`] names the systemd service whose main process a
//!   daemon is, and is `None` elsewhere.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as imp;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as imp;

pub(crate) use imp::uploads;
pub(super) use imp::{
    account_home, connect, connect_restarting, enable_service, inspect_endpoint, is_variable,
    open_lock_file, open_log_file, pause_service, relaunch, reload_services, remove_endpoint,
    request_stop, run_copy, running_identity, running_service, spawn_detached, start_service,
    stop_service, take_handoff, Listener, MACHINE_VARIABLES,
};
pub(crate) use imp::{
    account_lock_path, connect_local, create_private_dir, create_private_file, lock_account_file,
    login_session, prepare_private_dir, raise_open_file_limit, release_freed_memory,
    session_of_new_daemon, stderr_is_journal_stream, sync_dir, Accepted, DaemonPathError,
    FileIdentity, LocalConnected, LocalListener, StopRequests, Stream, REPLACEABLE_WHILE_RUNNING,
    STARTS_BESIDE_A_STOPPED_ONE,
};
pub(super) use imp::{
    disable_own_service, login_restarting_services, own_service_enabled, record_waiting,
    register_own_service, service_manager, start_own_service, stop_own_service, unit_that_started,
    unregister_own_service, wait_for_predecessor,
};

/// What [`take_handoff`] took over from the daemon this one restarted from.
pub(super) struct TakenOver {
    /// The daemon's lock file, open.
    pub(super) lock: std::fs::File,
    /// The daemon's listener, where the restart kept it.
    pub(super) socket: Option<Listener>,
    /// The sockets the daemon listened on for the network, where the restart
    /// passed them.
    pub(super) network: Vec<std::net::TcpListener>,
}

#[cfg(test)]
pub(crate) use imp::test_support::StopTarget;
// Services: keeping systemd's running after logout, which only systemd
// does; the user a scheduled task runs as, and ending a bridge that took
// over from the process it started, which only Windows has.
pub(crate) use imp::{
    current_user_sid, end_process, keep_user_services_running, user_services_keep_running,
};
// The executable a process runs, as Scoop compares it.
#[cfg(windows)]
pub(crate) use imp::process_image;
// Taking over from a process that exits for this one, as an upgraded HTTP
// server does on Windows.
#[cfg(windows)]
pub(crate) use imp::wait_for_exit;
// Re-executing in place hands descriptors on only on Unix.
#[cfg(unix)]
pub(crate) use imp::{adopt, login_account, reap_exited_children, set_close_on_exec};
