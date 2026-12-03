//! Steps every ACP connection takes the same way, whichever protocol it
//! speaks ([`super::driver`] for v1, [`super::v2`] for v2): serving rho's
//! tools, a refused resume, the first prompt and a queued next turn, and how
//! a connection's end settles.

use super::{
    agent_tools::Served,
    driver::{render, DriverOutcome},
    handshake::error,
};
use crate::cli_runtime::{
    agent_event::{render::EventRenderer, AgentEvent},
    parent_messages::{Delivered, ParentMessage},
    status_sink::StatusSink,
    stream_effect::{StatusPatch, StreamEffect},
};
use agent_client_protocol::{Error, ErrorCode};
use rho_tools::cancellation::RunCancellation;

/// The tools the run serves its agent, declared over the connection when
/// the agent takes them there (`takes_over_connection`, the capability
/// `capability` names), else over a stdio bridge. One no bridge opens for is
/// told nothing of the tools, and the run says so.
pub(super) fn serve<'s>(
    served: Option<&'s Served>,
    takes_over_connection: bool,
    capability: &str,
    renderer: &mut EventRenderer,
    sink: &mut StatusSink,
) -> Option<&'s Served> {
    let served = served?;
    if takes_over_connection {
        return Some(served);
    }
    match served.open_bridge() {
        Ok(()) => Some(served),
        Err(why) => {
            render(renderer, sink, AgentEvent::Notice(format!("acp: the agent takes no MCP server over its connection ({capability}), and rho could not serve it one over stdio, so it gets none of rho's tools: {why}")));
            None
        }
    }
}

/// The run's error for a `session/resume` the agent refused. Its own
/// refusal, not a sign-in it wants, says the conversation is not there to
/// resume.
pub(super) fn resume_refused(sink: &mut StatusSink, refused: Error) -> Error {
    if refused.code != ErrorCode::AUTH_REQUIRED {
        sink.conversation_not_restored();
    }
    error(format!("acp: session/resume: {refused}"))
}

/// The texts of the run's first prompt, in order: the background results
/// it carries as a block of their own, ahead of the prompt, so the agent
/// reads where they end and the person's text begins.
pub(super) fn first_prompt(prompt: &str, results: Option<&ParentMessage>) -> Vec<String> {
    results
        .map(ParentMessage::framed)
        .into_iter()
        .chain([prompt.to_owned()])
        .collect()
}

/// The first prompt is out: the results it carried are delivered, and the
/// run names the agent's `session`. Recorded only now: a later turn resumes
/// the session this names, and one that never took a prompt holds no
/// conversation to resume.
pub(super) fn prompt_sent(sink: &mut StatusSink, results: Option<ParentMessage>, session: &str) {
    if let Some(results) = results {
        delivered(sink, results);
    }
    sink.apply_effect(StreamEffect::Status(StatusPatch {
        runtime_session_id: Some(session.to_owned()),
        ..StatusPatch::default()
    }));
}

/// A parent message went out as the agent's next turn.
pub(super) fn delivered(sink: &mut StatusSink, message: ParentMessage) {
    for event in message.settle(Delivered::NextTurn) {
        sink.apply_effect(StreamEffect::Attachment(event));
    }
}

/// How a connection that ended settles. Local cancellation is
/// authoritative on every path, not only when a stop reason arrives: an
/// agent that closes stdio, or a failed `session/cancel` send, still
/// settles as stopped (`stopped`), with the diagnostic kept.
pub(super) fn ended<T>(
    outcome: Result<T, Error>,
    cancellation: &RunCancellation,
    renderer: &mut EventRenderer,
    sink: &mut StatusSink,
    stopped: impl FnOnce(DriverOutcome) -> T,
) -> Result<T, String> {
    match outcome {
        Ok(outcome) => Ok(outcome),
        Err(source) if cancellation.is_cancelled() => {
            render(
                renderer,
                sink,
                AgentEvent::Notice(format!("acp: after cancellation: {source}")),
            );
            Ok(stopped(DriverOutcome::stopped(renderer, None)))
        }
        Err(source) => Err(format!("acp: {source}")),
    }
}
