pub mod advisor;
pub mod agent;
mod agent_output;
#[cfg(feature = "browser")]
mod browser;
mod channel_pull_request;
mod channel_reads;
pub(crate) mod channel_shell;
pub(crate) mod code_mode;
mod coding;
pub(crate) mod mcp;
pub(crate) mod message_channel;
pub(crate) mod notification_format;
#[cfg(test)]
#[path = "notification_format_tests.rs"]
mod notification_format_tests;
pub(crate) mod openapi;
#[cfg(test)]
#[path = "output_contract_tests.rs"]
mod output_contract_tests;
pub(crate) mod plan_exit;
pub(crate) mod process;
pub(crate) mod pull_request;
pub(crate) mod questionnaire_tool;
pub(crate) mod report_to_starter;
pub(crate) mod request_secret;
pub mod rho;
mod sdk_features;
pub(crate) mod sessions;
pub(crate) mod todo;
pub(crate) mod tool_name;
mod trigger;
pub(crate) use sdk_features::message_parent_bundle;
pub(crate) use sessions::queue_in_agent_budget;
pub mod sdk_registry;
#[cfg(debug_assertions)]
pub(crate) mod tui_fixture;
pub(crate) mod ui;
pub mod web;
pub(crate) mod workflow;
mod workflow_output;
pub(crate) mod workflow_tracker;

/// Returns the stable union of model-facing and host-only built-in tool names.
///
/// Capability filtering may disable a model-facing entry for a particular run.
/// Host-only entries are never sent to a model, but public contracts such as
/// hook matchers still validate against this owning registry.
pub(crate) fn canonical_tool_names() -> &'static [&'static str] {
    static NAMES: std::sync::LazyLock<Vec<&'static str>> = std::sync::LazyLock::new(|| {
        let mut names = vec![
            "advisor",
            "agent",
            "agents",
            "bash",
            "codemode",
            "exit_plan_mode",
            "fetch_content",
            "get_search_content",
            "glob",
            "grep",
            "list_dir",
            "message_parent",
            "powershell",
            "process",
            "questionnaire",
            "read_file",
            "request_parent_action",
            "rho",
            "sessions",
            "tool_search",
            "trigger",
            "todo",
            "skill",
            "web_search",
            "workflow",
            "workflow_command",
            "write",
        ];
        #[cfg(feature = "browser")]
        names.extend(browser::tool_names());
        names.extend(
            rho_tools::EditFormat::ALL
                .iter()
                .copied()
                .map(rho_tools::EditFormat::tool_name),
        );
        names.sort_unstable();
        names.dedup();
        names
    });
    NAMES.as_slice()
}

/// Whether `name` is one of the browser tools, which a build without the
/// `browser` feature has none of.
pub(crate) fn is_browser_tool(name: &str) -> bool {
    #[cfg(feature = "browser")]
    return browser::tool_names().any(|tool| tool == name);
    #[cfg(not(feature = "browser"))]
    {
        let _ = name;
        false
    }
}

/// Returns whether a canonical built-in tool can mutate workspace or run state.
pub(crate) fn canonical_tool_is_mutating(name: &str) -> Option<bool> {
    match name {
        "agent" | "agents" | "bash" | "codemode" | "powershell" | "process" | "trigger"
        | "workflow" | "workflow_command" | "write" => Some(true),
        name if rho_tools::EditFormat::is_edit_tool_name(name) => Some(true),
        "advisor"
        | "exit_plan_mode"
        | "fetch_content"
        | "get_search_content"
        | "glob"
        | "grep"
        | "list_dir"
        | "message_parent"
        | "questionnaire"
        | "read_file"
        | "request_parent_action"
        | "rho"
        | "sessions"
        | "skill"
        | "todo"
        | "web_search" => Some(false),
        _ => None,
    }
}

/// Function tools advertised as async on Responses when the model allows it.
///
/// v1: the `agent` tool is the only async tool. The provider stamps `"async":
/// true` only when the model supports it and the name is in the request.
pub(crate) fn async_tool_names(_config: &crate::config::Config) -> Vec<String> {
    vec!["agent".into()]
}

/// Built-ins registered only on provider-free host tool registries.
#[cfg(test)]
pub(crate) const HOST_ONLY_TOOL_NAMES: &[&str] = &["workflow_command"];

/// Model-facing built-ins registered only when a parent notice channel is bound.
#[cfg(test)]
pub(crate) const DELEGATED_OPT_IN_TOOL_NAMES: &[&str] =
    &["message_parent", "request_parent_action"];

#[cfg(test)]
#[path = "app_owned_opt_in_tests.rs"]
mod app_owned_opt_in_tests;
