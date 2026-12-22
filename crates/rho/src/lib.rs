// Nested startup futures have exceeded rustc's default 128-query layout limit.
#![recursion_limit = "256"]

mod accept;
mod acp_runtime;
mod added_dirs;
mod agent;
mod antigravity_runtime;
mod app;
mod browser;
mod cache_warm;
mod caller_context;
mod changelog;
mod child_env;
mod claude_runtime;
mod cli;
mod cli_runtime;
mod client_variables;
mod clipboard;
mod commands;
mod compaction;
mod compaction_metrics;
mod config;
mod config_writer;
mod control_chars;
mod credential_store;
mod daemon;
mod decision;
mod devin_runtime;
mod diagnostics;
mod display_transcript;
mod doctor;
mod error_causes;
mod executable;
mod export;
mod external_editor;
mod frontmatter;
mod git;
mod herdr;
mod history_message;
mod hooks;
mod installation;
mod keybindings;
mod logging;
mod login_prompt_print;
mod model_aliases;
mod model_identity;
mod notification_info;
mod paths;
mod permission;
mod permission_classifier;
mod permission_classifier_handler;
mod plugins;
mod presentation;
mod process_cwds;
mod process_tree;
mod prompt;
mod prompt_history;
mod prompt_templates;
#[doc(hidden)]
pub mod pty;
mod questionnaire;
mod run_artifacts;
mod runtime_options;
mod runtime_sign_in;
mod secrets;
mod session;
mod session_environment;
mod session_secrets;
mod session_temp_dir;
mod skills;
mod sqlite_support;
mod stdio;
mod subagent;
mod title;
mod toml_text;
mod tools;
mod transcript;
mod tui;
mod uninstall;
mod update;
mod usage;
mod usage_limits;
mod usage_limits_cache;
mod web_client;
pub(crate) mod workflow;
mod workspace;
mod worktree;

pub use app::{run, AutomationExit, AutomationInterrupted};
pub use cli::Cli;
pub use rho_providers as providers_lib;
pub use rho_sdk as sdk;
pub use rho_tools as tools_lib;

// Same pair as `rho_providers::tls`: keep the constructors crate-private here
// rather than growing the published providers surface.
#[cfg(test)]
pub(crate) fn reqwest_client() -> reqwest::Client {
    rho_providers::ensure_rustls_ring_provider();
    reqwest::Client::new()
}

pub(crate) fn reqwest_client_builder() -> reqwest::ClientBuilder {
    rho_providers::ensure_rustls_ring_provider();
    reqwest::Client::builder()
}
