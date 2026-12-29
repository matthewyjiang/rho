//! The messages that wait in the followed session: for the turn under way to
//! read, or for a turn of their own.
//!
//! The daemon keeps and runs them ([`rho_protocol::SessionQueue`]), with this
//! TUI or without it, and tells every client the whole list at each change.
//! So nothing of it is kept here but that list, to show it
//! (`pending_input`). A message leaves the message box as it is sent, and
//! comes back there when the daemon did not take it, or once it is taken back
//! out of the queue (`take_back`).

use rho_protocol::{SessionCapability, SessionQueue, TurnId};

use super::{
    daemon_prompt::prompt_content, drafts, during_turn::Delivery, notifications::Notification,
    program_status::ProgramStatus, App, ChatMedia, DefaultTerminal, PasteSegment, TurnPrompt,
};

/// Said of a daemon from before the queue: this rho is newer, so restarting
/// brings one that has it.
pub(super) const RESTART_TO_QUEUE: &str = "Restart Rho to queue messages";

/// Said of a daemon that only runs messages after the turn.
pub(super) const RESTART_TO_STEER: &str = "This runs after the turn. Restart Rho to steer";

impl App {
    /// Shows `queue`, what waits in the session now.
    pub(super) fn show_queue(&mut self, mut queue: SessionQueue) {
        // One sent to go on after a stop comes before what the stopped turn
        // left, which the next turn reads all the same.
        if !queue.held && self.takes_steers() {
            queue.messages.sort_by_key(|message| !message.steer);
        }
        let selected = self.pending_selection();
        let ran_on = self.pending.queue_runs_on();
        // The turn before said nothing, as the next was to follow.
        if let Some(problem) = &queue.problem {
            if ran_on && !self.daemon_turn_runs() {
                self.settled_program_status = ProgramStatus::Error {
                    message: problem.clone(),
                };
                self.notifier.turn_ended(Some(Notification::TurnFailed));
            }
        }
        // An attach may be the first to hear of it since it was asked.
        self.drafts.ask_for_taken = true;
        self.pending.set_queue(queue);
        self.restore_pending_selection(selected);
        self.pending_input_changed();
    }

    /// The turn read the message that waits as `turn`.
    pub(super) fn show_read(&mut self, turn: &TurnId) {
        let selected = self.pending_selection();
        self.pending.read(turn);
        self.restore_pending_selection(selected);
        self.pending_input_changed();
    }

    /// Whether the session's agent reads messages mid-turn.
    fn takes_steers(&self) -> bool {
        let steer = SessionCapability::Steer;
        self.session_engine.unavailable(steer).is_none()
    }

    /// How many messages of the queue, the first ones, the turn under way is
    /// to read. An agent that can't leaves them for after it, whoever sent
    /// them.
    pub(super) fn steers(&self) -> usize {
        if self.takes_steers() {
            self.pending.steers()
        } else {
            0
        }
    }

    /// Sends `prompt`, which leaves the message box, for the queue; it goes
    /// back there when the daemon did not take it. A `/compact`, or an agent
    /// that takes no message mid-turn, leaves it for after the turn.
    pub(super) async fn queue_prompt(
        &mut self,
        prompt: TurnPrompt,
        media: Vec<ChatMedia>,
        pastes: Vec<PasteSegment>,
        delivery: Delivery,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        self.clear_submitted_input();
        // What the person wants next is this, not what waits.
        let daemon = &mut self.info.session.daemon;
        daemon.forget_stop();
        if !daemon.keeps_messages() {
            self.show_draft(drafts::unsent(&prompt.display, &pastes, &media));
            self.notify_status(RESTART_TO_QUEUE);
            return Ok(());
        }
        let turn_reads = self.daemon_compact_turn.is_none() && self.takes_steers();
        let delivery = match delivery {
            Delivery::Steer if turn_reads => Delivery::Steer,
            Delivery::Steer | Delivery::AfterTurn => Delivery::AfterTurn,
        };
        if delivery == Delivery::Steer && !self.info.session.daemon.keeps_steers() {
            self.notify_status(RESTART_TO_STEER);
        }
        let content = prompt_content(&prompt, &media);
        let sent = self
            .info
            .session
            .daemon
            .queue_message(content, delivery)
            .await;
        // Those of a failed one say why it failed.
        let shown = self.show_taken_daemon_views(terminal).await;
        if let Err(failed) = sent {
            self.prompt_not_sent(failed, prompt, media, pastes);
        }
        shown
    }
}

#[cfg(test)]
#[path = "message_queue_tests.rs"]
mod tests;
