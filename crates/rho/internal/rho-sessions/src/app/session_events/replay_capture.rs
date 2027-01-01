//! Capture saved rows with the tools available when the turn ran.
use super::{
    plan_entries, CallIds, Capture, Count, HashMap, McpToolNames, Message, Path, PlanEntry,
    ProcessManager, ProjectedMessage, Replay, SavedTurn, SessionTools, TurnEntries, VecDeque,
};
use crate::tools::ui::SurfaceHost;
use rho_sdk::tool::Tool;
use std::sync::Arc;

/// What capture needs while a running turn holds the runtime exclusively.
pub struct ReplayTools {
    pub(super) named: HashMap<String, Arc<dyn Tool>>,
    mcp: McpToolNames,
    pub(super) processes: Option<ProcessManager>,
    pub(super) surfaces: Option<SurfaceHost>,
}

impl ReplayTools {
    pub fn new(tools: SessionTools<'_>) -> Self {
        Self {
            named: tools.registered().collect(),
            mcp: tools.mcp_report().tool_names(),
            processes: tools.processes().cloned(),
            surfaces: tools.surfaces().cloned(),
        }
    }
}

impl SavedTurn {
    /// `rows`, a saved session's display rows (`SavedHistory::display_rows`),
    /// as `tools` describe them now. Numbers their calls after those `ids`
    /// has counted.
    pub(in crate::app::session_events) fn capture(
        rows: &[ProjectedMessage],
        workspace: &Path,
        tools: SessionTools<'_>,
        ids: &mut CallIds,
    ) -> Self {
        Self::render(
            rows,
            workspace,
            &ReplayTools::new(tools),
            ids,
            plan_entries(&tools.todo_state()),
        )
    }

    pub(in crate::app::session_events) fn render(
        rows: &[ProjectedMessage],
        workspace: &Path,
        tools: &ReplayTools,
        ids: &mut CallIds,
        plan: Vec<PlanEntry>,
    ) -> Self {
        let mcp_tools = tools.mcp.clone();
        let mut results: HashMap<&str, VecDeque<&ProjectedMessage>> = HashMap::new();
        for row in rows {
            if let Message::ToolResult(result) = &row.message {
                results
                    .entry(result.id.as_str())
                    .or_default()
                    .push_back(row);
            }
        }
        let mut calls = Capture {
            tools,
            ids,
            results,
            opened: Vec::new(),
        };
        // Rendering once, a row at a time, records the calls, finds the
        // events no client can be sent and counts those it is, through
        // `FinishedCalls`, without holding the events.
        let processes = tools.processes.clone();
        let mut replay = Replay::new(workspace, &mcp_tools, processes.clone());
        let mut count = Count::default();
        let mut entries = TurnEntries::default();
        for row in rows {
            replay.row(row, &mut calls);
            count.take(replay.take_events());
            // A script's surfaces go before its result, which does not repeat
            // them, so no replay may start between the two.
            let settled = count.settled_at().filter(|_| replay.scripts.is_empty());
            entries.row(row.origin.as_ref(), settled);
        }
        replay.finish(&plan);
        count.take(replay.take_events());
        count.finished_calls.finish(&mut count.ready);
        count.send_ready();
        entries.end(count.sent);
        Self {
            rows: rows.to_vec(),
            workspace: workspace.to_owned(),
            mcp_tools,
            calls: calls.opened,
            processes,
            plan,
            rendered: count.rendered,
            sent: count.sent,
            sizes: count.sizes,
            deferrable: count.deferrable,
            surfaces: count.surfaces,
            unencodable: count.unencodable,
            entries,
        }
    }
}
