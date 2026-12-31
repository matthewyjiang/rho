//! The live handle of a delegated run: its status, its cancellation, and how
//! its parent's messages reach it.

use rho_other_agents::subagent::RunStatus;
use rho_tools::cancellation::RunCancellation;

use crate::app::{
    agent_concurrency::QueueWatch,
    subagent_messaging::{SteeringSlot, ValidatedMessage},
    subagent_pool::RunSession,
};

/// How a live handle can accept parent plain-text messages.
#[derive(Clone, Debug)]
pub(super) enum MessagingSupport {
    /// Rho runtime: the child session's handle is published once it opens.
    Rho { steering: SteeringSlot },
    /// ACP runtimes: steered into the running turn when the agent supports
    /// `_session/steering`, otherwise delivered as the next `session/prompt`.
    Queued {
        messages: rho_other_agents::cli_runtime::parent_messages::ParentMessageHandle,
    },
}

/// Messaging ports created with the run handle, before the session task starts.
pub(super) struct RuntimeMessagingPorts {
    pub(super) messaging: MessagingSupport,
    pub(super) steering_slot: Option<SteeringSlot>,
    pub(super) parent_rx:
        Option<rho_other_agents::cli_runtime::parent_messages::ParentMessageInbox>,
}

impl MessagingSupport {
    /// Decides messaging support and the run's ports together, so the
    /// handle and session task cannot disagree about which path is live.
    pub(super) fn for_runtime(
        runtime: &crate::app::agent_binding::BoundRuntime,
    ) -> RuntimeMessagingPorts {
        match runtime {
            crate::app::agent_binding::BoundRuntime::ClaudeCli { .. }
            | crate::app::agent_binding::BoundRuntime::Antigravity { .. }
            | crate::app::agent_binding::BoundRuntime::Devin { .. }
            | crate::app::agent_binding::BoundRuntime::Kiro { .. } => {
                let (handle, inbox) =
                    rho_other_agents::cli_runtime::parent_messages::message_channel();
                RuntimeMessagingPorts {
                    messaging: Self::Queued { messages: handle },
                    steering_slot: None,
                    parent_rx: Some(inbox),
                }
            }
            crate::app::agent_binding::BoundRuntime::Rho { .. } => {
                let steering = SteeringSlot::new();
                RuntimeMessagingPorts {
                    messaging: Self::Rho {
                        steering: steering.clone(),
                    },
                    steering_slot: Some(steering),
                    parent_rx: None,
                }
            }
        }
    }
}

#[derive(Clone)]
pub struct AgentRunHandle {
    /// A cancelled follow-up may never have taken over the files.
    pub(super) previous: Option<tokio::sync::watch::Receiver<RunStatus>>,
    pub(super) cancellation: RunCancellation,
    pub(super) status: tokio::sync::watch::Receiver<RunStatus>,
    pub(super) completion: tokio::sync::watch::Receiver<bool>,
    pub(super) messaging: MessagingSupport,
    /// Where the run waits for capacity, while it does.
    pub(super) queue: QueueWatch,
    /// The session the run shows its events under; `None` for a run on
    /// an external runtime that nobody follows.
    pub(super) session: Option<RunSession>,
}

impl AgentRunHandle {
    pub(crate) fn cancel(&self) {
        self.cancellation.cancel();
    }

    pub(crate) fn status(&self) -> RunStatus {
        self.status.borrow().clone()
    }

    pub(crate) fn is_complete(&self) -> bool {
        *self.completion.borrow()
    }

    pub(crate) async fn wait(&mut self) -> RunStatus {
        while !*self.completion.borrow() {
            if self.completion.changed().await.is_err() {
                break;
            }
        }
        self.status()
    }

    /// Where the run waits for capacity; see [`QueueWatch::place`].
    pub(crate) fn queue(&self) -> QueueWatch {
        self.queue.clone()
    }

    /// The session the run shows its events under: the one a Rho child
    /// saves, or the one a run on an external runtime is recorded under;
    /// `None` for an external run nobody follows.
    pub(crate) fn session(&self) -> Option<&RunSession> {
        self.session.as_ref()
    }

    /// Which run still owns the files when another follow-up is requested.
    pub(crate) fn artifact_writer(&self) -> tokio::sync::watch::Receiver<RunStatus> {
        self.previous
            .as_ref()
            .filter(|rx| rx.has_changed().is_ok())
            .unwrap_or(&self.status)
            .clone()
    }

    /// Clone of the live status watch used while the run is in flight.
    pub(crate) fn clone_status_watch(&self) -> tokio::sync::watch::Receiver<RunStatus> {
        self.status.clone()
    }

    /// Stages a parent message for the next Rho provider turn or CLI child turn.
    pub(crate) async fn message_from_parent(
        &self,
        message: &ValidatedMessage,
    ) -> anyhow::Result<()> {
        match &self.messaging {
            MessagingSupport::Rho { steering } => {
                if self.is_complete() {
                    anyhow::bail!("delegated run has already finished");
                }
                steering.send(message).await
            }
            MessagingSupport::Queued { messages } => {
                if self.is_complete() {
                    anyhow::bail!("delegated run has already finished");
                }
                // Drain frames the body the same way Rho steering does.
                messages
                    .send(message.as_str().to_string())
                    .map_err(|error| anyhow::anyhow!("{error}"))
            }
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn controlled_for_test(
        status: tokio::sync::watch::Receiver<RunStatus>,
        completion: tokio::sync::watch::Receiver<bool>,
        cancellation: RunCancellation,
    ) -> Self {
        let (messages, inbox) = rho_other_agents::cli_runtime::parent_messages::message_channel();
        // No child reads this inbox; parent messages fail closed.
        drop(inbox);
        Self {
            previous: None,
            cancellation,
            status,
            completion,
            messaging: MessagingSupport::Queued { messages },
            queue: QueueWatch::default(),
            session: None,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn completed_for_test(status: RunStatus) -> Self {
        let (_status_tx, status_rx) = tokio::sync::watch::channel(status);
        let (_completion_tx, completion_rx) = tokio::sync::watch::channel(true);
        let (messages, inbox) = rho_other_agents::cli_runtime::parent_messages::message_channel();
        // Drop the inbox so late parent messages fail closed like a finished run.
        drop(inbox);
        Self {
            previous: None,
            cancellation: RunCancellation::new(),
            status: status_rx,
            completion: completion_rx,
            messaging: MessagingSupport::Queued { messages },
            queue: QueueWatch::default(),
            session: None,
        }
    }
}
