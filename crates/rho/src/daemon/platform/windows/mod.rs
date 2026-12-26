//! The daemon on Windows: a named pipe only the current user can open, a
//! second pipe as its stop channel, a restart that stops this process and
//! starts another, which waits for this one to exit (#1665, #1778), and
//! the bridge's scheduled task (`service`).
//!
//! The daemon's files live in the rho home, under the user's profile, and
//! ordinarily protected by the profile ACL. Uploads and pipes additionally
//! carry their own protected security descriptors (see `security`).

mod account;
mod endpoint;
mod files;
mod local;
mod memory;
mod open_files;
mod own_service;
mod pipe;
mod process;
mod restart;
mod security;
mod service;
pub(crate) mod uploads;

pub(in crate::daemon) use account::account_home;
pub(crate) use account::{account_lock_path, lock_account_file};
pub(in crate::daemon) use endpoint::{
    connect, connect_restarting, inspect_endpoint, remove_endpoint, Listener,
};
pub(crate) use endpoint::{Accepted, Stream};
pub(crate) use files::{
    create_private_dir, create_private_file, prepare_private_dir, sync_dir, DaemonPathError,
    FileIdentity, REPLACEABLE_WHILE_RUNNING, STARTS_BESIDE_A_STOPPED_ONE,
};
pub(in crate::daemon) use files::{open_lock_file, open_log_file, running_identity};
pub(crate) use local::{connect_local, LocalConnected, LocalListener};
pub(crate) use memory::release_freed_memory;
pub(crate) use open_files::raise_open_file_limit;
pub(in crate::daemon) use own_service::{
    disable_own_service, login_restarting_services, own_service_enabled, record_waiting,
    register_own_service, service_manager, start_own_service, stop_own_service, unit_that_started,
    unregister_own_service, wait_for_predecessor,
};
pub(crate) use process::{
    end_process, login_session, process_image, session_of_new_daemon, stderr_is_journal_stream,
    StopRequests,
};
pub(in crate::daemon) use process::{is_variable, request_stop, spawn_detached, MACHINE_VARIABLES};
pub(crate) use restart::wait_for_exit;
pub(in crate::daemon) use restart::{relaunch, run_copy, take_handoff};
pub(crate) use security::current_user_sid;
pub(in crate::daemon) use service::{
    enable_service, pause_service, reload_services, running_service, start_service, stop_service,
};
pub(crate) use service::{keep_user_services_running, user_services_keep_running};

#[cfg(test)]
pub(crate) mod test_support;
