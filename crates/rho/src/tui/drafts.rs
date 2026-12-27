//! What the person typed and did not send, kept for each session: the
//! message box's text, cursor, pastes and attachments, and above it the
//! messages that never left this TUI: a first one held for MCP servers, and
//! what the running turn has not read once the session is left
//! ([`App::take_back_unread`]). Those that wait in the session's queue are the
//! daemon's (`message_queue`).
//!
//! The draft is saved after each frame that shows a change, so a crash loses
//! at most the last key, unless two rhos show the same draft: the file has
//! what the last of them typed. It comes back when the TUI follows the session
//! again, also after a restart. While a session is not saved yet, its draft is
//! its folder's, for the next new session there if it never is. It moves to
//! the session once that is saved, or left while its turn runs. What a session
//! is left with waits apart ([`App::leave_draft`]), so another rho that still
//! shows the session does not write over it.
//! Only the message box is saved, never a field another prompt opened, such
//! as a password's. A `--no-save` TUI keeps drafts in memory alone.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{mpsc::Receiver, Arc},
};

use super::{
    chat_media::ChatTextDocument, idle_input::HeldTurn, inline_shell::InlineShellMode, App,
    ChatMedia, ComposerAttachment, DefaultTerminal, Entry, InputDraft, InputSubmissionMode,
    PasteSegment, QueuedPrompt,
};
use crate::drafts::{
    DaemonCopies, Draft, DraftAttachment, DraftMessage, DraftOwner, DraftPaste, DraftShell,
    InputChanges, InputPlace, SurfaceInput,
};
use crate::presentation::label::plural;

mod writer;

use writer::DraftWriter;

/// The draft on screen, and where it is saved.
pub(super) struct Drafts {
    writer: DraftWriter,
    /// Whose draft the message box shows; `None` until one was looked up,
    /// so nothing overwrites it before.
    owner: Option<DraftOwner>,
    /// The message box as last saved.
    message: Draft,
    /// The draft as last saved: what is unsent, then `message`.
    saved: Draft,
    /// What the message box held, while the launch's prompt is in it.
    pub(super) aside: Option<Draft>,
    /// The message box's [`DraftMessage::copies`].
    pub(super) copies: DaemonCopies,
    /// Whether the daemon is to be asked again for the taken ones, once
    /// connected.
    pub(super) ask_for_taken: bool,
    /// Whether drafts have a file.
    saves: bool,
    errors: Receiver<String>,
}

impl Drafts {
    /// Keeps drafts in the file `path`, or in memory alone without one.
    pub(super) fn new(path: Option<PathBuf>) -> Self {
        let saves = path.is_some();
        let (writer, errors) = DraftWriter::spawn(path);
        Self {
            writer,
            owner: None,
            message: Draft::default(),
            saved: Draft::default(),
            aside: None,
            copies: DaemonCopies::default(),
            ask_for_taken: false,
            saves,
            errors,
        }
    }

    /// Saves what changed of what is entered on `owner`'s surfaces.
    pub(super) fn enter(&self, owner: DraftOwner, changes: InputChanges) {
        self.writer.enter(owner, changes);
    }

    /// What was entered on `owner`'s surfaces and not sent.
    pub(super) fn entered(&self, owner: DraftOwner) -> BTreeMap<InputPlace, SurfaceInput> {
        self.writer.entered(owner)
    }
}

/// Says how many messages that were not sent became drafts; `None` for none.
pub(super) fn kept_as_draft(unsent: usize) -> Option<String> {
    (unsent > 0).then(|| format!("{} kept as draft", plural(unsent, "unsent message")))
}

/// `held`, then `steers`, then `message`, as one draft. It shares `known`'s
/// attachments when they are the same ones.
fn with_unsent<'a>(
    held: impl IntoIterator<Item = &'a HeldTurn>,
    steers: impl IntoIterator<Item = &'a QueuedPrompt>,
    message: &Draft,
    known: &Draft,
) -> Draft {
    let mut parts = Vec::new();
    let mut media = Vec::new();
    for held in held {
        parts.push(typed(&held.turn.display, &held.paste_segments));
        media.extend(&held.media);
    }
    for prompt in steers {
        parts.push(typed(&prompt.display_prompt, &prompt.paste_segments));
        media.extend(&prompt.media);
    }
    if parts.is_empty() {
        return message.clone();
    }
    parts.push(message.message.clone());
    let attachments = if media.is_empty() {
        Arc::clone(&message.attachments)
    } else if known
        .attachments
        .split_at_checked(media.len())
        .is_some_and(|(unsent, rest)| {
            rest == message.attachments.as_slice()
                && unsent
                    .iter()
                    .zip(&media)
                    .all(|(known, media)| known.is(media))
        })
    {
        Arc::clone(&known.attachments)
    } else {
        let unsent = media.into_iter().map(DraftAttachment::from);
        Arc::new(unsent.chain(message.attachments.iter().cloned()).collect())
    };
    Draft {
        message: joined(parts),
        attachments,
    }
}

/// `above`, then `below`, as one draft.
fn stacked(above: Draft, below: Draft) -> Draft {
    if below.is_empty() {
        return above;
    }
    let attachments = if below.attachments.is_empty() {
        above.attachments
    } else {
        let all = above.attachments.iter().chain(below.attachments.iter());
        Arc::new(all.cloned().collect())
    };
    Draft {
        attachments,
        message: joined(vec![above.message, below.message]),
    }
}

/// `message` with its `!` as text: shell mode covers a whole message box, so
/// a command beside messages cannot keep it.
fn as_text(mut message: DraftMessage) -> DraftMessage {
    if let Some(shell) = message.shell.take() {
        let prefix = InlineShellMode::from(shell).history_prefix();
        message.text.insert_str(0, prefix);
        message.cursor += prefix.chars().count();
        for paste in &mut message.pastes {
            paste.start += prefix.chars().count();
        }
    }
    message
}

/// A prompt that was not sent, as a draft.
pub(super) fn unsent(text: &str, pastes: &[PasteSegment], media: &[ChatMedia]) -> Draft {
    Draft {
        message: typed(text, pastes),
        attachments: Arc::new(media.iter().map(DraftAttachment::from).collect()),
    }
}

fn typed(text: &str, pastes: &[PasteSegment]) -> DraftMessage {
    DraftMessage {
        text: text.to_owned(),
        cursor: text.chars().count(),
        pastes: pastes.iter().map(DraftPaste::from).collect(),
        shell: None,
        copies: DaemonCopies::default(),
    }
}

/// `parts` as text, with a blank line between them; the cursor is the last
/// one's.
fn joined(parts: Vec<DraftMessage>) -> DraftMessage {
    let mut whole = DraftMessage::default();
    for part in parts.into_iter().map(as_text) {
        if !whole.text.is_empty() && !part.text.is_empty() {
            whole.text.push_str("\n\n");
        }
        let start = whole.text.chars().count();
        whole.cursor = start + part.cursor;
        whole
            .pastes
            .extend(part.pastes.into_iter().map(|paste| DraftPaste {
                start: start + paste.start,
                ..paste
            }));
        whole.text.push_str(&part.text);
        whole.copies.extend(part.copies);
    }
    whole
}

impl App {
    /// Whose draft the message box holds now.
    pub(super) fn draft_owner(&self) -> DraftOwner {
        match self.info.session.daemon.saved_id() {
            Some(id) => DraftOwner::session(id),
            None => DraftOwner::folder(self.info.session.daemon.workspace()),
        }
    }

    /// What the message box holds. While history is recalled over
    /// typed text, that text: history still has the rest.
    pub(super) fn message_box(&self) -> Draft {
        let input = &self.input_ui;
        let message = match input
            .history_draft()
            .filter(|draft| !draft.input.is_empty())
        {
            Some(draft) => DraftMessage {
                shell: draft.shell_mode.map(DraftShell::from),
                ..typed(&draft.input, &draft.paste_segments)
            },
            None => DraftMessage {
                cursor: input.cursor(),
                shell: input.shell_mode().map(DraftShell::from),
                copies: self.drafts.copies.clone(),
                ..typed(input.text(), input.paste_segments())
            },
        };
        let slots = input.attachment_slots();
        let ready = || {
            slots.iter().filter_map(|slot| match &slot.attachment {
                ComposerAttachment::Ready(media) => Some(media),
                ComposerAttachment::Pending { .. } => None,
            })
        };
        let saved = &self.drafts.message.attachments;
        let attachments = if input.has_pending_attachments() {
            // One still loads, as one a restored draft brought back: the last
            // list stands, with what became ready since.
            let mut new = ready()
                .filter(|media| !saved.iter().any(|saved| saved.is(media)))
                .peekable();
            if new.peek().is_none() {
                Arc::clone(saved)
            } else {
                let new = new.map(DraftAttachment::from);
                Arc::new(saved.iter().cloned().chain(new).collect())
            }
        } else if ready().count() == saved.len()
            && ready()
                .zip(saved.iter())
                .all(|(media, saved)| saved.is(media))
        {
            // The same images as last time, whose copy is the costly part.
            Arc::clone(saved)
        } else {
            Arc::new(ready().map(DraftAttachment::from).collect())
        };
        Draft {
            message,
            attachments,
        }
    }

    /// Puts unsent text that has to show in the message box, before a frame:
    /// what was set aside for the launch's prompt, once that left the box
    /// and does not wait there for a login, say; the folder's draft, once
    /// the followed session was deleted; and what a closed list of sessions
    /// left.
    pub(super) fn settle_draft(&mut self) {
        self.join_folder_draft();
        let unsent = self.keep_leftovers();
        if let Some(kept) = kept_as_draft(unsent) {
            self.set_status(kept);
        }
        if self.drafts.aside.is_some() && self.input_ui.text().is_empty() {
            let aside = self.drafts.aside.take().unwrap_or_default();
            self.show_draft(aside);
        }
    }

    /// Once another client deleted the followed session, makes what is typed
    /// part of the folder's own draft, which nothing shows yet.
    pub(super) fn join_folder_draft(&mut self) {
        if self.info.session.daemon.saved_id().is_some() {
            return;
        }
        let owner = self.draft_owner();
        if let Some(deleted) = self.drafts.owner.take_if(|current| *current != owner) {
            // A frame may have saved it again after the daemon deleted it.
            self.drafts.writer.save(deleted.clone(), Draft::default());
            self.forget_surface_input(deleted);
            // Their queue went with the session.
            self.drafts.copies = DaemonCopies::default();
            self.restore_draft();
        }
    }

    /// Saves the draft on screen when it changed since the last frame, and
    /// says when drafts could not be saved.
    pub(super) fn keep_draft(&mut self) {
        if let Ok(error) = self.drafts.errors.try_recv() {
            self.insert_entry(&Entry::Error(error));
        }
        self.keep_surface_input();
        let Some(current) = &self.drafts.owner else {
            return;
        };
        let owner = self.draft_owner();
        // The new session was saved.
        let moved = *current != owner;
        self.message_box_has_copies();
        let shown = self.message_box();
        let message = match &self.drafts.aside {
            Some(aside) => stacked(aside.clone(), shown.clone()),
            None => shown.clone(),
        };
        let draft = with_unsent(
            &self.held_turns,
            self.pending.unsent(),
            &message,
            &self.drafts.saved,
        );
        self.drafts.message = shown;
        if moved || draft != self.drafts.saved {
            self.drafts.saved = draft;
            self.save_draft_as(owner);
        }
    }

    /// Whether the daemon may have the message box's message too. Not once the
    /// person cleared it: what still waits then stays in the queue.
    pub(super) fn message_box_has_copies(&mut self) -> bool {
        if self.drafts.copies.is_empty() {
            return false;
        }
        if self.message_box().is_empty() {
            // An undo would bring the text back as if nothing waited.
            self.input_ui.clear_text();
            self.drafts.copies = DaemonCopies::default();
        }
        !self.drafts.copies.is_empty()
    }

    /// Saves the draft on screen and waits until its file has it. Returns
    /// whether it does, or needs not: a `--no-save` TUI has none.
    pub(super) fn save_draft_now(&mut self) -> bool {
        self.keep_draft();
        !self.drafts.saves || (self.drafts.owner.is_some() && self.drafts.writer.flush())
    }

    /// Leaves the draft's file as it is until the draft on screen changes
    /// again: another rho may have saved the same text there as its own.
    pub(super) fn leave_draft_file_alone(&mut self) {
        self.drafts.message = self.message_box();
        self.drafts.saved = self.drafts.message.clone();
    }

    /// Sets what the message box holds aside, for the launch's prompt.
    pub(super) fn set_message_box_aside(&mut self) {
        self.drafts.aside = Some(self.message_box());
        self.drafts.copies = DaemonCopies::default();
        self.clear_message_box();
    }

    /// Has the message box hold `draft` alone.
    pub(super) fn replace_message_box(&mut self, draft: Draft) {
        self.clear_message_box();
        self.drafts.copies = DaemonCopies::default();
        self.show_draft(draft);
    }

    /// Saves the draft as `owner`'s, and no longer as whose it was.
    pub(super) fn save_draft_as(&mut self, owner: DraftOwner) {
        let Drafts {
            writer,
            owner: current,
            saved,
            ..
        } = &mut self.drafts;
        if let Some(old) = current.replace(owner.clone()).filter(|old| *old != owner) {
            writer.save(old, Draft::default());
        }
        writer.save(owner, saved.clone());
    }

    /// Leaves the draft as saved last to the next message box that opens its
    /// owner; this one shows it no longer.
    pub(super) fn leave_draft(&mut self) {
        let Drafts {
            writer,
            owner,
            saved,
            ..
        } = &mut self.drafts;
        if let Some(owner) = owner.take().filter(|_| !saved.is_empty()) {
            writer.leave(owner, std::mem::take(saved));
        }
    }

    /// Puts the followed session's draft in the message box, ahead of what
    /// it holds, and keeps it from here on.
    pub(super) fn restore_draft(&mut self) {
        let owner = self.draft_owner();
        let draft = self.drafts.writer.take(&owner).unwrap_or_default();
        self.drafts.owner = Some(owner);
        self.drafts.saved = draft.clone();
        self.show_draft(draft);
    }

    /// Keeps `text`, typed outside the message box, as `owner`'s draft, or
    /// without one in the message box. Returns whether it became a draft.
    pub(super) fn keep_unsent(&mut self, owner: Option<DraftOwner>, text: &str) -> bool {
        let draft = unsent(text, &[], &[]);
        if let Some(owner) = owner {
            self.drafts.writer.add(owner, draft);
            return true;
        }
        match self.drafts.aside.take() {
            // The launch's prompt is in the box, and must not send this too.
            Some(aside) => self.drafts.aside = Some(stacked(aside, draft)),
            None => self.show_draft(draft),
        }
        false
    }

    /// The messages that still wait to be sent, which are part of the draft.
    pub(super) fn unsent_messages(&self) -> usize {
        self.held_turns.len() + self.pending.unsent().count()
    }

    /// Saves the draft as the TUI quits. Returns what became drafts, as
    /// [`kept_as_draft`] says it; `None` when they could not be saved.
    pub(super) async fn finish_drafts(&mut self, terminal: &mut DefaultTerminal) -> Option<String> {
        self.flush_pending_paste_burst();
        if let Err(error) = self.take_back_unread(terminal).await {
            tracing::warn!(%error, "could not take back the messages the turn has not read");
        }
        // Quitting cannot wait on: what no turn said it applied is unsent, as
        // it is once a turn ended.
        self.pending.take_back_accepted_steering();
        // An open list of sessions leaves its text too.
        if self.sessions_view_open() {
            drop(self.input_ui.take_composer());
        }
        self.sessions_leftovers.settle().await;
        self.join_folder_draft();
        let unsent = self.keep_leftovers();
        self.keep_draft();
        self.leave_draft();
        let unsent = unsent + self.unsent_messages();
        let saved = self.drafts.writer.flush();
        kept_as_draft(unsent).filter(|_| saved)
    }

    /// Puts `draft` in the message box, ahead of what it holds.
    pub(super) fn show_draft(&mut self, draft: Draft) {
        if draft.is_empty() {
            return;
        }
        let attachments = Arc::clone(&draft.attachments);
        let whole = stacked(draft, self.message_box());
        self.drafts.message = whole.clone();
        let message = whole.message;
        self.drafts.ask_for_taken |= !message.copies.taken.is_empty();
        self.drafts.copies = message.copies;
        self.input_ui.apply_input_draft(InputDraft {
            input: message.text,
            paste_segments: message.pastes.into_iter().map(PasteSegment::from).collect(),
            submission_mode: InputSubmissionMode::ParseCommands,
            shell_mode: message.shell.map(InlineShellMode::from),
        });
        self.input_ui.set_cursor(message.cursor);
        for attachment in attachments.iter() {
            match ChatMedia::from(attachment) {
                ChatMedia::Image(image) => self.attach_ready_image(image),
                document @ ChatMedia::TextDocument(_) => {
                    self.input_ui.push_ready_attachment(document, None);
                }
            }
        }
        self.reset_input_history_navigation();
        self.input_changed();
        // It was typed before: a palette must not take the next Enter.
        self.input_ui.set_command_palette_dismissed(true);
        self.input_ui.set_file_palette_dismissed(true);
    }
}

impl DraftAttachment {
    /// Whether this is `media`, saved.
    fn is(&self, media: &ChatMedia) -> bool {
        match (self, media) {
            (Self::Image(saved), ChatMedia::Image(image)) => saved == image,
            (Self::Document { name, body, .. }, ChatMedia::TextDocument(document)) => {
                *name == document.name && *body == document.body
            }
            (Self::Image(_), ChatMedia::TextDocument(_))
            | (Self::Document { .. }, ChatMedia::Image(_)) => false,
        }
    }
}

impl From<&ChatMedia> for DraftAttachment {
    fn from(media: &ChatMedia) -> Self {
        match media {
            ChatMedia::Image(image) => Self::Image(image.clone()),
            ChatMedia::TextDocument(document) => {
                let ChatTextDocument {
                    name,
                    mime,
                    body,
                    truncated,
                    warnings,
                } = document.clone();
                Self::Document {
                    name,
                    mime,
                    body,
                    truncated,
                    warnings,
                }
            }
        }
    }
}

impl From<&DraftAttachment> for ChatMedia {
    fn from(attachment: &DraftAttachment) -> Self {
        match attachment.clone() {
            DraftAttachment::Image(image) => Self::Image(image),
            DraftAttachment::Document {
                name,
                mime,
                body,
                truncated,
                warnings,
            } => Self::TextDocument(ChatTextDocument {
                name,
                mime,
                body,
                truncated,
                warnings,
            }),
        }
    }
}

impl From<&PasteSegment> for DraftPaste {
    fn from(segment: &PasteSegment) -> Self {
        Self {
            start: segment.start,
            marker_len: segment.marker_len,
            content: segment.content.clone(),
        }
    }
}

impl From<DraftPaste> for PasteSegment {
    fn from(paste: DraftPaste) -> Self {
        Self {
            start: paste.start,
            marker_len: paste.marker_len,
            content: paste.content,
        }
    }
}

impl From<InlineShellMode> for DraftShell {
    fn from(mode: InlineShellMode) -> Self {
        match mode {
            InlineShellMode::IncludeInContext => Self::InContext,
            InlineShellMode::ExcludeFromContext => Self::OutOfContext,
        }
    }
}

impl From<DraftShell> for InlineShellMode {
    fn from(shell: DraftShell) -> Self {
        match shell {
            DraftShell::InContext => Self::IncludeInContext,
            DraftShell::OutOfContext => Self::ExcludeFromContext,
        }
    }
}

#[cfg(test)]
#[path = "drafts_tests.rs"]
mod tests;
