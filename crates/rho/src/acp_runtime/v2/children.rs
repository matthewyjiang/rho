//! The children a v2 agent starts on its own, recorded as its run's host
//! asks ([`RuntimeChildren`]).
//!
//! claude-agent-acp 0.114.0 announces a Task subagent on the root session
//! (`subagent_update`, with its title, description and state), hands it its
//! task there (`session_message` from the root to the child), streams its
//! work under the child's session id, mirrors its `idle` onto the root's
//! announcement, and hands its reply back (`session_message` from the child,
//! which the root's own reply carries on). The child's run starts with its
//! task and ends with its first `idle`, from either side; a later task to
//! the same child starts another run. Its reply is what it said, as a
//! run's is: the hand-back repeats it, so it is not read.

use std::{collections::HashMap, path::Path};

use agent_client_protocol::{schema::MaybeUndefined, v2::schema as v2};

use super::{
    tool_calls::ToolCalls,
    updates::{self, TurnEnd},
};
use crate::{
    acp_runtime::{
        driver::{render, DriverOutcome},
        runtime_children::{RuntimeChild, RuntimeChildren},
        session::settle,
        turn::TurnClassification,
    },
    cli_runtime::{
        agent_event::{render::EventRenderer, AgentEvent},
        status_sink::StatusSink,
        CliPrompt, PromptBlock,
    },
};

/// What a child's run says if the agent's process ends while it works.
const OUTLIVED: &str = "acp: the agent's process ended before this subagent did";

/// The run's children, by the agent's id for each.
pub(super) struct Children<'a> {
    host: Option<&'a dyn RuntimeChildren>,
    cwd: &'a Path,
    known: HashMap<String, Child>,
}

/// A child the agent announced.
#[derive(Default)]
struct Child {
    title: Option<String>,
    description: Option<String>,
    /// Its run, from its task until it goes `idle`, while the host
    /// records it.
    run: Option<ChildRun>,
}

/// One task's run of a child, rendered as the run renders its own work.
struct ChildRun {
    sink: StatusSink,
    renderer: EventRenderer,
    tool_calls: ToolCalls,
}

impl<'a> Children<'a> {
    /// The children of a run whose host records them as `host` asks, if it
    /// does, working in `cwd`.
    pub(super) fn new(host: Option<&'a dyn RuntimeChildren>, cwd: &'a Path) -> Self {
        Self {
            host,
            cwd,
            known: HashMap::new(),
        }
    }

    /// The root announced a child, or changed what it says of one.
    pub(super) async fn announced(&mut self, update: v2::SubagentUpdate) {
        let id = update.session_id.to_string();
        let child = self.known.entry(id.clone()).or_default();
        patch(&mut child.title, update.title);
        patch(&mut child.description, update.description);
        if let MaybeUndefined::Value(v2::StateUpdate::Idle(idle)) = update.state {
            self.idle(&id, idle.stop_reason.as_ref()).await;
        }
    }

    /// The root sent a message: a task, when it went to a child, which
    /// starts the child's run.
    pub(super) fn messaged(&mut self, message: &v2::SessionMessage, root: &str) {
        let (MaybeUndefined::Value(sender), MaybeUndefined::Value(recipient)) =
            (&message.sender_session_id, &message.recipient_session_id)
        else {
            return;
        };
        let Some(child) = self.known.get_mut(&recipient.to_string()) else {
            return;
        };
        if sender.to_string() != root || child.run.is_some() {
            return;
        }
        let task = match &message.content {
            MaybeUndefined::Value(content) => prompt(content),
            MaybeUndefined::Undefined | MaybeUndefined::Null => CliPrompt::text(""),
        };
        let started = RuntimeChild {
            id: recipient.to_string(),
            title: child.title.clone(),
            description: child.description.clone(),
            task,
        };
        let Some(mut sink) = self.host.and_then(|host| host.started(started)) else {
            return;
        };
        sink.mark_running();
        child.run = Some(ChildRun {
            sink,
            renderer: EventRenderer::new(self.cwd.to_path_buf()),
            tool_calls: ToolCalls::default(),
        });
    }

    /// An update of a session other than the root's: a child's, rendered
    /// into its run, if it has one.
    pub(super) async fn update(&mut self, notification: v2::UpdateSessionNotification) {
        let id = notification.session_id.to_string();
        if let v2::SessionUpdate::StateUpdate(v2::StateUpdate::Idle(idle)) = &notification.update {
            self.idle(&id, idle.stop_reason.as_ref()).await;
            return;
        }
        let Some(run) = self.known.get_mut(&id).and_then(|child| child.run.as_mut()) else {
            return;
        };
        match updates::rendered(&notification.update, &mut run.tool_calls) {
            None => {}
            Some(Ok(update)) => render(&mut run.renderer, &mut run.sink, update.into()),
            Some(Err(source)) => render(
                &mut run.renderer,
                &mut run.sink,
                AgentEvent::Notice(source.to_string()),
            ),
        }
    }

    /// The agent's process ends: the runs of children still working end
    /// stopped, as the process takes them with it.
    pub(super) async fn end(self) {
        for (id, child) in self.known {
            if let Some(mut run) = child.run {
                render(
                    &mut run.renderer,
                    &mut run.sink,
                    AgentEvent::Notice(OUTLIVED.into()),
                );
                let outcome = DriverOutcome::stopped(&run.renderer, Some(id));
                settle(run.sink, Ok(outcome)).await;
            }
        }
    }

    /// Child `id` went `idle`, as `stop` says: its run ends.
    async fn idle(&mut self, id: &str, stop: Option<&v2::StopReason>) {
        let Some(mut run) = self.known.get_mut(id).and_then(|child| child.run.take()) else {
            return;
        };
        // A child's cancel is its parent agent stopping it, not a failure
        // of its own, as a root's cancel Rho did not ask for is.
        let stopped = matches!(stop, Some(v2::StopReason::Cancelled));
        let end = TurnEnd::of(stop, /*cancelled_by_us*/ stopped);
        render(
            &mut run.renderer,
            &mut run.sink,
            AgentEvent::TurnEnded(end.reason),
        );
        let outcome = match end.classification {
            TurnClassification::Stopped => DriverOutcome::stopped(&run.renderer, Some(id.into())),
            classification => DriverOutcome::ended(classification, &run.renderer, id.into()),
        };
        settle(run.sink, Ok(outcome)).await;
    }
}

/// Applies a v2 patch of a display field: unset leaves it, `null` clears it.
fn patch(field: &mut Option<String>, value: MaybeUndefined<String>) {
    match value {
        MaybeUndefined::Undefined => {}
        MaybeUndefined::Null => *field = None,
        MaybeUndefined::Value(value) => *field = Some(value),
    }
}

/// A task's content as a prompt: its text and images, in order; other
/// blocks are not a prompt's.
fn prompt(content: &[v2::ContentBlock]) -> CliPrompt {
    CliPrompt::from_blocks(
        content
            .iter()
            .filter_map(|block| match block {
                v2::ContentBlock::Text(text) => Some(PromptBlock::Text {
                    text: text.text.clone(),
                }),
                v2::ContentBlock::Image(image) => Some(PromptBlock::Image {
                    mime_type: image.mime_type.to_string(),
                    data: image.data.clone(),
                }),
                _ => None,
            })
            .collect(),
    )
}

#[cfg(test)]
#[path = "children_tests.rs"]
mod tests;
