#[cfg(debug_assertions)]
mod acp_fixture_agent;
mod attach;
mod automation;
mod bootstrap;
mod bot_cli;
#[cfg(feature = "browser")]
mod browser_cli;
mod cli_config;
mod cli_logging;
mod confirm;
mod daemon_cli;
mod daemon_start_report;
mod detach;
mod doctor_cli;
mod extensions_cli;
mod forge_cli;
mod inline_rows;
mod interactive;
mod login;
mod machines_cli;
mod mcp_cli;
mod model_prompt_cli;
mod plugins_cli;
mod secret_input;
mod sessions_cli;

mod removed_servers;
mod triggers_cli;
mod uninstall;
mod update_cli;
mod workflow_cli;
mod worktrees_cli;

pub use automation::{AutomationExit, AutomationInterrupted};
pub use bootstrap::{run, runtime};
