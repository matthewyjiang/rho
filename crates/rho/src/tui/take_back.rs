//! Taking a message out of the session's queue and into the message box: the
//! one the person picks, and, once they stopped a turn, those it did not read,
//! else the first.
//!
//! No crash on either side may lose the text or run it twice. So it goes into
//! the message box and its saved draft first, with the turn that names it in
//! the queue ([`DaemonCopies::taken`]), and only then out of the queue. Without
//! an answer to that it stays in both, and the turn in the draft, until the
//! daemon is asked again: once the session is attached again, or before the
//! text is sent.
//!
//! [`DaemonCopies::taken`]: rho_sessions::drafts::DaemonCopies::taken

use rho_protocol::{ContentBlock, QueueRemoval, QueuedMessage, TurnId};
use rho_providers::model::ImageContent;

use super::{
    chat_media::ChatTextDocument, daemon_failure::DaemonFailure, drafts, App, ChatMedia,
    ComposerMode, DefaultTerminal,
};
use rho_sessions::drafts::Draft;

/// The answer to it never came, and its turn had begun by then.
const ALREADY_SENT: &str = "that message was already sent; send it again to repeat it";

/// Why a message is not known to have left the queue for the message box.
enum NotTaken {
    /// It could not be saved here first, so the daemon was not asked.
    NotSaved,
    Started,
    NotQueued,
    /// The daemon has it still, and says why.
    Refused(anyhow::Error),
    /// The daemon may have it still.
    Unanswered,
}

impl NotTaken {
    fn notice(&self) -> String {
        match self {
            Self::NotSaved => "could not save the message here, so it stays in the queue".into(),
            Self::Started => "that message already started".into(),
            Self::NotQueued => "that message is no longer in the queue".into(),
            Self::Refused(error) => {
                format!("could not take the message out of the queue: {error:#}")
            }
            Self::Unanswered => {
                "could not take the message out of the queue: the rho daemon did not answer".into()
            }
        }
    }
}

impl App {
    /// Moves the message that waits as `turn` into the message box, above
    /// what it holds.
    pub(super) async fn edit_queued(&mut self, turn: &TurnId) {
        if self.input_ui.has_pending_attachments() {
            self.notify_status("wait for the attachment to load first");
            return;
        }
        let draft = match self.info.session.daemon.read_queued(turn).await {
            Ok(content) => draft_of(content),
            Err(error) => {
                self.notify_status(format!("could not read the message: {error:#}"));
                return;
            }
        };
        let Some(draft) = draft else {
            self.notify_status("that message has an attachment this terminal can't edit");
            return;
        };
        if let Err(why) = self.take_back(turn, draft).await {
            self.notify_status(why.notice());
        }
    }

    /// Takes the message that waits as `turn` out of the queue.
    pub(super) async fn remove_queued(&mut self, turn: &TurnId) {
        // The list without it says that it is gone.
        if let Err(why) = self.ask_removal(turn).await {
            self.notify_status(why.notice());
        }
    }

    /// Once this terminal stopped the turn, moves what the person sent for it
    /// and it did not read into the message box, above what that holds. With
    /// none of those, the first message that waits goes there, if the box is
    /// empty and the person wrote it. One that stays in the list, or that
    /// another client took, says enough there.
    pub(super) async fn take_back_after_stop(&mut self) {
        let queue = self.pending.queue();
        let has_room = matches!(self.input_ui.composer(), ComposerMode::Input)
            && !self.input_ui.has_pending_attachments();
        if !queue.held || !has_room {
            return;
        }
        let written = |message: &&QueuedMessage| message.from.is_none();
        let steers = queue.messages.iter().filter(|message| message.steer);
        let mut turns: Vec<_> = steers
            .filter(written)
            .map(|message| message.turn.clone())
            .collect();
        if turns.is_empty() && self.message_box_is_free() {
            let first = queue.messages.first().filter(written);
            turns.extend(first.map(|message| message.turn.clone()));
        }
        // Each goes above those taken back before it.
        for turn in turns.iter().rev() {
            let Ok(content) = self.info.session.daemon.read_queued(turn).await else {
                continue;
            };
            if let Some(draft) = draft_of(content) {
                let taken = self.take_back(turn, draft).await;
                if let Err(why @ (NotTaken::NotSaved | NotTaken::Started)) = taken {
                    self.notify_status(why.notice());
                }
            }
        }
    }

    fn message_box_is_free(&self) -> bool {
        !self.input_ui.has_pending_draft()
            && self.held_turns.is_empty()
            && self.drafts.aside.is_none()
    }

    /// Puts `draft`, the message that waits as `turn`, in the message box, and
    /// takes it out of the queue; the daemon may still have it when it does not
    /// answer. No key is read meanwhile, so what comes back out of the message
    /// box is what went in.
    async fn take_back(&mut self, turn: &TurnId, mut draft: Draft) -> Result<(), NotTaken> {
        let before = self.message_box();
        let was_empty = before.is_empty();
        draft.message.copies.taken = vec![turn.clone()];
        self.show_draft(draft);
        if !self.save_draft_now() {
            self.replace_message_box(before);
            return Err(NotTaken::NotSaved);
        }
        let why = match self.ask_removal(turn).await {
            Ok(()) => {
                self.forget_taken(turn);
                return Ok(());
            }
            Err(NotTaken::Unanswered) => return Ok(()),
            Err(why) => why,
        };
        self.replace_message_box(before);
        // What the box still holds is for this TUI to save.
        if was_empty && matches!(why, NotTaken::NotQueued) {
            self.leave_draft_file_alone();
        }
        Err(why)
    }

    /// Asks again for the messages in the message box that the daemon never
    /// said left the queue, once there is a daemon to ask. Returns whether it
    /// did.
    pub(super) async fn poll_taken(&mut self) -> bool {
        if self.drafts.copies.taken.is_empty()
            || !self.drafts.ask_for_taken
            || !self.info.session.daemon.connected()
        {
            return false;
        }
        if let Err(why @ NotTaken::Started) = self.finish_taking_back().await {
            self.notify_status(why.notice());
        }
        true
    }

    /// Asks for each message in the message box that may still wait in the
    /// queue, and fails unless they all left it just now. The text of one that
    /// was gone already stays: nothing else may have it.
    async fn finish_taking_back(&mut self) -> Result<(), NotTaken> {
        self.drafts.ask_for_taken = false;
        let mut finished = Ok(());
        for turn in self.drafts.copies.taken.clone() {
            let asked = self.ask_removal(&turn).await;
            if matches!(asked, Ok(()) | Err(NotTaken::Started | NotTaken::NotQueued)) {
                self.forget_taken(&turn);
            }
            finished = finished.and(asked);
        }
        finished
    }

    fn forget_taken(&mut self, turn: &TurnId) {
        self.drafts.copies.taken.retain(|taken| taken != turn);
    }

    /// Whether what the message box holds may be sent: not while the queue may
    /// run it too. Connects and settles that first, and leaves the text there
    /// when the person has to decide.
    pub(super) async fn may_send_message_box(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<bool> {
        if self.drafts.copies.is_empty() {
            return Ok(true);
        }
        if !self
            .ensure_promptable_daemon_session("could not send the prompt", terminal)
            .await?
        {
            return Ok(false);
        }
        if !self.settle_unanswered().await {
            return Ok(false);
        }
        if let Err(why) = self.finish_taking_back().await {
            self.notify_status(why.notice());
            return Ok(false);
        }
        Ok(true)
    }

    /// Asks what became of each message in the message box whose answer never
    /// came. One that waits is to be taken out of the queue. Returns whether the text may go on its way.
    async fn settle_unanswered(&mut self) -> bool {
        while let Some(key) = self.drafts.copies.unanswered.first().cloned() {
            let sent = match self.info.session.daemon.prompt_sent(key).await {
                Ok(sent) => sent,
                // One from before 3.7.0 can't say.
                Err(error) if refused_for_good(&error) => None,
                Err(error) => {
                    self.notify_status(format!("could not send the message: {error:#}"));
                    return false;
                }
            };
            self.drafts.copies.unanswered.remove(0);
            if let Some(sent) = sent {
                if !sent.queued {
                    self.say_refused(ALREADY_SENT.to_owned());
                    return false;
                }
                self.drafts.copies.taken.push(sent.response.turn);
            }
        }
        true
    }

    async fn ask_removal(&self, turn: &TurnId) -> Result<(), NotTaken> {
        match self.info.session.daemon.remove_queued(turn).await {
            Ok(QueueRemoval::Removed) => Ok(()),
            Ok(QueueRemoval::Started) => Err(NotTaken::Started),
            // Nor does it wait under an outcome this rho does not know.
            Ok(_) => Err(NotTaken::NotQueued),
            Err(error) if refused_for_good(&error) => Err(NotTaken::Refused(error)),
            Err(_) => Err(NotTaken::Unanswered),
        }
    }
}

/// Whether the daemon refused with `error`, and has done nothing.
fn refused_for_good(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<DaemonFailure>()
        .is_some_and(DaemonFailure::refused_for_good)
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
#[path = "take_back_tests.rs"]
mod tests;
