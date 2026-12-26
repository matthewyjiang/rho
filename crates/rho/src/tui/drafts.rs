//! What the person typed and did not send, kept for each session: the
//! message box's text, cursor, pastes and attachments, and the messages
//! still queued ahead of it. A message the running turn has not read is one
//! of those once the session is left ([`App::take_back_unread`]).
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
    time::Duration,
};

use rho_protocol::UnsteerOutcome;
use tokio::time::{timeout_at, Instant};

use super::{
    chat_media::ChatTextDocument, idle_input::HeldTurn, inline_shell::InlineShellMode,
    terminal_session::TerminalSession, App, ChatMedia, ComposerAttachment, DefaultTerminal, Entry,
    InputDraft, InputSubmissionMode, PasteSegment, QueuedPrompt,
};
use crate::drafts::{
    Draft, DraftAttachment, DraftMessage, DraftOwner, DraftPaste, DraftShell, InputChanges,
    InputPlace, SurfaceInput,
};
use crate::presentation::label::plural;

mod writer;

use writer::DraftWriter;

/// How long leaving a session or quitting waits for the end of a turn that is
/// ending: far longer than one takes, and short enough to sit through.
const TURN_END_WAIT: Duration = Duration::from_secs(1);

/// The draft on screen, and where it is saved.
pub(super) struct Drafts {
    writer: DraftWriter,
    /// Whose draft the message box shows; `None` until one was looked up,
    /// so nothing overwrites it before.
    owner: Option<DraftOwner>,
    /// The message box as last saved.
    message: Draft,
    /// The draft as last saved: the queue, then `message`.
    saved: Draft,
    /// What the message box held, while the launch's prompt is in it.
    pub(super) aside: Option<Draft>,
    /// Refused prompts, oldest first, until the message box has them (see
    /// [`App::show_returned_prompts`]).
    pub(super) returning: Vec<Draft>,
    errors: Receiver<String>,
}

impl Drafts {
    /// Keeps drafts in the file `path`, or in memory alone without one.
    pub(super) fn new(path: Option<PathBuf>) -> Self {
        let (writer, errors) = DraftWriter::spawn(path);
        Self {
            writer,
            owner: None,
            message: Draft::default(),
            saved: Draft::default(),
            returning: Vec::new(),
            aside: None,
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

/// What became drafts: messages that were `queued`, and ones that were
/// `unsent` in the list of sessions. `None` when none did.
pub(super) fn kept_as_draft(queued: usize, unsent: usize) -> Option<String> {
    let queued = (queued > 0).then(|| plural(queued, "queued message"));
    let unsent = (unsent > 0).then(|| plural(unsent, "unsent message"));
    let kept = match (queued, unsent) {
        (Some(queued), Some(unsent)) => format!("{queued} and {unsent}"),
        (Some(one), None) | (None, Some(one)) => one,
        (None, None) => return None,
    };
    Some(format!("{kept} kept as draft"))
}

/// `held`, then `queued`, then `message`, as one draft. It shares `known`'s
/// attachments when they are the same ones.
fn with_queued<'a>(
    held: impl IntoIterator<Item = &'a HeldTurn>,
    queued: impl IntoIterator<Item = &'a QueuedPrompt>,
    message: &Draft,
    known: &Draft,
) -> Draft {
    let mut parts = Vec::new();
    let mut media = Vec::new();
    for held in held {
        parts.push(typed(&held.turn.display, &held.paste_segments));
        media.extend(&held.media);
    }
    for prompt in queued {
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
        .is_some_and(|(queued, rest)| {
            rest == message.attachments.as_slice()
                && queued
                    .iter()
                    .zip(&media)
                    .all(|(known, media)| known.is(media))
        })
    {
        Arc::clone(&known.attachments)
    } else {
        let queued = media.into_iter().map(DraftAttachment::from);
        Arc::new(queued.chain(message.attachments.iter().cloned()).collect())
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
        if let Some(kept) = kept_as_draft(/*queued*/ 0, unsent) {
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
        let shown = self.message_box();
        let message = match &self.drafts.aside {
            Some(aside) => stacked(aside.clone(), shown.clone()),
            None => shown.clone(),
        };
        let draft = with_queued(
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
    pub(super) fn queued_messages(&self) -> usize {
        self.held_turns.len() + self.pending.unsent().count()
    }

    /// Takes back the messages the running turn has not read, so they are
    /// unsent again; one the model took is sent. A turn that is just ending
    /// answers for neither, but its end does. Returns whether each is settled:
    /// not when the daemon refused to say, and that end takes longer than
    /// [`TURN_END_WAIT`].
    pub(super) async fn take_back_unread(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<bool> {
        let accepted = self.pending.accepted_steering().iter();
        let accepted: Vec<_> = accepted.map(|steer| steer.id.clone()).collect();
        let mut refused = false;
        // Each goes ahead of those taken back before it.
        for id in accepted.into_iter().rev() {
            match self.info.session.daemon.unsteer(&id).await {
                Ok(UnsteerOutcome::Withdrawn) => {
                    for prompt in self.take_accepted_steering(&[id]) {
                        self.pending.steering_prompts_mut().push_front(prompt);
                    }
                }
                Ok(UnsteerOutcome::Delivered | UnsteerOutcome::Applied) => {
                    self.take_accepted_steering(&[id]);
                }
                // Not the running turn's: one that ended just now, or that a
                // daemon restart cut off.
                Ok(_) => {}
                Err(_) => refused = true,
            }
        }
        let deadline = Instant::now() + TURN_END_WAIT;
        while !self.pending.accepted_steering().is_empty() {
            let views = self.info.session.daemon.next_views();
            let Ok(views) = timeout_at(deadline, views).await else {
                if !refused {
                    // No turn has them, and none said it applied them.
                    self.preserve_unapplied_steering_as_follow_ups();
                }
                return Ok(!refused);
            };
            self.show_daemon_views(views, terminal).await?;
        }
        Ok(true)
    }

    /// Saves the draft as the TUI quits. Returns what became drafts, as
    /// [`kept_as_draft`] says it; `None` when they could not be saved.
    pub(super) async fn finish_drafts(&mut self, terminal: &mut DefaultTerminal) -> Option<String> {
        self.show_returning();
        self.flush_pending_paste_burst();
        if let Err(error) = self.take_back_unread(terminal).await {
            tracing::warn!(%error, "could not take back the messages the turn has not read");
        }
        // Quitting cannot wait on: what no turn said it applied is unsent, as
        // it is once a turn ended.
        self.preserve_unapplied_steering_as_follow_ups();
        // An open list of sessions leaves its text too.
        if self.sessions_view_open() {
            drop(self.input_ui.take_composer());
        }
        self.sessions_leftovers.settle().await;
        self.join_folder_draft();
        let unsent = self.keep_leftovers();
        self.keep_draft();
        self.leave_draft();
        let queued = self.queued_messages();
        let saved = self.drafts.writer.flush();
        kept_as_draft(queued, unsent).filter(|_| saved)
    }

    /// Shows the prompts that come back once the input held while they were
    /// on their way is handled. Reports whether there were any.
    pub(super) fn show_returned_prompts(&mut self) -> bool {
        let input_waits = self
            .terminal_session
            .as_ref()
            .is_some_and(TerminalSession::has_held_input);
        if self.drafts.returning.is_empty() || input_waits {
            return false;
        }
        self.show_returning();
        true
    }

    /// Puts the prompts that come back in the message box, above what it
    /// holds.
    pub(super) fn show_returning(&mut self) {
        if !self.drafts.returning.is_empty() {
            self.flush_pending_paste_burst();
        }
        while let Some(draft) = self.drafts.returning.pop() {
            self.show_draft(draft);
        }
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
