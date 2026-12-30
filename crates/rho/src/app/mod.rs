mod acp;
#[cfg(debug_assertions)]
mod acp_fixture_agent;
mod attach;
mod automation;
mod bootstrap;
mod bot_cli;
pub(crate) mod bot_links;
mod cli_config;
mod daemon_cli;
// The TUI follows daemon sessions through it too (`tui::daemon_session`,
// #1667).
pub(crate) mod daemon_client;
mod daemon_connect;
mod daemon_foreground;
mod daemon_host;
mod daemon_http;
mod daemon_listen;
mod daemon_spawner;
mod daemon_start_report;
mod detach;
mod doctor_cli;
mod forge_cli;
mod http_connection;
mod http_guard;
mod http_newcomers;
mod http_refusal_log;
mod http_upgrade;
mod inline_rows;
mod interactive;
mod login;
mod machines_cli;
pub(crate) mod machines_client;
pub(crate) mod machines_sync;
mod mcp_cli;
mod mcp_server;
mod mesh;
mod model_prompt_cli;
mod overlay;
mod plugins_cli;
mod push;
mod secret_input;
mod server_log;
// Session control through the rho daemon.
#[cfg(feature = "browser")]
mod browser_cli;
pub(crate) mod session_control;
mod sessions_cli;

mod triggers_cli;
mod uninstall;
pub(crate) mod workflow_cli;
mod worktrees_cli;

pub use automation::{AutomationExit, AutomationInterrupted};
pub use bootstrap::{run, runtime};
pub(crate) use daemon_host::new_session_commands;
pub(crate) use login::confirms_sign_in;
#[cfg(test)]
mod bot_tests;
