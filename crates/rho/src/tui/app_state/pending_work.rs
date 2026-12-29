//! The messages in the session's queue, which the conversation does not show
//! yet, and the panel that lists them.

use rho_protocol::{QueuedMessage, SessionQueue, TurnId};

use crate::tui::pending_input::{PendingInputAction, PendingInputPanel};

/// The session's queue, and the panel that lists it.
#[derive(Default)]
pub(in crate::tui) struct PendingWorkUi {
    /// What waits in the daemon, as it last said.
    queue: SessionQueue,
    /// Those of it that the model took, which show in the conversation once
    /// its request ends.
    delivered: Vec<TurnId>,
    input_panel: PendingInputPanel,
    input_action: Option<PendingInputAction>,
}

impl PendingWorkUi {
    pub(in crate::tui) fn is_empty(&self) -> bool {
        self.queue.messages.is_empty()
    }

    /// How many the panel lists.
    pub(in crate::tui) fn len(&self) -> usize {
        self.queue.messages.len()
    }

    /// How many of them, the first ones, were sent for the turn under way to
    /// read. A held one waits for the person, as the others do.
    pub(in crate::tui) fn steers(&self) -> usize {
        if self.queue.held {
            return 0;
        }
        let messages = self.queue.messages.iter();
        messages.take_while(|message| message.steer).count()
    }

    pub(in crate::tui) fn queue(&self) -> &SessionQueue {
        &self.queue
    }

    pub(in crate::tui) fn set_queue(&mut self, queue: SessionQueue) {
        self.queue = queue;
        let messages = &self.queue.messages;
        self.delivered
            .retain(|turn| messages.iter().any(|message| message.turn == *turn));
    }

    /// The model took the message that waits as `turn`.
    pub(in crate::tui) fn deliver(&mut self, turn: TurnId) {
        self.delivered.push(turn);
    }

    pub(in crate::tui) fn is_delivered(&self, message: &QueuedMessage) -> bool {
        self.delivered.contains(&message.turn)
    }

    /// The conversation shows the message that waited as `turn`. The queue
    /// without it follows.
    pub(in crate::tui) fn read(&mut self, turn: &TurnId) {
        self.queue.messages.retain(|message| message.turn != *turn);
        self.delivered.retain(|delivered| delivered != turn);
    }

    /// Whether the daemon starts the next message by itself.
    pub(in crate::tui) fn queue_runs_on(&self) -> bool {
        !self.queue.held && !self.queue.messages.is_empty()
    }

    /// The daemon that ran the queue is gone, so it waits for the person. One
    /// that `stopped` in order saved what the model took; a killed one may
    /// not have.
    pub(in crate::tui) fn hold_queue(&mut self, stopped: bool) {
        let delivered = std::mem::take(&mut self.delivered);
        if stopped {
            let messages = &mut self.queue.messages;
            messages.retain(|message| !delivered.contains(&message.turn));
        }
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
}
