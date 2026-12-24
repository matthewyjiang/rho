//! The messages that wait for a turn of their own in the followed session.
//!
//! The daemon keeps and runs them ([`rho_protocol::SessionQueue`]), with this
//! TUI or without it, and tells every client the whole list at each change.
//! So nothing of it is kept here but that list, to show it
//! (`pending_input`). A message leaves the message box as it is sent, and
//! comes back there when the daemon did not take it.

use rho_protocol::{ContentBlock, QueueRemoval, SessionQueue, TurnId};
use rho_providers::model::ImageContent;

use super::{
    chat_media::ChatTextDocument, daemon_failure::DaemonFailure, daemon_prompt::prompt_content,
    drafts, notifications::Notification, program_status::ProgramStatus, App, ChatMedia,
    DefaultTerminal, Entry, QueuedPrompt, TurnPrompt,
};
use crate::drafts::Draft;

/// Said of a daemon from before the queue: this rho is newer, so restarting
/// brings one that has it.
pub(super) const RESTART_TO_QUEUE: &str = "Restart Rho to queue messages";

const ALREADY_STARTED: &str = "that message already started";
const NOT_QUEUED: &str = "that message is no longer queued";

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
        self.reset_input_history_navigation();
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
            if let Err(error) = sent {
                prompts
                    .by_ref()
                    .rev()
                    .for_each(|prompt| self.give_back_prompt(prompt));
                self.prompt_not_sent(&error, turn, prompt.media, prompt.paste_segments);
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

    /// Moves the message that waits as `turn` into the message box, above
    /// what it holds.
    pub(super) async fn edit_queued(&mut self, turn: &TurnId) {
        let draft = match self.info.session.daemon.read_queued(turn).await {
            Ok(content) => draft_of(content),
            Err(error) => {
                self.queue_request_failed("read", &error);
                return;
            }
        };
        let Some(draft) = draft else {
            self.notify_status("that message has an attachment this terminal can't edit");
            return;
        };
        match self.info.session.daemon.remove_queued(turn).await {
            Ok(QueueRemoval::Removed) => self.show_draft(draft),
            Ok(QueueRemoval::Started) => self.notify_status(ALREADY_STARTED),
            Ok(QueueRemoval::NotFound) => self.notify_status(NOT_QUEUED),
            // It may have left the queue, so its text must not be only there.
            Ok(_) => self.show_unconfirmed(draft),
            Err(error) if was_unanswered(&error) => self.show_unconfirmed(draft),
            Err(error) => self.queue_request_failed("take back", &error),
        }
    }

    /// Takes the message that waits as `turn` out of the queue.
    pub(super) async fn remove_queued(&mut self, turn: &TurnId) {
        match self.info.session.daemon.remove_queued(turn).await {
            // The list without it says so.
            Ok(QueueRemoval::Removed) => {}
            Ok(QueueRemoval::Started) => self.notify_status(ALREADY_STARTED),
            Ok(QueueRemoval::NotFound) => self.notify_status(NOT_QUEUED),
            Ok(_) => self.notify_status("this rho does not know the daemon's answer"),
            Err(error) => self.queue_request_failed("remove", &error),
        }
    }

    fn show_unconfirmed(&mut self, draft: Draft) {
        self.show_draft(draft);
        self.insert_entry(&Entry::Error(
            "could not confirm that the message left the queue: check the list before you send it \
             again"
                .into(),
        ));
    }

    fn queue_request_failed(&mut self, verb: &str, error: &anyhow::Error) {
        self.notify_status(format!("could not {verb} the message: {error:#}"));
    }
}

fn was_unanswered(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<DaemonFailure>()
        .is_some_and(DaemonFailure::was_unanswered)
}

/// A message's `content` as the message box holds it: its texts, and images
/// and documents as attachments. `None` when it has a block the box has no
/// place for, as another client may send.
fn draft_of(content: Vec<ContentBlock>) -> Option<Draft> {
    let mut texts = Vec::new();
    let mut media = Vec::new();
    for block in content {
        match block {
            ContentBlock::Text { text } => match ChatTextDocument::of_model_text(&text) {
                Some(document) => media.push(ChatMedia::TextDocument(document)),
                None => texts.push(text),
            },
            ContentBlock::Image { mime_type, data } => {
                media.push(ChatMedia::Image(ImageContent { mime_type, data }));
            }
            _ => return None,
        }
    }
    Some(drafts::unsent(&texts.join("\n\n"), &[], &media))
}

#[cfg(test)]
#[path = "message_queue_tests.rs"]
mod tests;
