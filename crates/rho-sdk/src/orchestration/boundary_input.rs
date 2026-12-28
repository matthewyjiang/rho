use super::*;
use crate::boundary_input::BoundaryReply;

pub(super) enum Collected {
    Empty,
    Applied,
    FinishAfterTool(String),
    /// Nothing, and an empty answer to the next request ends the run.
    MayEnd,
}

pub(super) struct TerminalCall {
    id: String,
    step: [Message; 2],
}

impl TerminalCall {
    pub(super) fn retained(&self, id: &str, history: &[Message]) -> bool {
        self.id == id
            && history
                .windows(self.step.len())
                .rev()
                .any(|pair| pair == self.step)
    }
}

/// The index comes only from the immediately preceding model sync batch.
/// Require its exact unmodified suffix: steering or other results disqualify it.
pub(super) fn terminal_call(history: &[Message], index: usize) -> Option<TerminalCall> {
    let [assistant, Message::ToolResult(result)] = &history[index..] else {
        return None;
    };
    let Some([ContentBlock::ToolCall(call)]) = assistant.completed_assistant_content() else {
        return None;
    };
    let id = &call.id;
    (call.execution == crate::tool::ToolExecutionMode::Sync
        && &result.id == id
        && result.status == crate::model::ToolResultStatus::Succeeded
        && result.images.is_empty()
        && !history[..index].iter().any(|message| {
            message.completed_assistant_content().is_some_and(|blocks| {
                blocks
                    .iter()
                    .any(|block| matches!(block, ContentBlock::ToolCall(call) if &call.id == id))
            })
        }))
    .then(|| TerminalCall {
        id: id.clone(),
        step: [assistant.clone(), Message::ToolResult(result.clone())],
    })
}

/// Keep the checkpoint the skipped request would have saved. A steer may
/// arrive with the host reply or during persistence; check both windows.
pub(super) async fn prepare_finish(
    history: &[Message],
    control: &mut RunControl<'_>,
    checkpoints: &mut checkpoint::Checkpoints,
    core: &SessionCore,
    runtime: &Rho,
) -> Result<bool, Error> {
    drain_commands(control.commands, control.steering);
    if control.steering.has_staged() || control.steering.has_applied() {
        return Ok(false);
    }
    let save = checkpoints.save(core, runtime, history);
    accepting_commands(control.commands, control.steering, save).await?;
    drain_commands(control.commands, control.steering);
    if control.cancellation.is_cancelled() {
        return Err(Error::Cancelled);
    }
    Ok(!control.steering.has_staged())
}

/// Requests host input while no synchronous tool batch or provider call is active.
/// Acceptance and history checkpointing are synchronous after the reply, so a host
/// can commit its reservation without racing event backpressure or cancellation.
pub(super) async fn collect(
    runtime: &Rho,
    core: &SessionCore,
    run_id: &RunId,
    boundary: crate::InputBoundary,
    history: &mut Vec<Message>,
    cancellation: &CancellationToken,
    events: &mpsc::Sender<RunEvent>,
) -> Result<Collected, Error> {
    let reply = ask(runtime, core, run_id, boundary, cancellation, events).await?;
    take(reply, core, run_id, history, cancellation, events).await
}

/// Asks before an end-turn response commits. The host may hold this checkpoint
/// open while background work the turn waits for still runs, so a steer makes
/// the run leave it. The steer applies at once: withdrawn later, it would leave
/// the next step nothing new to send.
pub(super) async fn collect_before_completion(
    runtime: &Rho,
    core: &SessionCore,
    run_id: &RunId,
    history: &mut Vec<Message>,
    control: &mut RunControl<'_>,
) -> Result<Collected, Error> {
    let boundary = crate::InputBoundary::BeforeCompletion;
    let (cancellation, events) = (control.cancellation, control.events);
    let reply = tokio::select! {
        biased;
        reply = ask(runtime, core, run_id, boundary, cancellation, events) => Some(reply?),
        () = accept_until_staged(control.commands, control.steering) => None,
    };
    if let Some(reply) = reply {
        let taken = take(reply, core, run_id, history, cancellation, events);
        let taken = accepting_commands(control.commands, control.steering, taken).await?;
        // A steer that arrived with the reply applies too.
        drain_commands(control.commands, control.steering);
        if !control.steering.has_staged() {
            return Ok(taken);
        }
    }
    apply_staged_steering(control.steering, history, events, cancellation).await?;
    Ok(Collected::Applied)
}

async fn ask(
    runtime: &Rho,
    core: &SessionCore,
    run_id: &RunId,
    boundary: crate::InputBoundary,
    cancellation: &CancellationToken,
    events: &mpsc::Sender<RunEvent>,
) -> Result<BoundaryReply, Error> {
    let Some(source) = &runtime.boundary_inputs else {
        let (accepted, _) = tokio::sync::oneshot::channel();
        return Ok(BoundaryReply::Respond {
            input: None,
            accepted,
        });
    };
    tokio::select! {
        biased;
        () = cancellation.cancelled() => Err(Error::Cancelled),
        () = events.closed() => Err(Error::Interrupted { message: "run event consumer disconnected".into(), source: None }),
        reply = source.request(core.id(), run_id, boundary) => reply,
    }
}

async fn take(
    reply: BoundaryReply,
    core: &SessionCore,
    run_id: &RunId,
    history: &mut Vec<Message>,
    cancellation: &CancellationToken,
    events: &mpsc::Sender<RunEvent>,
) -> Result<Collected, Error> {
    let (input, accepted) = match reply {
        BoundaryReply::Respond { input, accepted } => (input, accepted),
        BoundaryReply::FinishAfterTool(id) => return Ok(Collected::FinishAfterTool(id)),
        BoundaryReply::RespondOrEnd => return Ok(Collected::MayEnd),
    };
    if let Some(input) = &input {
        // Typed so readers never mistake host input for human steering;
        // providers still receive the host-framed blocks as user content.
        history.push(Message::BoundaryInput(input.blocks().into()));
        // Acknowledgement releases host reservations. Checkpoint first so an
        // event-consumer disconnect or dropped Run cannot discard accepted
        // findings with the rest of an uncommitted working history.
        core.commit(history.clone())?;
    }
    let _ = accepted.send(());
    let Some(input) = input else {
        return Ok(Collected::Empty);
    };
    emit(
        events,
        cancellation,
        RunEvent::BoundaryInputApplied {
            session_id: core.id().clone(),
            run_id: run_id.clone(),
            input,
        },
    )
    .await?;
    Ok(Collected::Applied)
}
