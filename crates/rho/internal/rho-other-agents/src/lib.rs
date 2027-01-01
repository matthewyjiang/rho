//! Outbound agent runtimes and the run contract shared with their host.

pub mod accept;
pub mod acp_runtime;
pub mod agent_runtime;
pub mod ambient;
pub mod antigravity_runtime;
pub mod claude_runtime;
pub mod cli_runtime;
pub mod client_variables;
pub mod devin_runtime;
pub mod executable;
pub mod kiro_runtime;
pub mod one_shot_progress;
pub mod paths;
pub mod permission;
pub mod presentation;
pub mod prompt_policy;
pub mod run_artifacts;
pub mod runtime_choices;
pub mod runtime_options;
pub mod runtime_sign_in;
pub mod secrets;
pub mod subagent;

pub mod context_fence;

pub mod control_chars;

pub mod grant_limits;

pub mod question_id;

pub mod read_worker;
