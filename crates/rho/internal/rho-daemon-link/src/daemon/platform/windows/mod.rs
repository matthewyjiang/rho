//! The daemon on Windows: a named pipe only the current user can open, a
//! second pipe as its stop channel, a restart that stops this process and
//! starts another, which waits for this one to exit (#1665, #1778), and
//! the bridge's scheduled task (`service`).
//!
//! The daemon's files live in the rho home, under the user's profile, and
//! ordinarily protected by the profile ACL. Uploads and pipes additionally
//! carry their own protected security descriptors.

mod account;
mod endpoint;
mod files;
mod memory;
mod open_files;
mod process;
mod restart;
mod service;

pub use account::{account_lock_path, lock_account_file};
pub(crate) use endpoint::Accepted;
pub use endpoint::Stream;
pub(in crate::daemon) use endpoint::{
    connect, connect_restarting, inspect_endpoint, remove_endpoint, Listener,
};
pub use files::{
    create_private_file, DaemonPathError, REPLACEABLE_WHILE_RUNNING, STARTS_BESIDE_A_STOPPED_ONE,
};
pub(in crate::daemon) use files::{open_lock_file, open_log_file, running_identity};
pub use memory::{limit_memory_arenas, release_freed_memory};
pub use open_files::raise_open_file_limit;
pub use process::{end_process, process_image, stderr_is_journal_stream, StopRequests};
pub(in crate::daemon) use process::{is_variable, request_stop, spawn_detached, MACHINE_VARIABLES};
pub(crate) use process::{login_session, session_of_new_daemon};
pub use restart::wait_for_exit;
pub(in crate::daemon) use restart::{relaunch, take_handoff};
pub use rho_local_ipc::current_user_sid;
pub use service::keep_user_services_running;
pub(in crate::daemon) use service::{reload_services, start_service, stop_service};

#[cfg(test)]
pub(crate) mod test_support;
