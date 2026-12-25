mod acp;
#[cfg(debug_assertions)]
mod acp_fixture_agent;
mod active_prompt;
mod agent_binding;
pub(crate) mod agent_concurrency;
pub(crate) mod agent_executor;
mod agent_reopen;
mod attach;
mod automation;
pub(crate) mod automation_protocol;
pub(crate) mod background_delivery;
mod bootstrap;
pub(crate) mod boundary_results;
pub(crate) mod boundary_sources;
mod cli_config;
pub(crate) mod compaction_report;
pub(crate) mod config_repository;
mod configured_mcp;
pub(crate) mod context_report;
pub(crate) mod conversation_switch;
mod credential_writes;
mod daemon_cli;
// The TUI follows daemon sessions through it too (`tui::daemon_session`,
// #1667).
pub(crate) mod daemon_client;
mod daemon_host;
mod daemon_http;
pub(crate) mod daemon_install;
mod daemon_listen;
mod daemon_start_report;
mod detach;
mod doctor_cli;
pub(crate) mod endpoint_login;
mod forge_cli;
mod headless_host;
mod host_mcp;
mod http_guard;
mod http_newcomers;
mod http_refusal_log;
mod http_upgrade;
mod interactive;
pub(crate) mod interactive_presenter;
mod login;
pub(crate) mod machines_cli;
pub(crate) mod machines_sync;
mod mcp_cli;
mod mcp_server;
mod mesh;
mod model_compactor;
mod model_prompt_cli;
mod model_prompt_metadata;
pub(crate) mod model_refresh;
mod next_system_prompt;
pub(crate) mod notification_delivery;
mod overlay;
mod parent_steering;
pub(crate) mod peer_sessions;
mod plugins_cli;
mod policy;
pub(crate) mod prompt_content;
pub(crate) mod provider_context_report;
pub(crate) mod pull_requests;
pub(crate) mod push;
pub(crate) mod question_choices;
#[cfg(debug_assertions)]
pub(crate) mod quiet_notice_signal;
mod read_only_session;
mod retry_wait;
mod runtime_builder;
pub(crate) mod sdk_config;
mod secret_input;
mod server_log;
mod session_assembly;
mod session_commands;
pub(crate) mod workspace_rewind;
// Session control through the rho daemon.
#[cfg(feature = "browser")]
mod browser_cli;
pub(crate) mod runtime_child_host;
pub(crate) mod self_questions;
pub(crate) mod session_control;
mod session_events;
pub(crate) mod session_files;
pub(crate) mod session_mcp;
mod session_options;
mod session_runtime;
mod sessions_cli;
mod shutdown_signal;
pub(crate) mod starter_report;
pub(crate) mod streamed_reply;
pub(crate) mod subagent_host_input;
pub(crate) mod subagent_manager;
pub(crate) mod subagent_messaging;
pub(crate) mod subagent_pool;
mod title_agent;
mod tools_prompt;
pub(crate) mod triggers;
mod triggers_cli;
pub(crate) mod user_login;
pub(crate) mod workflow_cli;
pub(crate) mod workflow_runtime;
mod worktrees_cli;

pub(crate) use agent_binding::relaunch_config;
pub use automation::{AutomationExit, AutomationInterrupted};
pub use bootstrap::run;
pub(crate) use daemon_host::new_session_commands;
pub(crate) use daemon_http::setup::stop_for_uninstall;
pub(crate) use login::confirms_sign_in;
pub(crate) use session_events::{row_locations, RESUME_NOTICE};
pub(crate) use session_options::{
    available_auths, config_for_new_session, read_config_file, reasoning_from_wire,
    reasoning_to_wire, DraftOptions, LaunchFlag, ModelIds, OfferedModels, SettingOrigin,
    SettingOrigins,
};
pub(crate) use session_runtime::SettingChangeError;
