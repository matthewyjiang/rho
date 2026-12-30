pub mod advisor;
pub mod agent;
mod agent_output;
#[cfg(feature = "browser")]
pub mod browser;
pub mod channel_shell;
pub(crate) mod code_mode;
pub mod coding;
pub mod mcp;
pub mod message_channel;
pub mod openapi;
#[cfg(test)]
#[path = "output_contract_tests.rs"]
mod output_contract_tests;
pub mod plan_exit;
pub mod process;
pub mod pull_request;
pub mod questionnaire_tool;
pub mod read_pull_request;
pub mod report_to_starter;
pub mod request_secret;
pub mod rho;
mod sdk_features;
pub mod session_call;
pub mod todo;
pub mod tool_name;
pub(crate) use sdk_features::message_parent_bundle;

pub mod sdk_registry;
#[cfg(debug_assertions)]
pub mod tui_fixture;
pub mod ui;
pub mod web;
pub mod workflow;
mod workflow_output;
pub mod workflow_tracker;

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
