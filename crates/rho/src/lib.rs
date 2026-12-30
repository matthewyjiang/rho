// Nested startup futures have exceeded rustc's default 128-query layout limit.
#![recursion_limit = "256"]

use rho_git::git;

mod added_dirs;
mod agent;
mod app;
mod aws_cli;
mod blocking;
mod browser;
mod cache_warm;
mod caller_context;
mod changelog;
mod cli;
mod clipboard;
mod commands;
mod commit_queue;
mod compaction;
mod compaction_metrics;
mod config;

mod credential_command;
mod credential_store;
mod daemon;
mod daemon_install;
mod decision;
mod diagnostics;
mod display_transcript;
mod doctor;
mod drafts;
mod edit_lock;
mod error_causes;
mod export;
mod external_editor;
mod frontmatter;

mod herdr;
mod history_message;
mod hooks;
mod installation;
mod keybindings;
mod keyed_locks;
mod logging;
mod login_prompt_print;
mod model_aliases;
mod model_identity;

#[cfg(test)]
mod notification_format_tests;
mod notification_info;
mod paths;
mod permission_classifier;
mod permission_classifier_handler;
mod permission_policy;
mod plugins;
mod presentation;
mod process_cwds;
mod program_run;
mod prompt;
mod prompt_history;
mod prompt_templates;
#[doc(hidden)]
pub mod pty;

mod questionnaire;
mod quiet_compaction;
mod sdk_config;
mod session;
mod session_environment;
mod session_secrets;
mod session_temp_dir;
mod settled_file;
mod skills;
mod sqlite_support;
mod stdio;
mod subagent_storage;
mod terminal_input;
mod title;
mod tls;
mod toml_text;
mod tools;
mod transcript;
mod tui;
mod update;
mod usage;
mod usage_limits;
mod usage_limits_cache;
mod web_client;
mod workflow_planner;
mod workspace;
mod worktree;

#[doc(hidden)]
pub use app::runtime;
pub use app::{run, AutomationExit, AutomationInterrupted};
pub use cli::Cli;
#[doc(hidden)]
pub use credential_store::renewals::shutdown_runtime;
pub use rho_providers as providers_lib;
pub use rho_sdk as sdk;
pub use rho_tools as tools_lib;
#[cfg(test)]
pub(crate) use tls::reqwest_client;
pub(crate) use tls::reqwest_client_builder;
#[cfg(unix)]
#[doc(hidden)]
pub fn process_helper() -> std::process::ExitCode {
    tools::process::helper::process_helper(daemon::runs_for)
}

mod notification_format;
