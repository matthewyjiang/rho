use std::sync::Arc;

use crate::{
    model::{ContentBlock, Message, ToolCall},
    session::{HostToolCalls, SessionCore},
    tool::{Tool, ToolInvocationSource},
    Error, ToolCallId,
};

use super::{
    apply_staged_steering, tool_batch, tool_settlement::interrupted_result, Rho, RunControl,
};

/// Pair calls already present in history when cancellation or failure prevents
/// them from entering the synchronous scheduler, which normally owns cleanup.
pub(super) fn interrupt_unstarted_calls(calls: Vec<StagedCall>, history: &mut Vec<Message>) {
    history.extend(
        calls
            .iter()
            .map(|entry| Message::ToolResult(interrupted_result(&entry.call).into())),
    );
}

pub(super) struct StagedCall {
    pub(super) call: ToolCall,
    pub(super) id: ToolCallId,
    pub(super) source: ToolInvocationSource,
    pub(super) tool: Option<Arc<dyn Tool>>,
}

pub(super) struct AsyncToolCall {
    pub(super) call: ToolCall,
    pub(super) id: ToolCallId,
    pub(super) tool: Arc<dyn Tool>,
}

impl StagedCall {
    pub(super) fn new(
        call: ToolCall,
        source: ToolInvocationSource,
        tool: Option<Arc<dyn Tool>>,
    ) -> Self {
        let id = ToolCallId::from_string(call.id.clone())
            .expect("validated provider tool call ID is nonempty");
        Self {
            call,
            id,
            source,
            tool,
        }
    }
}

/// Resolve against the advertisement snapshot, before choosing a scheduler.
pub(super) fn split_tool_calls(
    calls: Vec<ToolCall>,
    runtime: &Rho,
    advertised: &[crate::model::ToolSpec],
) -> (Vec<AsyncToolCall>, Vec<StagedCall>) {
    let mut async_calls = Vec::new();
    let mut sync_calls = Vec::new();
    for call in calls {
        let tool = advertised
            .iter()
            .any(|spec| spec.name == call.name)
            .then(|| runtime.tools.get(&call.name))
            .flatten();
        let staged = StagedCall::new(call, ToolInvocationSource::Model, tool);
        match staged {
            StagedCall {
                call,
                id,
                tool: Some(tool),
                ..
            } if call.execution == crate::tool::ToolExecutionMode::Async
                && tool.execution_mode() == crate::tool::ToolExecutionMode::Async =>
            {
                async_calls.push(AsyncToolCall { call, id, tool });
            }
            staged => sync_calls.push(staged),
        }
    }
    (async_calls, sync_calls)
}

pub(super) struct StagedToolTurn {
    calls: Vec<StagedCall>,
}

impl StagedToolTurn {
    pub(super) fn model_requested(calls: Vec<StagedCall>) -> Self {
        Self { calls }
    }

    /// Stages a host batch. Unlike model calls, host calls resolve against
    /// every registered tool, not only the advertised subset, and never detach
    /// as async jobs because no provider marked them async.
    pub(super) fn host_requested(calls: HostToolCalls, runtime: &Rho) -> Self {
        let calls = calls
            .into_calls()
            .into_iter()
            .map(|call| {
                let tool = runtime.tools.get(&call.name);
                StagedCall::new(call, ToolInvocationSource::Host, tool)
            })
            .collect();
        Self { calls }
    }

    pub(super) fn is_host_requested(&self) -> bool {
        self.calls
            .iter()
            .all(|call| call.source == ToolInvocationSource::Host)
    }

    /// Pairs every staged call with an interrupted result when the turn
    /// cannot start.
    pub(super) fn interrupt_unstarted(self, history: &mut Vec<Message>) {
        interrupt_unstarted_calls(self.calls, history);
    }
}

/// Runs the staged calls, then applies staged steering for the next step. A
/// cancelled batch is [`Error::Cancelled`], its results in `history`.
pub(super) async fn run_staged_tool_turn(
    core: &Arc<SessionCore>,
    runtime: &Rho,
    tool_turn: &mut StagedToolTurn,
    history: &mut Vec<Message>,
    control: &mut RunControl<'_>,
) -> Result<(), Error> {
    let cancelled = tool_batch::execute(
        core,
        runtime,
        std::mem::take(&mut tool_turn.calls),
        history,
        control,
    )
    .await?;
    if cancelled {
        return Err(Error::Cancelled);
    }
    apply_staged_steering(
        control.steering,
        history,
        control.events,
        control.cancellation,
    )
    .await
}

/// Content of the newest completed assistant message, cloned once for the
/// terminal run outcome instead of re-cloned on every step.
pub(super) fn final_assistant_content(history: &[Message]) -> Vec<ContentBlock> {
    history
        .iter()
        .rev()
        .find_map(Message::completed_assistant_content)
        .map(<[ContentBlock]>::to_vec)
        .unwrap_or_default()
}
