//! Workspace coding tools and SDK tool adapters shared by Rho hosts.
//!
//! The crate has two layers:
//!
//! - Application tools ([`tool::Tool`]) implement the user-facing built-ins
//!   (`bash`, `read_file`, `write`, one selected edit surface, `list_dir`)
//!   with output truncation, diffs, and display formatting.
//! - Workspace searches implement `grep` and `glob` over the shared
//!   [`workspace_walk`] walker.
//! - SDK adapters ([`sdk_adapter`], [`sdk_shell`], [`sdk_search`]) wrap those
//!   implementations in the public [`rho_sdk::tool::Tool`] contract so hosts
//!   can register them on an SDK runtime with explicit workspace policies.

pub mod cancellation;
pub mod document;
mod edit_format;
mod host;
mod host_files;
mod host_terminals;
pub mod image_format;
mod image_preview;
mod long_command;
pub use long_command::{is_still_running, LongCommand, LongCommandOutput, LongCommands};
mod long_text;
#[doc(hidden)]
pub use long_text::{end_within, streams_within, LongText};
#[doc(hidden)]
pub mod niceness;
mod path_glob;
mod paths;
mod process_env;
pub use process_env::SharedProcessEnvironment;
#[cfg(unix)]
#[doc(hidden)]
pub mod process_session;
mod process_stream;
pub use process_stream::StreamKind;
#[doc(hidden)]
pub use process_stream::StreamTail;
#[cfg(windows)]
#[doc(hidden)]
pub mod process_supervision;
#[cfg(unix)]
#[doc(hidden)]
pub mod process_tree;
mod search;
mod search_summary;
pub use search_summary::{parse_search_summary, SearchSummary};
mod seen_files;
mod shell_command_hooks;
mod shell_process;
pub use shell_process::{
    login_shell_script, parent_path_for, parse_shell_content, program_command, ShellContent,
    PARENT_PATH_VAR,
};
mod file_mutation;
#[doc(hidden)]
pub use file_mutation::{lock_for_rewrite, locked_path_identity_matches};
pub mod tool;
pub mod workspace_mutation;
pub mod workspace_walk;

pub mod apply_patch;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod bash;
pub mod diff;
mod file_limit;
mod glob;
mod grep;
mod grep_format;
pub mod list_dir;
#[cfg(windows)]
pub mod powershell;
pub mod read_file;
pub use file_limit::FileLimit;
mod rendered;
mod rtk;
/// Commands that can read only what they are given, offline.
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos", windows)),
    path = "sandbox_missing.rs"
)]
pub mod sandbox;
pub use rendered::{json_len, output_schema, Rendered};
pub mod sdk_adapter;
mod sdk_search;
pub mod sdk_security;
pub mod sdk_shell;
pub mod sdk_support;
pub mod str_replace;
mod text_view;
pub mod write_file;

pub use cancellation::RunCancellation;
pub use edit_format::EditFormat;
pub use host::{HostError, HostFuture};
pub use host_files::HostTextFiles;
pub use host_terminals::{
    HostCommand, HostExitStatus, HostTerminal, HostTerminalOutput, HostTerminals,
};
pub use image_format::{supported_image_mime_type, MAX_IMAGE_FILE_BYTES};
pub use image_preview::decode_preview_image;
pub use process_env::{apply_process_environment, process_variable};
pub use sdk_adapter::{coding_tool, coding_tools, CodingToolKind, CodingToolOptions};
pub use sdk_shell::{shell_invocation, shell_tool, ShellToolOptions};
pub use seen_files::SeenFiles;
pub use shell_command_hooks::{
    AfterCommand, CommandFuture, CommandHooks, CommandInput, CommandPlan, CommandResult,
};
pub use tool::{compact_display_path, resolve_path, truncate, Tool, ToolContext, ToolError};
pub use workspace_mutation::{UntrackedWorkspaceEffect, WorkspaceMutationObserver};

/// Default per-tool output budget, in bytes, when the host does not configure
/// one explicitly.
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 64_000;
