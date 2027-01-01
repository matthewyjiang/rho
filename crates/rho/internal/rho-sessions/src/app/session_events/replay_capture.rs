//! Capture saved rows with the tools available when the turn ran.
use super::{
    plan_entries, CallIds, Capture, Count, HashMap, McpToolNames, Message, Path, PlanEntry,
    ProcessManager, ProjectedMessage, Replay, ReplayStart, SavedTurn, SessionTools, TurnEntries,
    VecDeque,
};
use crate::{
    session::tree::{DisplayRows, SavedRow},
    tools::ui::SurfaceHost,
};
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
            /*display*/ None,
            &mut Vec::new(),
        )
    }

    pub(in crate::app::session_events) fn render(
        rows: &[ProjectedMessage],
        workspace: &Path,
        tools: &ReplayTools,
        ids: &mut CallIds,
        plan: Vec<PlanEntry>,
        display: Option<&DisplayRows>,
        pending_closes: &mut Vec<super::ToolCallId>,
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
        // A provider can reuse a saved id. Only later results before its
        // next open need this occurrence's card and accumulated output.
        let mut final_results = vec![false; rows.len()];
        let mut seen = std::collections::HashSet::new();
        for (index, row) in rows.iter().enumerate().rev() {
            let blocks = match &row.message {
                Message::ToolResult(result) => {
                    final_results[index] = seen.insert(result.id.as_str());
                    continue;
                }
                Message::AbortedAssistant(assistant) => &assistant.content[..],
                message => message.completed_assistant_content().unwrap_or_default(),
            };
            for block in blocks {
                if let rho_sdk::model::ContentBlock::ToolCall(call) = block {
                    seen.remove(call.id.as_str());
                }
            }
        }
        let mut starts = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            replay.row(row, &mut calls);
            count.take(replay.take_events());
            // A script's surfaces go before its result, which does not repeat
            // them, so no replay may start between the two.
            let settled = count.settled_at().filter(|_| replay.scripts.is_empty());
            entries.row(row.origin.as_ref(), settled);
            if let Message::ToolResult(result) = &row.message {
                if final_results[index] {
                    replay.calls.remove(&result.id);
                }
            }
            if let Some(sent) = settled.filter(|_| {
                replay.calls.is_empty()
                    && rows
                        .get(index + 1)
                        .is_some_and(|next| next.origin.is_some())
            }) {
                starts.push(ReplayStart {
                    row: index + 1,
                    call: calls.opened.len(),
                    rendered: count.rendered,
                    sent,
                });
            }
        }
        pending_closes.extend(replay.unfinished());
        let closes = if display.is_none_or(|group| group.final_group) {
            std::mem::take(pending_closes)
        } else {
            Vec::new()
        };
        replay.finish(&closes, &plan);
        count.take(replay.take_events());
        count.finished_calls.finish(&mut count.ready);
        count.send_ready();
        entries.end(count.sent);
        let recent = display
            .filter(|display| display.final_group)
            .and_then(|display| {
                let last = &display.through.as_ref()?.node;
                let start = rows
                    .iter()
                    .rposition(|row| {
                        row.origin
                            .as_ref()
                            .is_some_and(|origin| &origin.node != last)
                    })
                    .map_or(0, |index| index + 1);
                Some(Arc::from(&rows[start..]))
            });
        Self {
            recent,
            rows: rows
                .iter()
                .map(|row| match display {
                    Some(display) => display.saved(row),
                    None => SavedRow::Inline(Box::new(row.clone())),
                })
                .collect(),
            first_message: count.first_message,
            person: rows.iter().filter_map(super::newest::person_text).collect(),
            starts,
            final_results,
            workspace: workspace.to_owned(),
            mcp_tools,
            calls: calls.opened,
            closes,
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
