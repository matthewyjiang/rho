//! The daemon on Unix: a socket file in a 0700 directory, descriptors kept
//! across an `exec` to restart in place, and signals to stop.

mod account;
mod endpoint;
mod files;
mod gui_login;
mod handoff;
#[cfg(any(target_os = "macos", test))]
mod launch_agent;
mod local;
mod memory;
mod open_files;
mod own_service;
mod process;
mod saved_service;
mod service;
pub(crate) mod uploads;
mod user_scope;

pub(in crate::daemon) use account::account_home;
pub(crate) use account::{account_lock_path, lock_account_file, login_account};
pub(in crate::daemon) use endpoint::{
    connect, connect_restarting, inspect_endpoint, remove_endpoint, Listener,
};
pub(crate) use endpoint::{Accepted, Stream};
pub(crate) use files::{
    create_private_dir, create_private_file, prepare_private_dir, sync_dir, DaemonPathError,
    FileIdentity, REPLACEABLE_WHILE_RUNNING, STARTS_BESIDE_A_STOPPED_ONE,
};
pub(in crate::daemon) use files::{open_lock_file, open_log_file, running_identity};
pub(crate) use gui_login::{login_session, session_of_new_daemon};
pub(crate) use handoff::{adopt, reap_exited_children, set_close_on_exec};
pub(in crate::daemon) use handoff::{relaunch, run_copy, take_handoff};
pub(crate) use local::{connect_local, LocalConnected, LocalListener};
pub(crate) use memory::release_freed_memory;
pub(crate) use open_files::raise_open_file_limit;
pub(in crate::daemon) use own_service::{
    disable_own_service, login_restarting_services, own_service_enabled, record_waiting,
    register_own_service, service_manager, start_own_service, stop_own_service, unit_that_started,
    unregister_own_service, wait_for_predecessor,
};
pub(crate) use process::end_process;
pub(in crate::daemon) use process::{is_variable, request_stop, spawn_detached, MACHINE_VARIABLES};
pub(crate) use process::{stderr_is_journal_stream, StopRequests};
pub(in crate::daemon) use saved_service::running_service;
pub(crate) use service::{
    current_user_sid, keep_user_services_running, user_services_keep_running,
};
pub(in crate::daemon) use service::{
    enable_service, pause_service, reload_services, start_service, stop_service,
};

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
#[path = "paths_tests.rs"]
mod paths_tests;
