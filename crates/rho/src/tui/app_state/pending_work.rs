//! What the person sent during a turn and the conversation does not show
//! yet: steers, the messages in the session's queue, and the panel that
//! lists both.

use std::collections::VecDeque;

use rho_protocol::SessionQueue;

use crate::tui::{
    pending_input::{AcceptedSteering, PendingInputAction, PendingInputPanel},
    QueuedPrompt,
};

/// Steers, the session's queue, and the panel that lists both.
#[derive(Default)]
pub(in crate::tui) struct PendingWorkUi {
    steering_prompts: VecDeque<QueuedPrompt>,
    accepted_steering: VecDeque<AcceptedSteering>,
    /// What waits in the daemon, as it last said.
    queue: SessionQueue,
    input_panel: PendingInputPanel,
    input_action: Option<PendingInputAction>,
}

impl PendingWorkUi {
    /// The steers the daemon does not have, in the order they go.
    pub(in crate::tui) fn unsent(&self) -> impl Iterator<Item = &QueuedPrompt> {
        self.steering_prompts.iter()
    }

    pub(in crate::tui) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How many the panel lists.
    pub(in crate::tui) fn len(&self) -> usize {
        self.steers() + self.queue.messages.len()
    }

    pub(in crate::tui) fn steers(&self) -> usize {
        self.accepted_steering.len() + self.steering_prompts.len()
    }

    pub(in crate::tui) fn steering_prompts(&self) -> &VecDeque<QueuedPrompt> {
        &self.steering_prompts
    }

    pub(in crate::tui) fn steering_prompts_mut(&mut self) -> &mut VecDeque<QueuedPrompt> {
        &mut self.steering_prompts
    }

    pub(in crate::tui) fn accepted_steering(&self) -> &VecDeque<AcceptedSteering> {
        &self.accepted_steering
    }

    pub(in crate::tui) fn accepted_steering_mut(&mut self) -> &mut VecDeque<AcceptedSteering> {
        &mut self.accepted_steering
    }

    pub(in crate::tui) fn queue(&self) -> &SessionQueue {
        &self.queue
    }

    pub(in crate::tui) fn set_queue(&mut self, queue: SessionQueue) {
        self.queue = queue;
    }

    /// Whether the daemon starts the next message by itself.
    pub(in crate::tui) fn queue_runs_on(&self) -> bool {
        !self.queue.held && !self.queue.messages.is_empty()
    }

    /// The daemon that ran the queue is gone, so it waits for the person.
    pub(in crate::tui) fn hold_queue(&mut self) {
        self.queue.held = true;
    }

    pub(in crate::tui) fn input_panel(&self) -> &PendingInputPanel {
        &self.input_panel
    }

    pub(in crate::tui) fn input_panel_mut(&mut self) -> &mut PendingInputPanel {
        &mut self.input_panel
    }

    pub(in crate::tui) fn input_action(&self) -> Option<&PendingInputAction> {
        self.input_action.as_ref()
    }

    pub(in crate::tui) fn set_input_action(&mut self, action: Option<PendingInputAction>) {
        self.input_action = action;
    }

    pub(in crate::tui) fn take_input_action(&mut self) -> Option<PendingInputAction> {
        self.input_action.take()
    }

    pub(in crate::tui) fn clear_input_action(&mut self) {
        self.input_action = None;
    }

    /// The TUI missed events that may have said the accepted steers applied.
    /// Those the model took do apply.
    pub(in crate::tui) fn doubt_accepted_steering(&mut self) {
        self.accepted_steering.retain(|steer| !steer.delivered);
        for steer in &mut self.accepted_steering {
            steer.in_doubt = true;
        }
    }

    /// Takes out the steers that may have applied unseen, oldest first.
    pub(in crate::tui) fn take_doubted_steering(&mut self) -> VecDeque<AcceptedSteering> {
        let (doubted, followed) = std::mem::take(&mut self.accepted_steering)
            .into_iter()
            .partition(|steer| steer.in_doubt);
        self.accepted_steering = followed;
        doubted
    }

    /// Counts the accepted steers, which no turn has any more, as unsent
    /// again, ahead of the others.
    pub(in crate::tui) fn take_back_accepted_steering(&mut self) {
        for steer in self.accepted_steering.drain(..).rev() {
            self.steering_prompts.push_front(steer.prompt);
        }
    }
}
