//! The messages that wait for a turn of their own in the followed session.
//!
//! The daemon keeps and runs them ([`rho_protocol::SessionQueue`]), with this
//! TUI or without it, and tells every client the whole list at each change.
//! So nothing of it is kept here but that list, to show it
//! (`pending_input`). A message leaves the message box as it is sent, and
//! comes back there when the daemon did not take it, or once it is taken back
//! out of the queue (`take_back`).

use rho_protocol::SessionQueue;

use super::{
    daemon_prompt::prompt_content, drafts, notifications::Notification,
    program_status::ProgramStatus, App, DefaultTerminal, QueuedPrompt, TurnPrompt,
};

/// Said of a daemon from before the queue: this rho is newer, so restarting
/// brings one that has it.
pub(super) const RESTART_TO_QUEUE: &str = "Restart Rho to queue messages";

impl App {
    /// Shows `queue`, what waits in the session now.
    pub(super) fn show_queue(&mut self, queue: SessionQueue) {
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

    /// Sends `prompt`, which leaves the message box, for the queue.
    pub(super) async fn queue_prompt(
        &mut self,
        prompt: QueuedPrompt,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        self.clear_submitted_input();
        self.send_messages(vec![prompt], terminal).await
    }

    /// Sends `prompts` for the queue. One the daemon did not take, and those
    /// after it, go back in the message box: all of them when it has no queue.
    pub(super) async fn send_messages(
        &mut self,
        prompts: Vec<QueuedPrompt>,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        // What the person wants next is this, not what waits.
        self.info.session.daemon.forget_stop();
        let mut prompts = prompts.into_iter();
        if !self.info.session.daemon.keeps_messages() {
            prompts
                .rev()
                .for_each(|prompt| self.give_back_prompt(prompt));
            self.notify_status(RESTART_TO_QUEUE);
            return Ok(());
        }
        while let Some(prompt) = prompts.next() {
            let turn = TurnPrompt::standard(prompt.prompt, prompt.display_prompt);
            let content = prompt_content(&turn, &prompt.media);
            let sent = self.info.session.daemon.queue_message(content).await;
            // Those of a failed one say why it failed.
            let shown = self.show_taken_daemon_views(terminal).await;
            if let Err(failed) = sent {
                prompts
                    .by_ref()
                    .rev()
                    .for_each(|prompt| self.give_back_prompt(prompt));
                self.prompt_not_sent(failed, turn, prompt.media, prompt.paste_segments);
            }
            shown?;
        }
        Ok(())
    }

    /// Puts `prompt` in the message box, above what it holds.
    pub(super) fn give_back_prompt(&mut self, prompt: QueuedPrompt) {
        self.show_draft(drafts::unsent(
            &prompt.display_prompt,
            &prompt.paste_segments,
            &prompt.media,
        ));
    }
}

#[cfg(test)]
#[path = "message_queue_tests.rs"]
mod tests;
