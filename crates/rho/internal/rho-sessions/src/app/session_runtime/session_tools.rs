//! What a host may read of a session's tools.

use std::sync::Arc;

use rho_sdk::tool::Tool;

use crate::tools::{
    mcp::{McpCatalog, McpSessionReport},
    sdk_registry::AppToolSet,
    todo::TodoState,
};
use crate::{
    app::subagent_manager::SubagentManager,
    tools::{process::ProcessManager, workflow_tracker::WorkflowRunTracker},
};

/// A read-only view of a session's tools, for hosts that list what the
/// session offers or reach its background work. It reaches nothing the
/// runtime owns: binding the tools to the session's file or search, or
/// taking a plan decision.
#[derive(Clone, Copy)]
pub struct SessionTools<'a>(&'a AppToolSet);

/// A tool set that offers no tools, whose view replays the rows of a
/// session no tools of Rho's run: one a handoff moved to an agent of
/// another runtime, which brings its own.
pub struct NoTools(AppToolSet);

impl Default for NoTools {
    fn default() -> Self {
        Self::new()
    }
}

impl NoTools {
    pub fn new() -> Self {
        Self(AppToolSet::disabled())
    }

    pub fn view(&self) -> SessionTools<'_> {
        SessionTools(&self.0)
    }
}

impl<'a> SessionTools<'a> {
    pub(super) fn of(tools: &'a AppToolSet) -> Self {
        Self(tools)
    }

    pub(crate) fn registered(self) -> impl Iterator<Item = (String, Arc<dyn Tool>)> + 'a {
        self.0
            .unfiltered_names()
            .zip(self.0.tools().iter().cloned())
    }

    /// A view of `tools`, for host tests that have no runtime.
    #[cfg(any(test, feature = "test-support"))]
    pub fn of_tool_set_for_tests(tools: &'a AppToolSet) -> Self {
        Self(tools)
    }

    /// The names of all it can call, those only a script can too, sorted.
    #[cfg(any(test, feature = "test-support"))]
    pub fn names(self) -> Vec<String> {
        let tools = self.0.tools().iter();
        let mut names: Vec<_> = tools.map(|tool| tool.spec().name).collect();
        names.sort();
        names
    }

    /// Whether the session offers a tool named `name`.
    pub fn contains(self, name: &str) -> bool {
        self.0.contains(name)
    }

    /// The tool the session offers as `name`, to call outside a model turn.
    pub fn tool_named(self, name: &str) -> Option<Arc<dyn Tool>> {
        self.0.tool_named(name)
    }

    pub(crate) fn mcp_catalog(self) -> &'a McpCatalog {
        self.0.mcp_catalog()
    }

    pub(crate) fn mcp_report(self) -> &'a McpSessionReport {
        self.0.mcp_report()
    }

    /// The session's A2UI surfaces, when it offers the `ui` tool.
    pub fn surfaces(self) -> Option<&'a crate::tools::ui::SurfaceHost> {
        self.0.surfaces()
    }

    /// The session's side of the daemon's pull request service, when it
    /// offers the pull request tools.
    pub fn pull_requests(self) -> Option<&'a rho_pull_requests::PullRequestInbox> {
        self.0.pull_requests()
    }

    /// The session's side of the daemon's triggers, when the daemon wakes it.
    pub fn triggers(self) -> Option<&'a crate::app::triggers::TriggerInbox> {
        self.0.triggers()
    }

    /// The session's todo checklist, shared with its `todo` tool.
    pub(crate) fn todo_state(self) -> TodoState {
        self.0.todo_state()
    }

    /// The session's background processes, when it may run any. Only the
    /// daemon's T3 wake watchers read them.
    pub fn processes(self) -> Option<&'a ProcessManager> {
        self.0.processes()
    }

    /// The session's in-process subagents, when it may start any: the
    /// daemon's idle watcher reads them, and its event mapping names the
    /// subagent each `agent` call started.
    pub fn subagents(self) -> Option<&'a SubagentManager> {
        self.0.subagents()
    }

    /// The session's workflow runs (see [`Self::processes`]).
    pub fn workflow_tracker(self) -> &'a WorkflowRunTracker {
        self.0.workflow_tracker()
    }
}
