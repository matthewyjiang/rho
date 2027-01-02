mod active_prompt;
pub mod agent_binding;
pub mod agent_concurrency;
pub mod agent_executor;
pub mod agent_reopen;
pub mod asked_act;
pub mod background_delivery;
pub(crate) mod boundary_results;
pub mod boundary_sources;
mod claude_summary_model;
pub mod compaction_report;
pub mod config_repository;
pub mod configured_mcp;
pub mod context_report;
pub mod conversation_switch;
pub mod credential_writes;
pub mod endpoint_login;
pub mod headless_host;
pub mod host_mcp;
pub mod interactive_presenter;
pub mod lost_processes;
pub mod lost_subagents;
pub mod lost_work;
mod model_compactor;
mod model_prompt_metadata;
pub mod model_refresh;
mod next_system_prompt;
pub mod notification_delivery;
mod parent_steering;
pub mod peer_sessions;
pub mod policy;
pub mod prompt_content;
pub mod provider_context_report;
pub mod pull_request_news;
pub mod question_choices;
#[cfg(debug_assertions)]
pub mod quiet_notice_signal;
pub(crate) mod result_delivery;
mod retry_wait;
mod runtime_builder;
pub mod runtime_child_host;
pub mod self_questions;
pub mod served_tools;
pub mod session_address;
pub mod session_assembly;
pub mod session_commands;
pub mod session_events;
pub mod session_mcp;
pub mod session_options;
pub mod session_policy;
pub mod session_runtime;
pub mod session_workflows;
pub mod starter_report;
pub mod streamed_reply;
pub mod subagent_host_input;
pub mod subagent_manager;
pub(crate) mod subagent_messaging;
pub mod subagent_pool;
pub mod title_agent;
pub mod tool_sources;
pub mod tools_prompt;
pub mod triggers;
pub mod workspace_rewind;
pub use agent_binding::relaunch_config;
pub use session_events::{row_locations, RESUME_NOTICE};
pub use session_options::{
    available_auths, config_for_new_session, read_config_file, reasoning_from_wire,
    reasoning_to_wire, DraftOptions, LaunchFlag, ModelIds, OfferedModels, SettingOrigin,
    SettingOrigins,
};
pub use session_runtime::SettingChangeError;

pub fn unix_ms() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};

    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

pub mod automation_protocol;
mod read_only_session;
pub mod shutdown_signal;
