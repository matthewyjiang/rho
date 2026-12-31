mod acp;
#[cfg(debug_assertions)]
mod acp_fixture_agent;
mod attach;
mod automation;
mod bootstrap;
mod bot_cli;
pub(crate) mod bot_links;
mod cli_config;
mod cli_logging;
mod daemon_cli;
mod daemon_foreground;
mod daemon_host;
mod daemon_http;
mod daemon_listen;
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
mod update_cli;
mod workflow_cli;
mod worktrees_cli;

pub use automation::{AutomationExit, AutomationInterrupted};
pub use bootstrap::{run, runtime};
#[cfg(test)]
mod bot_tests;
