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
pub(crate) struct SessionTools<'a>(&'a AppToolSet);

/// A tool set that offers no tools, whose view replays the rows of a
/// session no tools of Rho's run: one a handoff moved to an agent of
/// another runtime, which brings its own.
pub(crate) struct NoTools(AppToolSet);

impl NoTools {
    pub(crate) fn new() -> Self {
        Self(AppToolSet::disabled())
    }

    pub(crate) fn view(&self) -> SessionTools<'_> {
        SessionTools(&self.0)
    }
}

impl<'a> SessionTools<'a> {
    /// A copy of what a replay reads of the tools, kept past a borrow of the
    /// runtime a turn holds. It has no plan, which the turn's end replays.
    pub(crate) fn for_replay(self) -> AppToolSet {
        self.0.for_replay()
    }

    pub(crate) fn of(tools: &'a AppToolSet) -> Self {
        Self(tools)
    }

    /// A view of `tools`, for host tests that have no runtime.
    #[cfg(test)]
    pub(in crate::app) fn of_tool_set_for_tests(tools: &'a AppToolSet) -> Self {
        Self(tools)
    }

    /// The names of all it can call, those only a script can too, sorted.
    #[cfg(test)]
    pub(crate) fn names(self) -> Vec<String> {
        let tools = self.0.tools().iter();
        let mut names: Vec<_> = tools.map(|tool| tool.spec().name).collect();
        names.sort();
        names
    }

    /// Whether the session offers a tool named `name`.
    pub(crate) fn contains(self, name: &str) -> bool {
        self.0.contains(name)
    }

    /// The tool the session offers as `name`, to call outside a model turn.
    pub(crate) fn tool_named(self, name: &str) -> Option<Arc<dyn Tool>> {
        self.0.tool_named(name)
    }

    pub(crate) fn mcp_catalog(self) -> &'a McpCatalog {
        self.0.mcp_catalog()
    }

    pub(crate) fn mcp_report(self) -> &'a McpSessionReport {
        self.0.mcp_report()
    }

    /// The session's A2UI surfaces, when it offers the `ui` tool.
    pub(crate) fn surfaces(self) -> Option<&'a crate::tools::ui::SurfaceHost> {
        self.0.surfaces()
    }

    /// The session's side of the daemon's pull request service, when it
    /// offers the pull request tools.
    pub(crate) fn pull_requests(self) -> Option<&'a crate::app::pull_requests::PullRequestInbox> {
        self.0.pull_requests()
    }

    /// The session's side of the daemon's triggers, when the daemon wakes it.
    pub(crate) fn triggers(self) -> Option<&'a crate::app::triggers::TriggerInbox> {
        self.0.triggers()
    }

    /// The session's todo checklist, shared with its `todo` tool.
    pub(crate) fn todo_state(self) -> TodoState {
        self.0.todo_state()
    }

    /// The session's background processes, when it may run any. Only the
    /// daemon's T3 wake watchers read them.
    pub(crate) fn processes(self) -> Option<&'a ProcessManager> {
        self.0.processes()
    }

    /// The session's in-process subagents, when it may start any: the
    /// daemon's idle watcher reads them, and its event mapping names the
    /// subagent each `agent` call started.
    pub(crate) fn subagents(self) -> Option<&'a SubagentManager> {
        self.0.subagents()
    }

    /// The session's workflow runs (see [`Self::processes`]).
    pub(crate) fn workflow_tracker(self) -> &'a WorkflowRunTracker {
        self.0.workflow_tracker()
    }
}
