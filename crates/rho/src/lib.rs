// Nested startup futures have exceeded rustc's default 128-query layout limit.
#![recursion_limit = "256"]

use rho_git::git;

mod app;
mod changelog;
mod cli;
mod clipboard;
mod tools;
mod usage;

mod daemon_install;
mod doctor;
mod export;
mod external_editor;

mod herdr;
mod installation;
mod logging;

#[doc(hidden)]
pub mod pty;

mod terminal_input;
mod tui;
mod update;
mod usage_limits;
mod usage_limits_cache;

#[doc(hidden)]
pub use app::runtime;
pub use app::{run, AutomationExit, AutomationInterrupted};
pub use cli::Cli;
pub use rho_providers as providers_lib;
pub use rho_sdk as sdk;
#[doc(hidden)]
pub use rho_sessions::credential_store::renewals::shutdown_runtime;
#[cfg(test)]
pub(crate) use rho_sessions::tls::reqwest_client;
pub(crate) use rho_sessions::tls::reqwest_client_builder;
pub use rho_tools as tools_lib;
#[cfg(unix)]
#[doc(hidden)]
pub fn process_helper() -> std::process::ExitCode {
    rho_sessions::tools::process::helper::process_helper(rho_daemon_link::daemon::runs_for)
}

#[cfg(all(test, unix))]
mod process_helper_tests;
